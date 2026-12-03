#!/usr/bin/env python3
"""Targeted Phase T Stage 1 screening runner (resumable, streaming CSV).

Reuses run_matrix.py helpers without modifying CONFIGS A-G in bench/run_matrix.py.
Defaults to ProofDagOnly with a 30s solver deadline (--timeout 32).
"""
import argparse
import csv
import json
import os
import platform
import socket
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_matrix as rm

SCREEN_CONFIGS = {
    "A": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "0", "RT_EST_LAZY": "0"},
    "B16": {"RT_EST_DEPTH": "1", "RT_EST_BUDGET": "16", "RT_EST_LAZY": "0"},
    "B32": {"RT_EST_DEPTH": "1", "RT_EST_BUDGET": "32", "RT_EST_LAZY": "0"},
    "B64": {"RT_EST_DEPTH": "1", "RT_EST_BUDGET": "64", "RT_EST_LAZY": "0"},
    "B128": {"RT_EST_DEPTH": "1", "RT_EST_BUDGET": "128", "RT_EST_LAZY": "0"},
    "B": {"RT_EST_DEPTH": "1", "RT_EST_BUDGET": "300", "RT_EST_LAZY": "0"},
    "L_1_64": {"RT_EST_DEPTH": "1", "RT_EST_BUDGET": "64", "RT_EST_LAZY": "1"},
    "L_1_300": {"RT_EST_DEPTH": "1", "RT_EST_BUDGET": "300", "RT_EST_LAZY": "1"},
    "L_3_300": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "300", "RT_EST_LAZY": "1"},
    "G": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "1200", "RT_EST_LAZY": "1"},
    "F": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "1200", "RT_EST_LAZY": "0"},
    "T1_static": {
        "RT_EST_DEPTH": "0",
        "RT_EST_BUDGET": "0",
        "RT_EST_LAZY": "0",
        "RT_EST_MODE": "static",
        "RT_DELAYED_INTER": "0",
    },
    "T1_T2_static_delay": {
        "RT_EST_DEPTH": "0",
        "RT_EST_BUDGET": "0",
        "RT_EST_LAZY": "0",
        "RT_EST_MODE": "static",
        "RT_DELAYED_INTER": "1",
    },
    "T1_T2_adaptive_delay": {
        "RT_EST_DEPTH": "1",
        "RT_EST_BUDGET": "64",
        "RT_EST_LAZY": "0",
        "RT_EST_MODE": "adaptive",
        "RT_DELAYED_INTER": "1",
    },
    "T3_T4_tt_nodelay": {
        "RT_EST_DEPTH": "0",
        "RT_EST_BUDGET": "0",
        "RT_EST_LAZY": "0",
        "RT_EST_MODE": "static",
        "RT_DELAYED_INTER": "0",
        "RT_TT_ENGINE": "1",
        "RT_TT_MB": "256",
    },
    "T3_T4_tt": {
        "RT_EST_DEPTH": "0",
        "RT_EST_BUDGET": "0",
        "RT_EST_LAZY": "0",
        "RT_EST_MODE": "static",
        "RT_DELAYED_INTER": "1",
        "RT_TT_ENGINE": "1",
        "RT_TT_MB": "256",
    },
}


def make_env_record(
    args, sha: str, dirty: int, runner: Path, runner_hash: str, rrb_nodes: str, rrb_ms_cap: str
) -> dict:
    try:
        runner_rel = str(runner.resolve().relative_to(rm.REPO))
    except ValueError:
        runner_rel = str(runner)
    rec = {
        "invoked_at": datetime.now(timezone.utc).isoformat(),
        "git_sha": sha,
        "git_dirty": dirty,
        "runner": runner_rel,
        "runner_sha256": runner_hash,
        "host": socket.gethostname(),
        "os": platform.platform(),
        "kernel": platform.release(),
        "arch": platform.machine(),
        "cpu_count": os.cpu_count(),
        "python": platform.python_version(),
        "visit_budget": args.visit_budget,
        "dominance": args.dominance,
        "keep_proofs": args.keep_proofs,
        "timeout_s_per_solve": args.timeout,
        "policy": args.policy_label,
        "solve_mode": args.solve_mode,
        "configs": {k.strip(): SCREEN_CONFIGS[k.strip()] for k in args.configs.split(",") if k.strip()},
        "root_rebuild_nodes": rrb_nodes,
        "root_rebuild_ms_cap": rrb_ms_cap,
    }
    return rec


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--problems", required=True)
    ap.add_argument(
        "--configs",
        default="A,B16,B32,B64,B128,B,L_1_64,L_1_300,L_3_300,G,F",
    )
    ap.add_argument("--out", required=True)
    ap.add_argument("--runner", default=str(rm.RUNNER))
    ap.add_argument("--timeout", type=int, default=32)
    ap.add_argument("--policy-label", default="default")
    ap.add_argument("--solve-mode", default="proof_dag_only")
    ap.add_argument("--dominance", choices=["0", "1"], default="1")
    ap.add_argument("--keep-proofs", choices=["0", "1"], default="1")
    ap.add_argument("--visit-budget", type=int, default=100_000_000)
    ap.add_argument("--ignore-sha", action="store_true")
    args = ap.parse_args()

    runner = Path(args.runner)
    if not runner.exists():
        sys.exit(f"runner not found: {runner}")

    rm.RUNNER = runner
    ns = argparse.Namespace(
        problems=args.problems,
        configs=args.configs,
        out=args.out,
        timeout=args.timeout,
        repeat=False,
        proof_only=(args.solve_mode == "proof_only"),
        dominance=args.dominance,
        keep_proofs=args.keep_proofs,
        visit_budget=args.visit_budget,
        reps=1,
        mem_limit_mb=None,
        root_rebuild_nodes=None,
        root_rebuild_ms=None,
        policy_label=args.policy_label,
        min_policy="guided",
        disproof_seed="off",
        solve_mode=args.solve_mode,
        ignore_sha=args.ignore_sha,
    )

    sha, dirty = rm.git_info()
    runner_hash = rm.file_sha256_short(runner)
    rrb_nodes, rrb_ms_cap = rm.query_effective_rrb(ns)
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    env_path = out_path.with_suffix(out_path.suffix + ".env.json")
    invocations = json.loads(env_path.read_text()) if env_path.exists() else []
    invocations.append(make_env_record(ns, sha, dirty, runner, runner_hash, rrb_nodes, rrb_ms_cap))
    env_path.write_text(json.dumps(invocations, indent=2, ensure_ascii=False))

    done = rm.load_done(out_path, args.ignore_sha)
    new_file = not out_path.exists()

    problems = []
    for line in Path(args.problems).read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        pid, stated, sfen = line.split("\t")[:3]
        problems.append((pid, stated, sfen, rm.short_sfen_hash(sfen)))

    run_id = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    cfg_names = [c.strip() for c in args.configs.split(",") if c.strip()]

    with out_path.open("a", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=rm.FIELDS)
        if new_file:
            writer.writeheader()
            f.flush()
            os.fsync(f.fileno())

        for cfg_name in cfg_names:
            cfg = SCREEN_CONFIGS[cfg_name]
            for pid, stated, sfen, shash in problems:
                key = (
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
                    str(int(ns.proof_only)),
                    args.dominance,
                    args.keep_proofs,
                    str(args.visit_budget),
                    str(args.timeout),
                    "",
                    rrb_nodes,
                    rrb_ms_cap,
                    args.solve_mode,
                    "guided",
                    "off",
                    "cold",
                    "1",
                )
                if key in done:
                    print(f"SKIP {args.policy_label} {cfg_name} {pid}", flush=True)
                    continue

                env = dict(os.environ)
                env["RT_EST_MODE"] = "legacy"
                env["RT_DELAYED_INTER"] = "0"
                env["RT_TT_ENGINE"] = "0"
                env["RT_TT_MB"] = "256"
                env.update(cfg)
                env["RT_BENCH_SFEN"] = sfen
                env["RT_BENCH_DEADLINE_MS"] = str(max(1, args.timeout * 1000 - 2000))
                env["RT_BENCH_PROOF_ONLY"] = "1" if ns.proof_only else "0"
                env["RT_BENCH_SOLVE_MODE"] = args.solve_mode
                env["RT_BENCH_MIN_POLICY"] = "guided"
                env["RT_BENCH_DISPROOF_SEED"] = "off"
                env["RT_BENCH_REPEAT"] = "0"
                env["RT_BENCH_DOMINANCE"] = args.dominance
                env["RT_BENCH_KEEP_PROOFS"] = args.keep_proofs
                env["RT_BENCH_VISIT_BUDGET"] = str(args.visit_budget)
                env["RT_DFPN_PROFILE"] = "1"

                kill_after = args.timeout + 15
                profs: list[dict] = []
                prof_lock = threading.Lock()
                timed_out_flag = threading.Event()
                t_start = time.monotonic()

                proc = subprocess.Popen(
                    [str(runner)],
                    env=env,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    bufsize=1,
                )

                def _read_stderr():
                    assert proc.stderr is not None
                    for err_line in proc.stderr:
                        m = rm.PROFILE_RE.search(err_line)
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

                recorded = False
                try:
                    assert proc.stdout is not None
                    for out_line in proc.stdout:
                        if not out_line.startswith("BENCH1\t"):
                            continue
                        wall_s = time.monotonic() - t_start
                        r = dict(p.split("=", 1) for p in out_line.rstrip("\n").split("\t")[1:])
                        prof: dict = {}
                        if r.get("visits", "0") != "0":
                            wait_dl = time.monotonic() + 0.05
                            while time.monotonic() < wait_dl:
                                with prof_lock:
                                    if profs:
                                        prof = profs[0]
                                        break
                                time.sleep(0.002)
                        row = rm.build_base_row(
                            run_id, sha, dirty, runner_hash, pid, shash, stated,
                            cfg_name, cfg, ns, "guided", "off", rrb_nodes, rrb_ms_cap,
                            r["phase"], "1",
                        )
                        notes = [f"has_exact_dag={r.get('has_exact_dag', '')}"]
                        if "est_mode" in r or "delayed_inter" in r or "tt_engine" in r:
                            notes.append(
                                f"est_mode={r.get('est_mode', '')} delayed_inter={r.get('delayed_inter', '')} tt_engine={r.get('tt_engine', '')}"
                            )
                        if "est_generated" in r:
                            notes.append(
                                f"est_generated={r['est_generated']} frontier_hits={r['frontier_hits']}"
                            )
                        row.update({
                            "verdict": r["verdict"],
                            "pvlen_line": r["pvlen_line"],
                            "proven_bound_strict": r["proven_bound_strict"],
                            "nominal_certified": r.get("nominal_certified", "uncertified"),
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
                            "wall_s": f"{wall_s:.2f}",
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
                            "note": "; ".join(notes),
                        })
                        rm.write_and_fsync(writer, f, row)
                        done.add(key)
                        recorded = True
                        print(
                            f"DONE {args.policy_label:16s} {cfg_name:8s} {pid:18s} "
                            f"{row['verdict']:7s} proof_ms={row['proof_ms']} "
                            f"visits={row['visits']} est_t={row['est_time_s']}s "
                            f"dag={row['has_exact_dag' if 'has_exact_dag' in row else 'proof_dag_nodes']} "
                            f"rss={row['peak_rss_mb']}MB",
                            flush=True,
                        )
                finally:
                    timer.cancel()
                    proc.wait()
                    stderr_thread.join(timeout=1.0)

                if not recorded:
                    wall_s = time.monotonic() - t_start
                    timed_out = 1 if timed_out_flag.is_set() else 0
                    row = rm.build_base_row(
                        run_id, sha, dirty, runner_hash, pid, shash, stated,
                        cfg_name, cfg, ns, "guided", "off", rrb_nodes, rrb_ms_cap,
                        "cold", "1",
                    )
                    row.update({
                        "verdict": "timeout" if timed_out else "error",
                        "wall_s": f"{wall_s:.2f}",
                        "timed_out": timed_out,
                        "note": "driver timeout: process killed" if timed_out else f"runner exited rc={proc.returncode} without row",
                    })
                    rm.write_and_fsync(writer, f, row)
                    done.add(key)
                    print(
                        f"DONE {args.policy_label:16s} {cfg_name:8s} {pid:18s} "
                        f"{row['verdict']:7s} wall_s={row['wall_s']}",
                        flush=True,
                    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
