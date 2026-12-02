#!/usr/bin/env python3
"""Corpus evaluation harness: rt (bench_one) / KHO fork (USI) / shtsume (USI).

Pre-registered conditions (Issue #25):
  - SFEN only is given to engines. Nominal plies is the primary metric.
  - Single-threaded, engines run sequentially, one process at a time.
  - Time limits by band: 短編 60s / 中編 120s / 長編 180s / 超長編 300s / 未詳 120s.
  - USI_Hash 512MB where supported. Peak RSS recorded for every run.
Usage: run_eval.py --split dev --bands 短編,中編 --engines rt,kho,shtsume \
         --out results/results_x.csv [--ids z076,z010] [--resume]
"""
import argparse, csv, json, os, re, subprocess, sys, threading, time

BASE = os.path.expanduser("~/workspace/shogi/corpus-eval")
CORPUS = os.path.expanduser("~/workspace/shogi/benchmark-corpus/corpus_full_local.csv")
RT_BIN = os.path.expanduser(
    "~/workspace/shogi/rust-tsume-foundation-bench/target/release/examples/bench_one")
KHO_BIN = os.path.expanduser(
    "~/workspace/shogi/kho/KomoringHeights-optimized-main/source/KomoringHeights-by-gcc")
SHT_BIN = os.path.expanduser("~/workspace/shogi/benchmark-corpus/tools/shtsume")

LIMITS = {"短編": 60, "中編": 120, "長編": 180, "超長編": 300, "手数未詳": 120}

FIELDS = ["id", "title", "author", "band", "nominal_plies", "split", "engine",
          "verdict", "found_plies", "proven_bound", "pv_minimal", "wall_s",
          "engine_ms", "visits", "nodes", "peak_rss_mb", "limit_s", "raw"]


def band_limit(band):
    return LIMITS.get(band, 120)


def run_rt(sfen, limit_s, logf):
    env = dict(os.environ)
    env["RT_BENCH_SFEN"] = sfen
    env["RT_BENCH_DEADLINE_MS"] = str(limit_s * 1000)
    t0 = time.time()
    try:
        p = subprocess.run([RT_BIN], env=env, capture_output=True, text=True,
                           timeout=limit_s + 60)
        out = p.stdout + p.stderr
    except subprocess.TimeoutExpired as e:
        out = (e.stdout or b"").decode(errors="replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
        logf.write(f"[rt outer-timeout after {limit_s+60}s]\n{out}\n")
        return {"verdict": "timeout_outer", "wall_s": time.time() - t0, "raw": out[-500:]}
    wall = time.time() - t0
    logf.write(out + "\n")
    m = None
    for line in out.splitlines():
        if line.startswith("BENCH1"):
            m = dict(kv.split("=", 1) for kv in line.split("\t")[1:] if "=" in kv)
    if m is None:
        return {"verdict": "error", "wall_s": wall, "raw": out[-500:]}
    return {
        "verdict": m.get("verdict", "error"),
        "found_plies": m.get("pvlen", ""),
        "proven_bound": m.get("proven_bound", ""),
        "pv_minimal": m.get("pv_minimal", ""),
        "wall_s": wall,
        "engine_ms": m.get("total_ms", ""),
        "visits": m.get("visits", ""),
        "nodes": m.get("nodes", ""),
        "peak_rss_mb": (int(m["peak_rss_kb"]) / 1024.0) if m.get("peak_rss_kb", "").isdigit() else "",
        "raw": json.dumps({k: m[k] for k in sorted(m) if k in (
            "min_policy", "disproof_seed", "min_iters", "min_visits", "min_proof_hits",
            "min_disproof_hits", "min_ghi_aborts", "min_ghi_repairs", "est_generated",
            "frontier_hits", "proof_ms", "refine_andor_ms", "mudaai_filter_ms",
            "est_nodes", "max_depth", "dom_hits", "pp_hits", "has_exact_dag",
            "proof_dag_nodes", "stop_reason")}, ensure_ascii=False),
    }


def _rss_watcher(pid, store):
    peak = 0
    while True:
        try:
            with open(f"/proc/{pid}/status") as f:
                for line in f:
                    if line.startswith("VmHWM:"):
                        peak = max(peak, int(line.split()[1]))
                        break
        except (FileNotFoundError, ProcessLookupError):
            break
        store[0] = peak
        time.sleep(0.05)


def run_usi(binary, name, sfen, limit_s, logf, extra_options=()):
    """Drive a USI mate engine. Returns result dict. verdict: mate/nomate/timeout/error."""
    proc = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True, bufsize=1)
    rss = [0]
    watcher = threading.Thread(target=_rss_watcher, args=(proc.pid, rss), daemon=True)
    watcher.start()
    lines = []
    lock = threading.Lock()

    def reader():
        try:
            for line in proc.stdout:
                with lock:
                    lines.append(line.rstrip("\n"))
        except ValueError:
            pass

    rt = threading.Thread(target=reader, daemon=True)
    rt.start()

    def send(cmd):
        try:
            proc.stdin.write(cmd + "\n")
            proc.stdin.flush()
        except BrokenPipeError:
            pass

    def wait_for(pred, timeout_s):
        t0 = time.time()
        while time.time() - t0 < timeout_s:
            with lock:
                for ln in lines:
                    if pred(ln):
                        return ln
            if proc.poll() is not None:
                return None
            time.sleep(0.02)
        return None

    t0 = time.time()
    result = {"verdict": "error", "wall_s": 0.0}
    try:
        send("usi")
        if wait_for(lambda l: l.strip() == "usiok", 10) is None:
            result["raw"] = "no usiok"
            return result
        send("setoption name USI_Hash value 512")
        for opt in extra_options:
            send(opt)
        send("isready")
        if wait_for(lambda l: l.strip() == "readyok", 30) is None:
            result["raw"] = "no readyok"
            return result
        send("usinewgame")  # required by shtsume to enable mate search
        send(f"position sfen {sfen}")
        send(f"go mate {limit_s * 1000}")
        cm = wait_for(lambda l: l.startswith("checkmate"), limit_s + 5)
        wall = time.time() - t0
        if cm is None:
            send("stop")
            time.sleep(1.0)
            cm2 = None
            with lock:
                for ln in lines:
                    if ln.startswith("checkmate"):
                        cm2 = ln
            if cm2 is None:
                result.update({"verdict": "timeout", "wall_s": wall})
            else:
                cm = cm2
                result.update({"verdict": "timeout_late", "wall_s": wall})
        if cm is not None:
            result["wall_s"] = wall
            body = cm[len("checkmate"):].strip()
            if body == "nomate":
                result["verdict"] = "nomate"
            elif body == "timeout":
                result["verdict"] = "timeout"
            elif body == "notimplemented":
                result["verdict"] = "notimplemented"
            elif body in ("none", ""):
                result["verdict"] = "nomate_or_none"
            else:
                moves = body.split()
                result["verdict"] = "mate"
                result["found_plies"] = len(moves)
                result["raw_pv"] = body
        with lock:
            logf.write("\n".join(lines) + "\n")
        result["peak_rss_mb"] = rss[0] / 1024.0 if rss[0] else ""
        # keep last info lines as raw summary
        with lock:
            infos = [l for l in lines if l.startswith("info")][-3:]
        result["raw"] = " | ".join(infos)[-500:]
        return result
    finally:
        try:
            send("quit")
        except Exception:
            pass
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--split", default="dev")
    ap.add_argument("--bands", default="短編,中編,長編,超長編,手数未詳")
    ap.add_argument("--engines", default="rt,kho,shtsume")
    ap.add_argument("--out", required=True)
    ap.add_argument("--ids", default="")
    ap.add_argument("--resume", action="store_true")
    args = ap.parse_args()

    rows = list(csv.DictReader(open(CORPUS)))
    bands = set(args.bands.split(","))
    engines = args.engines.split(",")
    ids = set(args.ids.split(",")) if args.ids else None
    targets = [r for r in rows if r["split"] == args.split and r["band"] in bands
               and (ids is None or r["id"] in ids)]
    # deterministic order: band order then nominal plies ascending (unknown last)
    band_order = {"短編": 0, "中編": 1, "長編": 2, "超長編": 3, "手数未詳": 4}

    def nom(r):
        m = re.match(r"\d+", r["nominal_plies_primary"] or "")
        return int(m.group()) if m else 10 ** 9
    targets.sort(key=lambda r: (band_order.get(r["band"], 9), nom(r)))

    done = set()
    if args.resume and os.path.exists(args.out):
        with open(args.out) as f:
            for r in csv.DictReader(f):
                done.add((r["id"], r["engine"]))

    newfile = not os.path.exists(args.out)
    out_f = open(args.out, "a", newline="")
    w = csv.DictWriter(out_f, fieldnames=FIELDS)
    if newfile:
        w.writeheader()
        out_f.flush()

    os.makedirs(os.path.join(BASE, "logs"), exist_ok=True)
    for r in targets:
        limit = band_limit(r["band"])
        for eng in engines:
            if (r["id"], eng) in done:
                continue
            logpath = os.path.join(BASE, "logs", f"{r['id']}_{eng}.log")
            with open(logpath, "a") as logf:
                logf.write(f"=== {r['id']} engine={eng} limit={limit}s "
                           f"{time.strftime('%Y-%m-%d %H:%M:%S')}\n")
                try:
                    if eng == "rt":
                        res = run_rt(r["sfen"], limit, logf)
                    elif eng == "kho":
                        res = run_usi(KHO_BIN, "kho", r["sfen"], limit, logf)
                    elif eng == "shtsume":
                        res = run_usi(SHT_BIN, "shtsume", r["sfen"], limit, logf)
                    else:
                        continue
                except Exception as e:
                    res = {"verdict": "harness_error", "wall_s": 0, "raw": repr(e)}
            row = {k: "" for k in FIELDS}
            row.update({
                "id": r["id"], "title": r["title"], "author": r["author"],
                "band": r["band"], "nominal_plies": r["nominal_plies_primary"],
                "split": r["split"], "engine": eng, "limit_s": limit,
            })
            for k in ("verdict", "found_plies", "proven_bound", "pv_minimal",
                      "wall_s", "engine_ms", "visits", "nodes", "peak_rss_mb", "raw"):
                if k in res and res[k] != "":
                    row[k] = f"{res[k]:.2f}" if k in ("wall_s",) and isinstance(res[k], float) else res[k]
            w.writerow(row)
            out_f.flush()
            print(f"{r['id']} {eng} {row['verdict']} wall={row['wall_s']} "
                  f"found={row['found_plies']}", flush=True)
    out_f.close()


if __name__ == "__main__":
    main()
