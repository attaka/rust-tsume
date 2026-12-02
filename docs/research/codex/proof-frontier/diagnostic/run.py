#!/usr/bin/env python3
"""Run the standalone proof comparison and optionally analyze a PR #14 trace."""

import argparse
import csv
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import resource
import subprocess
import sys
import tempfile
import urllib.request

HERE = Path(__file__).resolve().parent
CORPUS = HERE.parent / "corpus"
MIDPOINTS = HERE.parent / "measurements" / "fixtures" / "mid45.tsv"
ADDRESS_MIB = 512
NODE_LIMIT = 100_000
TIME_MS = 2_000
MATE_IN_ONE = "8k/9/8P/9/9/9/9/9/7R1 b G 1"


def fields(out, tag):
    lines = [line for line in out.splitlines() if line.startswith(tag + "\t")]
    if len(lines) != 1:
        raise ValueError(f"expected one {tag} line, got {len(lines)}")
    return dict(field.split("=", 1) for field in lines[0].split("\t")[1:])


def set_limit():
    n = ADDRESS_MIB * 1024 * 1024
    resource.setrlimit(resource.RLIMIT_AS, (n, n))


def process(argv, env=None):
    return subprocess.run(argv, env=env, text=True, capture_output=True, check=True,
                          timeout=6, preexec_fn=set_limit)


def write_rows(path, rows):
    with path.open("w", newline="") as file:
        writer = csv.DictWriter(file, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def suffixes():
    positions = {}
    with (CORPUS / "suffixes.csv").open(newline="") as file:
        for row in csv.DictReader(file):
            positions[row["source"], int(row["remaining"])] = row["sfen"]
    with MIDPOINTS.open(newline="") as file:
        for label, remaining, sfen in csv.reader(file, delimiter="\t"):
            source = label.removesuffix(f"-{remaining}")
            positions[source, int(remaining)] = sfen
    return positions


def private_kif(source, entry, kif_dir, work):
    if kif_dir:
        data = (kif_dir / f"{source}.kif").read_bytes()
    else:
        with urllib.request.urlopen(entry["url"], timeout=20) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != entry["sha256"]:
        raise ValueError(f"unrecognized KIF bytes for {source}")
    path = work / f"{source}.utf8"
    path.write_text(data.decode("cp932"), encoding="utf-8")
    return path


def proof_rows(binary, case, sfen, first):
    results = []
    for mode in ("unrestricted", "forced-first"):
        extra = [first] if mode == "forced-first" else []
        out = process([binary, mode, str(NODE_LIMIT), str(TIME_MS), sfen, *extra]).stdout
        row = fields(out, "FRONTIER_DIAGNOSTIC")
        if row.pop("source_move") != (first if extra else "-"):
            raise ValueError(f"source mismatch for {case} in {mode}")
        certified = row.pop("certified_move")
        if row["status"] == "mate" and extra and certified != first:
            raise ValueError(f"wrong certified first move for {case}")
        results.append(dict(source=case[0], remaining=case[1], **row,
                            certified_move_matches_source="-" if certified == "-" else int(certified == first)))
    return results


def trace_rows(binary, case, sfen, moves, work):
    work = work / f"{case[0]}-{case[1]}"
    work.mkdir()
    bench = {key: value for key, value in os.environ.items() if not key.startswith("RT_")}
    prefix = work / "pr14"
    bench.update(RT_BENCH_SFEN=sfen, RT_BENCH_DEADLINE_MS=str(TIME_MS),
                 RT_BENCH_VISIT_BUDGET="2000", RT_BENCH_SOLVE_MODE="proof_only",
                 RT_BENCH_REPEAT="0", RT_EST_DEPTH="1", RT_EST_BUDGET="300",
                 RT_EST_LAZY="0", RT_STAGNATION_TRACE=str(prefix))
    result = fields(process([binary], env=bench).stdout, "BENCH1")
    path = work / "source-moves"
    path.write_text("\n".join(moves) + "\n", encoding="utf-8")
    checked = process([sys.executable, HERE / "trace_prefix.py", f"{prefix}.cold", sfen, path])
    summary = fields(checked.stderr, "TRACE_PREFIX")
    del summary["first_departure_selected_move"]
    # Keep only numerical fields and relations, never moves or raw traces.
    rows = []
    for row in csv.DictReader(io.StringIO(checked.stdout), delimiter="\t"):
        del row["first_departing_move"]
        rows.append(dict(source=case[0], remaining=case[1], **row))
    return dict(source=case[0], remaining=case[1], outcome=result["verdict"], **summary), rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True, help="release frontier-diagnostic")
    parser.add_argument("--trace-binary", type=Path, help="release PR #14 bench_one")
    parser.add_argument("--kif-dir", type=Path, help="private cached KIFs, downloaded if omitted")
    parser.add_argument("--remaining", type=int, nargs="+", default=[25, 45, 65])
    parser.add_argument("--out", type=Path, required=True, help="new output directory")
    args = parser.parse_args()
    args.binary = args.binary.resolve(strict=True)
    if args.trace_binary:
        args.trace_binary = args.trace_binary.resolve(strict=True)
    positions = suffixes()
    with (CORPUS / "sources.tsv").open(newline="") as file:
        sources = {entry["source"]: entry for entry in csv.DictReader(file, delimiter="\t")}
    args.out.mkdir(parents=True)
    proof = proof_rows(args.binary, ("mate-in-one", 1), MATE_IN_ONE, "G*1b")
    if proof[1]["status"] != "mate" or proof[1]["checked_upper_bound"] != "1":
        raise ValueError("forced-first positive control failed")
    summaries, prefixes = [], []
    with tempfile.TemporaryDirectory(prefix="frontier-private-") as temporary:
        work = Path(temporary)
        for source, entry in sources.items():
            kif = private_kif(source, entry, args.kif_dir, work)
            remaining_values = sorted(set(args.remaining) | ({1} if source == "cho024" else set()))
            for remaining in remaining_values:
                case = (source, remaining)
                sfen = positions[case]
                validated = process([args.binary, "published-prefix", sfen, kif, str(remaining)])
                moves = validated.stdout.split()
                if len(moves) != remaining:
                    raise ValueError(f"wrong source suffix length for {case}")
                paired = proof_rows(args.binary, case, sfen, moves[0])
                if case == ("cho024", 1) and any(
                    row["status"] != "mate" or row["checked_upper_bound"] != "1" for row in paired
                ):
                    raise ValueError("cho024 mate-in-one positive control failed")
                proof.extend(paired)
                if args.trace_binary and remaining != 1:
                    summary, prefix_rows = trace_rows(args.trace_binary, case, sfen, moves, work)
                    summaries.append(summary)
                    prefixes.extend(prefix_rows)
    write_rows(args.out / "proof.csv", proof)
    if summaries:
        write_rows(args.out / "trajectory.csv", summaries)
        write_rows(args.out / "trajectory_prefix.csv", prefixes)
    manifest = {
        "platform": platform.platform(),
        "affinity": sorted(os.sched_getaffinity(0)),
        "address_mib": ADDRESS_MIB,
        "diagnostic_sha256": hashlib.sha256(args.binary.read_bytes()).hexdigest(),
        "trace_sha256": hashlib.sha256(args.trace_binary.read_bytes()).hexdigest() if args.trace_binary else None,
        "engine_base": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=HERE, text=True).strip(),
        "remaining": args.remaining,
    }
    (args.out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
