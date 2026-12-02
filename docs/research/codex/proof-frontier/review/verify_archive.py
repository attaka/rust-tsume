#!/usr/bin/env python3
"""Check the measurement archive, process outcomes, and derived tables."""
import csv
import hashlib
import io
import itertools
import json
import statistics
import tarfile
from collections import Counter, defaultdict
from pathlib import Path

MEASUREMENTS = Path(__file__).resolve().parent.parent / "measurements"
ROOT_IDS = {
    "z076", "z027", "z147", "z206", "okamura-2004", "shichijo-1990",
    "symmetry-2010", "tajima-1999",
}
# Original run specifications as recorded in bde5da8.
SUITES = {
    "root-clock": ("roots.tsv", "clock", 2000, 3, 4, 96),
    "root-fixed": ("roots.tsv", "fixed", 2000, 1, 4, 44),
    "suffix-clock": ("suffixes.tsv", "clock", 1000, 3, 2, 126),
    "mid45-clock": ("mid45.tsv", "clock", 1000, 3, 1, 9),
    "nearby-clock": ("nearby.tsv", "clock", 2000, 3, 1, 9),
}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def tagged(log, tag):
    return [
        dict(field.split("=", 1) for field in line.split("\t")[1:])
        for line in log.splitlines()
        if line.startswith(tag + "\t")
    ]


def outcome(record, stdout, stderr):
    bench = tagged(stdout + "\n" + stderr, "BENCH1")
    checks = tagged(stdout + "\n" + stderr, "INDEPENDENT_DAG_CHECK")
    assert checks == record["check"]
    assert record["external_timeout"] is False
    if not bench:
        assert not record["bench"] and not checks
        assert record["returncode"] == -6 and "memory allocation" in stderr
        return "missing"
    assert bench == [record["bench"]]
    assert record["returncode"] == 0
    (bench,) = bench
    (checker,) = checks
    assert bench["phase"] == "cold" and int(checker["ms"]) >= 0
    assert bench["pv_minimal"] == "0" and bench["warm_pp_hit"] == "0"
    verdict = bench["verdict"]
    if verdict == "mate":
        assert checker["result"] == "Some(true)" and bench["has_exact_dag"] == "1"
        assert int(bench["proof_dag_nodes"]) > 0
        assert int(bench["proven_bound"]) >= int(bench["pvlen"]) > 0
        return "verified_mates"
    assert verdict in {"unknown", "nomate"}
    assert checker["result"] == "None" and bench["has_exact_dag"] == "0"
    assert bench["pvlen"] == bench["proven_bound"] == "-1"
    if verdict == "nomate":
        assert record["id"] == "bare-king-gold" and record["kind"] == "fixed"
    return verdict


def audit_suite(archive, suite, spec, groups):
    fixture, kind, ms, repeats, configs, count = spec
    read = lambda name: archive.extractfile(f"{suite}/{name}").read().decode()
    manifest = json.loads(read("manifest.json"))
    fixture_path = MEASUREMENTS / "fixtures" / fixture
    assert manifest["fixture_sha256"] == digest(fixture_path)
    assert manifest["harness_sha256"] == digest(MEASUREMENTS / "run.py")
    assert (manifest["clock_ms"], manifest["repeats"], len(manifest["configs"])) == (
        ms, repeats, configs,
    )
    assert manifest["rlimit_as_bytes"] == 512 * 1024 * 1024 and manifest["affinity"] == 0
    assert manifest["fixed_visits"] == 2_000 and manifest["fixed_ms"] == 30_000
    fixture_rows = csv.reader(io.StringIO(fixture_path.read_text()), delimiter="\t")
    positions = {name: nominal for name, nominal, *_ in fixture_rows if not name.startswith("#")}
    if suite == "root-clock":
        positions = {name: nominal for name, nominal in positions.items() if name in ROOT_IDS}
    expected = set(itertools.product(range(1, repeats + 1), positions, manifest["configs"]))
    records = list(map(json.loads, read("runs.jsonl").splitlines()))
    assert len(records) == count
    totals = Counter()
    for record in records:
        repeat, name, config = (record[key] for key in ("repeat", "id", "config"))
        expected.remove((repeat, name, config))
        assert record["kind"] == kind and record["nominal"] == positions[name]
        prefix = f"{kind}.{repeat}.{name}.{config}"
        assert record["raw_prefix"] == prefix
        status = outcome(record, read(prefix + ".stdout"), read(prefix + ".stderr"))
        groups[(suite, kind, name, positions[name], config)].append((status, record))
        totals[status] += 1
    assert not expected
    print(f"{suite}: {count} runs, {ms} ms clock setting, {dict(totals)}")


def audit_aggregate(groups):
    aggregate_path = MEASUREMENTS / "aggregate.csv"
    with aggregate_path.open(newline="") as file:
        aggregate = list(csv.DictReader(file))
    original = [row for row in aggregate if row["run"] in SUITES]
    assert len(original) == len(groups)
    for row in original:
        key = tuple(row[name] for name in ("run", "kind", "id", "nominal", "config"))
        records = groups.pop(key)
        counts = Counter(status for status, _ in records)
        assert len(records) == int(row["repeats"])
        for column in ("verified_mates", "mate_without_check", "unknown", "nomate", "missing"):
            assert counts[column] == int(row[column])
        for column in ("visits", "proof_ms"):
            values = [float(r["bench"][column]) for _, r in records if r["bench"]]
            expected = str(statistics.median(values)) if values else ""
            assert expected == row[f"median_{column}"]
        wall = statistics.median(r["wall_s"] for _, r in records)
        assert round(wall, 4) == float(row["median_wall_s"])
    assert not groups


def main():
    groups = defaultdict(list)
    with tarfile.open(MEASUREMENTS / "runs" / "raw.tar.gz") as archive:
        for suite, spec in SUITES.items():
            audit_suite(archive, suite, spec, groups)
    count = len(groups)
    audit_aggregate(groups)
    print(f"{count} aggregate rows matched")
    matched = defaultdict(list)
    with tarfile.open(MEASUREMENTS / "runs" / "matched-2s.tar.gz") as archive:
        audit_suite(archive, "matched-2s", ("matched-2s.tsv", "clock", 2000, 3, 1, 6), matched)
    expected = {"cho022a-25": "verified_mates", "cho022a-45": "unknown"}
    for (_, _, name, _, _), runs in matched.items():
        assert all(status == expected[name] for status, _ in runs)


if __name__ == "__main__":
    main()
