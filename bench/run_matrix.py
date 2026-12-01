#!/usr/bin/env python3
"""Reproducible measurement driver for rust-tsume df-pn configs (Phase B / B-2).

Runs examples/bench_one.rs (one process per (problem, config, policy, rep))
and streams one CSV row per solve to the results file as soon as each line is
flushed by the child process.

Key guarantees:
- Strict resume key covering git_sha, git_dirty, runner_sha256, problem,
  sfen_hash, config, policy, estimation knobs, proof_only, dominance,
  visit_budget, timeout_s, mem_limit_mb, root_rebuild_nodes,
  root_rebuild_ms_cap, cache_phase, and rep (--ignore-sha skips VCS/binary
  provenance only).
- Streaming incremental save: each BENCH1 line is parsed, written, flushed,
  and fsynced immediately via Popen stdout iteration.
- Binary + VCS provenance: records git_sha, git_dirty, and runner_sha256
  in both <out>.env.json and every CSV row.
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
import threading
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
    "FO": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "1200", "RT_EST_LAZY": "0", "RT_PROBE_ORDER": "attack"},
    "FOD": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "1200", "RT_EST_LAZY": "0", "RT_PROBE_ORDER": "both"},
    "G": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "1200", "RT_EST_LAZY": "1"},
}

FIELDS = [
    "run_id", "git_sha", "git_dirty", "runner_sha256", "problem", "sfen_hash",
    "stated", "config", "policy", "rep", "est_depth", "est_budget", "est_lazy",
    "proof_only", "dominance", "keep_proofs", "visit_budget", "mem_limit_mb",
    "root_rebuild_nodes", "root_rebuild_ms_cap", "solve_mode", "min_policy", "disproof_seed",
    "cache_phase", "verdict",
    "pvlen", "proven_bound", "pv_minimal", "min_iters", "min_visits",
    "min_proof_hits", "min_disproof_hits", "min_ghi_aborts",
    "min_ghi_repairs", "min_seeded_disproofs",
    "proof_ms", "post_ms", "total_ms",
    "wall_s", "root_pp_ms", "harvest_extract_ms", "harvest_verify_ms",
    "root_rebuild_ms", "root_verify_ms", "rebuild_used_nodes", "rebuild_calls",
    "rebuild_memo_hits", "rebuild_clone_calls", "rebuild_clone_nodes",
    "rebuild_clone_ms", "rebuild_movegen_ms", "rebuild_sfen_ms",
    "rebuild_stop", "pv_extract_ms", "refine_andor_ms", "mudaai_filter_ms",
    "pp_harvested", "pp_root_rebuilt", "root_extracted_direct",
    "proof_dag_nodes", "proof_dag_bytes", "est_proofs_stored", "warm_pp_hit",
    "est_nodes", "est_calls", "est_time_s",
    "visits", "nodes", "max_depth", "dom_hits", "pp_hits", "peak_rss_mb",
    "timeout_s", "timed_out", "note",
]

PROFILE_RE = re.compile(
    r"profile: proof=([\d.]+)s estimate=([\d.]+)s \((\d+) calls\)"
)


def git_info() -> tuple[str, int]:
    sha = subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=REPO,
        capture_output=True, text=True, check=True,
    ).stdout.strip()
    porcelain = subprocess.run(
        ["git", "status", "--porcelain", "--", ".", ":!bench/results"], cwd=REPO,
        capture_output=True, text=True, check=True,
    ).stdout.strip()
    return sha, (1 if porcelain else 0)


def file_sha256_short(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()[:16]


def short_sfen_hash(sfen: str) -> str:
    return hashlib.sha256(sfen.encode("utf-8")).hexdigest()[:12]


def sysctl_value(key: str) -> str:
    try:
        return subprocess.run(
            ["sysctl", "-n", key],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return ""


def query_effective_rrb(args) -> tuple[str, str]:
    env = dict(os.environ)
    env["RT_BENCH_PRINT_DEFAULTS"] = "1"
    env["RT_BENCH_VISIT_BUDGET"] = str(args.visit_budget)
    if args.root_rebuild_nodes is not None:
        env["RT_BENCH_ROOT_REBUILD_NODES"] = str(args.root_rebuild_nodes)
    if args.root_rebuild_ms is not None:
        env["RT_BENCH_ROOT_REBUILD_MS"] = str(args.root_rebuild_ms)
    out = subprocess.run(
        [str(RUNNER)], env=env, capture_output=True, text=True, check=True,
    ).stdout
    for line in out.splitlines():
        if line.startswith("DEFAULTS\t"):
            kv = dict(p.split("=", 1) for p in line.split("\t")[1:])
            return kv["root_rebuild_nodes"], kv["root_rebuild_ms_cap"]
    raise RuntimeError(f"unexpected RT_BENCH_PRINT_DEFAULTS output: {out!r}")


def environment_record(
    args, sha: str, dirty: int, runner_hash: str, rrb_nodes: str, rrb_ms_cap: str
) -> dict:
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
        "git_dirty": dirty,
        "runner": str(RUNNER.relative_to(REPO)),
        "runner_sha256": runner_hash,
        "host": socket.gethostname(),
        "os": platform.platform(),
        "kernel": platform.release(),
        "arch": platform.machine(),
        "cpu_model": cpu,
        "cpu_count": os.cpu_count(),
        "mem_total_mb": mem_mb,
        "python": platform.python_version(),
        "visit_budget": args.visit_budget,
        "dominance": args.dominance,
        "keep_proofs": args.keep_proofs,
        "timeout_s_per_solve": args.timeout,
        "mem_limit_mb": args.mem_limit_mb,
        "policy": args.policy_label,
        "solve_mode": args.solve_mode,
        "min_policy": args.min_policy,
        "disproof_seed": args.disproof_seed,
        "root_rebuild_nodes": rrb_nodes,
        "root_rebuild_ms_cap": rrb_ms_cap,
        "reps": args.reps,
        "repeat_warm": bool(args.repeat),
        "proof_only": bool(args.proof_only),
        "configs": {k: CONFIGS[k] for k in args.configs.split(",")},
    }


def resume_key_from_row(row: dict, ignore_sha: bool) -> tuple:
    return (
        "" if ignore_sha else row.get("git_sha", ""),
        "" if ignore_sha else str(row.get("git_dirty", "0")),
        "" if ignore_sha else row.get("runner_sha256", ""),
        row.get("problem", ""),
        row.get("sfen_hash", ""),
        row.get("config", ""),
        row.get("policy", "default"),
        str(row.get("est_depth", "")),
        str(row.get("est_budget", "")),
        str(row.get("est_lazy", "")),
        str(row.get("proof_only", "")),
        str(row.get("dominance", "1")),
        str(row.get("keep_proofs", "1")),
        str(row.get("visit_budget", "100000000")),
        str(row.get("timeout_s", "")),
        str(row.get("mem_limit_mb", "")),
        str(row.get("root_rebuild_nodes", "")),
        str(row.get("root_rebuild_ms_cap", "")),
        row.get("solve_mode", ""),
        row.get("min_policy", ""),
        row.get("disproof_seed", ""),
        row.get("cache_phase", ""),
        str(row.get("rep", "1")),
    )


def load_done(path: Path, ignore_sha: bool) -> set:
    done = set()
    if path.exists():
        with path.open(newline="") as f:
            for row in csv.DictReader(f):
                done.add(resume_key_from_row(row, ignore_sha))
    return done


def make_preexec(mem_limit_mb: int | None):
    if mem_limit_mb is None or not sys.platform.startswith("linux"):
        return None
    limit_bytes = mem_limit_mb * 1024 * 1024

    def _apply():
        resource.setrlimit(resource.RLIMIT_AS, (limit_bytes, limit_bytes))

    return _apply


def build_base_row(
    run_id: str,
    sha: str,
    dirty: int,
    runner_hash: str,
    pid: str,
    shash: str,
    stated: str,
    cfg_name: str,
    cfg: dict,
    args,
    min_policy: str,
    disproof_seed: str,
    rrb_nodes: str,
    rrb_ms_cap: str,
    phase: str,
    rep_str: str,
) -> dict:
    return {
        "run_id": run_id,
        "git_sha": sha,
        "git_dirty": dirty,
        "runner_sha256": runner_hash,
        "problem": pid,
        "sfen_hash": shash,
        "stated": stated,
        "config": cfg_name,
        "policy": args.policy_label,
        "solve_mode": args.solve_mode,
        "min_policy": min_policy,
        "disproof_seed": disproof_seed,
        "rep": rep_str,
        "est_depth": cfg["RT_EST_DEPTH"],
        "est_budget": cfg["RT_EST_BUDGET"],
        "est_lazy": cfg["RT_EST_LAZY"],
        "proof_only": int(args.proof_only),
        "dominance": args.dominance,
        "keep_proofs": args.keep_proofs,
        "visit_budget": args.visit_budget,
        "mem_limit_mb": "" if args.mem_limit_mb is None else args.mem_limit_mb,
        "root_rebuild_nodes": rrb_nodes,
        "root_rebuild_ms_cap": rrb_ms_cap,
        "cache_phase": phase,
        "timeout_s": args.timeout,
        "timed_out": 0,
        "note": "",
    }


def write_and_fsync(writer: csv.DictWriter, f, row: dict) -> None:
    writer.writerow(row)
    f.flush()
    os.fsync(f.fileno())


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
    ap.add_argument("--keep-proofs", choices=["0", "1"], default="1",
                    help="retain estimate() ProofDag leaves for direct extraction (default 1)")
    ap.add_argument("--visit-budget", type=int, default=100_000_000)
    ap.add_argument("--reps", type=int, default=1,
                    help="independent cold repetitions per (problem, config)")
    ap.add_argument("--mem-limit-mb", type=int, default=None,
                    help="optional virtual address cap (Linux RLIMIT_AS)")
    ap.add_argument("--root-rebuild-nodes", type=int, default=None,
                    help="override root proof rebuild max nodes (0 disables)")
    ap.add_argument("--root-rebuild-ms", default=None,
                    help="override root proof rebuild max ms ('none' or integer)")
    ap.add_argument("--policy-label", default="default",
                    help="policy label recorded in CSV 'policy' column")
    ap.add_argument("--min-policy", default="guided",
                    help="comma-separated minimization policies: guided,kh,legacy (default guided)")
    ap.add_argument("--disproof-seed", default="off",
                    help="comma-separated disproof seed policies: off,certified (default off)")
    ap.add_argument("--solve-mode", choices=["full", "proof_only", "proof_dag_only"], default=None,
                    help="solver post-proof mode (default: proof_only if --proof-only else full)")
    ap.add_argument("--ignore-sha", action="store_true",
                    help="skip git_sha/git_dirty/runner_sha256 in resume key")
    args = ap.parse_args()

    if not RUNNER.exists():
        sys.exit(f"runner not built: {RUNNER} (cargo build --release --examples)")

    if args.solve_mode is None:
        args.solve_mode = "proof_only" if args.proof_only else "full"

    sha, dirty = git_info()
    runner_hash = file_sha256_short(RUNNER)
    rrb_nodes, rrb_ms_cap = query_effective_rrb(args)
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)

    env_path = out_path.with_suffix(out_path.suffix + ".env.json")
    invocations = []
    if env_path.exists():
        invocations = json.loads(env_path.read_text())
    invocations.append(
        environment_record(args, sha, dirty, runner_hash, rrb_nodes, rrb_ms_cap)
    )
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
    mem_str = "" if args.mem_limit_mb is None else str(args.mem_limit_mb)

    min_policies = [m.strip().lower() for m in args.min_policy.split(",") if m.strip()]
    valid_min_policies = {"guided", "kh", "legacy"}
    for mp in min_policies:
        if mp not in valid_min_policies:
            sys.exit(f"unknown --min-policy entry {mp!r}; expected guided,kh,legacy")

    disproof_seeds = [d.strip().lower() for d in args.disproof_seed.split(",") if d.strip()]
    valid_seeds = {"off", "certified"}
    for ds in disproof_seeds:
        if ds not in valid_seeds:
            sys.exit(f"unknown --disproof-seed entry {ds!r}; expected off,certified")

    with out_path.open("a", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=FIELDS)
        if new_file:
            writer.writeheader()
            f.flush()
            os.fsync(f.fileno())
        for pid, stated, sfen, shash in problems:
            for cfg_name in args.configs.split(","):
                cfg = CONFIGS[cfg_name]
                for min_policy in min_policies:
                    for disproof_seed in disproof_seeds:
                        for rep in range(1, args.reps + 1):
                            rep_str = str(rep)
                            key_phases = [
                                p for p in phases
                                if (
                                    "" if args.ignore_sha else sha,
                                    "" if args.ignore_sha else str(dirty),
                                    "" if args.ignore_sha else runner_hash,
                                    pid,
                                    shash,
                                    cfg_name,
                                    args.policy_label,
                                    cfg["RT_EST_DEPTH"],
                                    cfg["RT_EST_BUDGET"],
                                    cfg["RT_EST_LAZY"],
                                    str(int(args.proof_only)),
                                    args.dominance,
                                    args.keep_proofs,
                                    str(args.visit_budget),
                                    str(args.timeout),
                                    mem_str,
                                    rrb_nodes,
                                    rrb_ms_cap,
                                    args.solve_mode,
                                    min_policy,
                                    disproof_seed,
                                    p,
                                    rep_str,
                                ) not in done
                            ]
                            if not key_phases:
                                print(
                                    f"skip {pid} {cfg_name} [{args.policy_label}/{min_policy}/{disproof_seed}] rep={rep} (already recorded)",
                                    flush=True,
                                )
                                continue

                            env = dict(os.environ)
                            env.pop("RT_PROBE_ORDER", None)
                            env.update(cfg)
                            env["RT_BENCH_SFEN"] = sfen
                            env["RT_BENCH_DEADLINE_MS"] = str(max(1, args.timeout * 1000 - 2000))
                            env["RT_BENCH_PROOF_ONLY"] = "1" if args.proof_only else "0"
                            env["RT_BENCH_SOLVE_MODE"] = args.solve_mode
                            env["RT_BENCH_MIN_POLICY"] = min_policy
                            env["RT_BENCH_DISPROOF_SEED"] = disproof_seed
                            env["RT_BENCH_REPEAT"] = "1" if args.repeat else "0"
                            env["RT_BENCH_DOMINANCE"] = args.dominance
                            env["RT_BENCH_KEEP_PROOFS"] = args.keep_proofs
                            env["RT_BENCH_VISIT_BUDGET"] = str(args.visit_budget)
                            if args.root_rebuild_nodes is not None:
                                env["RT_BENCH_ROOT_REBUILD_NODES"] = str(args.root_rebuild_nodes)
                            if args.root_rebuild_ms is not None:
                                env["RT_BENCH_ROOT_REBUILD_MS"] = str(args.root_rebuild_ms)
                            env["RT_DFPN_PROFILE"] = "1"

                            kill_after = args.timeout * len(phases) + 15
                            profs: list[dict] = []
                            prof_lock = threading.Lock()
                            timed_out_flag = threading.Event()
                            t_start = time.monotonic()
                            last_phase_t = t_start

                            proc = subprocess.Popen(
                                [str(RUNNER)],
                                env=env,
                                stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE,
                                text=True,
                                bufsize=1,
                                preexec_fn=preexec,
                            )

                            def _read_stderr():
                                assert proc.stderr is not None
                                for err_line in proc.stderr:
                                    m = PROFILE_RE.search(err_line)
                                    if m:
                                        with prof_lock:
                                            profs.append({
                                                "est_time_s": m.group(2),
                                                "est_calls": m.group(3),
                                            })

                            def _on_timeout():
                                timed_out_flag.set()
                                try:
                                    proc.kill()
                                except OSError:
                                    pass

                            stderr_thread = threading.Thread(target=_read_stderr, daemon=True)
                            stderr_thread.start()
                            timer = threading.Timer(kill_after, _on_timeout)
                            timer.start()

                            recorded_phases: set[str] = set()
                            prof_idx = 0
                            try:
                                assert proc.stdout is not None
                                for out_line in proc.stdout:
                                    if not out_line.startswith("BENCH1\t"):
                                        continue
                                    now_t = time.monotonic()
                                    phase_wall_s = now_t - last_phase_t
                                    last_phase_t = now_t
                                    r = dict(p.split("=", 1) for p in out_line.rstrip("\n").split("\t")[1:])
                                    phase = r["phase"]
                                    prof: dict = {}
                                    if r.get("visits", "0") != "0":
                                        # Wait briefly so the stderr reader thread observes the
                                        # pre-BENCH1 profile line before flushing this CSV row.
                                        deadline_wait = time.monotonic() + 0.05
                                        while time.monotonic() < deadline_wait:
                                            with prof_lock:
                                                if prof_idx < len(profs):
                                                    prof = profs[prof_idx]
                                                    prof_idx += 1
                                                    break
                                            time.sleep(0.002)
                                    if phase not in key_phases:
                                        continue
                                    row = build_base_row(
                                        run_id, sha, dirty, runner_hash, pid, shash,
                                        stated, cfg_name, cfg, args, min_policy, disproof_seed, rrb_nodes,
                                        rrb_ms_cap, phase, rep_str,
                                    )
                                    note = ""
                                    if r.get("visits") == "0":
                                        note = (
                                            "proof-pieces reuse: proof_ms=0/visits=0 is not zero cost "
                                            "(verification+refinement in total_ms/post_ms)"
                                        )
                                    if "est_generated" in r:
                                        extra = f"est_generated={r['est_generated']} frontier_hits={r['frontier_hits']} order_promotions={r.get('order_promotions', '0')}"
                                        note = f"{note}; {extra}" if note else extra
                                    row.update({
                                        "verdict": r["verdict"],
                                        "pvlen": r["pvlen"],
                                        "proven_bound": r["proven_bound"],
                                        "pv_minimal": r["pv_minimal"],
                                        "min_iters": r.get("min_iters", ""),
                                        "min_visits": r.get("min_visits", ""),
                                        "min_proof_hits": r.get("min_proof_hits", ""),
                                        "min_disproof_hits": r.get("min_disproof_hits", ""),
                                        "min_ghi_aborts": r.get("min_ghi_aborts", ""),
                                        "min_ghi_repairs": r.get("min_ghi_repairs", ""),
                                        "min_seeded_disproofs": r.get("min_seeded_disproofs", ""),
                                        "proof_ms": r["proof_ms"],
                                        "post_ms": r["post_ms"],
                                        "total_ms": r["total_ms"],
                                        "wall_s": f"{phase_wall_s:.2f}",
                                        "root_pp_ms": r["root_pp_ms"],
                                        "harvest_extract_ms": r["harvest_extract_ms"],
                                        "harvest_verify_ms": r["harvest_verify_ms"],
                                        "root_rebuild_ms": r["root_rebuild_ms"],
                                        "root_verify_ms": r["root_verify_ms"],
                                        "rebuild_used_nodes": r["rebuild_used_nodes"],
                                        "rebuild_calls": r["rebuild_calls"],
                                        "rebuild_memo_hits": r["rebuild_memo_hits"],
                                        "rebuild_clone_calls": r["rebuild_clone_calls"],
                                        "rebuild_clone_nodes": r["rebuild_clone_nodes"],
                                        "rebuild_clone_ms": r["rebuild_clone_ms"],
                                        "rebuild_movegen_ms": r["rebuild_movegen_ms"],
                                        "rebuild_sfen_ms": r["rebuild_sfen_ms"],
                                        "rebuild_stop": r["rebuild_stop"],
                                        "pv_extract_ms": r["pv_extract_ms"],
                                        "refine_andor_ms": r["refine_andor_ms"],
                                        "mudaai_filter_ms": r["mudaai_filter_ms"],
                                        "pp_harvested": r["pp_harvested"],
                                        "pp_root_rebuilt": r["pp_root_rebuilt"],
                                        "root_extracted_direct": r.get("root_extracted_direct", ""),
                                        "proof_dag_nodes": r.get("proof_dag_nodes", ""),
                                        "proof_dag_bytes": r.get("proof_dag_bytes", ""),
                                        "est_proofs_stored": r.get("est_proofs_stored", ""),
                                        "warm_pp_hit": r.get("warm_pp_hit", ""),
                                        "est_nodes": r["est_nodes"],
                                        "est_calls": prof.get("est_calls", ""),
                                        "est_time_s": prof.get("est_time_s", ""),
                                        "visits": r["visits"],
                                        "nodes": r["nodes"],
                                        "max_depth": r["max_depth"],
                                        "dom_hits": r["dom_hits"],
                                        "pp_hits": r["pp_hits"],
                                        "peak_rss_mb": round(int(r["peak_rss_kb"]) / 1024, 1),
                                        "note": note,
                                    })
                                    write_and_fsync(writer, f, row)
                                    recorded_phases.add(phase)
                                    done.add(resume_key_from_row({k: str(v) for k, v in row.items()}, args.ignore_sha))
                                    print(
                                        f"done {pid} {cfg_name} [{args.policy_label}/{args.solve_mode}/{min_policy}/{disproof_seed}] rep={rep} {phase}: "
                                        f"{row['verdict']} proof_ms={row['proof_ms']} "
                                        f"post_ms={row['post_ms']} rebuild_ms={row['root_rebuild_ms']} "
                                        f"clone_ms={row['rebuild_clone_ms']} total_ms={row['total_ms']}",
                                        flush=True,
                                    )
                            finally:
                                timer.cancel()
                                proc.wait()
                                stderr_thread.join(timeout=1.0)

                            timed_out = 1 if timed_out_flag.is_set() else 0
                            missing_phases = [p for p in key_phases if p not in recorded_phases]
                            if missing_phases:
                                total_wall_s = time.monotonic() - t_start
                                for phase in missing_phases:
                                    row = build_base_row(
                                        run_id, sha, dirty, runner_hash, pid, shash,
                                        stated, cfg_name, cfg, args, min_policy, disproof_seed, rrb_nodes,
                                        rrb_ms_cap, phase, rep_str,
                                    )
                                    row.update({
                                        "verdict": "timeout" if timed_out else "error",
                                        "wall_s": f"{total_wall_s:.2f}",
                                        "timed_out": timed_out,
                                        "note": "driver timeout: process killed" if timed_out else f"runner exited rc={proc.returncode} without row",
                                    })
                                    write_and_fsync(writer, f, row)
                                    done.add(resume_key_from_row({k: str(v) for k, v in row.items()}, args.ignore_sha))
                                    print(
                                        f"done {pid} {cfg_name} [{args.policy_label}/{args.solve_mode}/{min_policy}/{disproof_seed}] rep={rep} {phase}: "
                                        f"{row['verdict']} wall_s={row['wall_s']}",
                                        flush=True,
                                    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
