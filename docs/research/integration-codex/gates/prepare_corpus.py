#!/usr/bin/env python3
import argparse
import collections
import csv
import pathlib
import re
import sys


parser = argparse.ArgumentParser()
parser.add_argument("repository", type=pathlib.Path)
parser.add_argument("output", type=pathlib.Path)
parser.add_argument("--local-ledger", type=pathlib.Path)
parser.add_argument("--available-only", action="store_true")
args = parser.parse_args()


def ledger(path):
    with path.open(newline="", encoding="utf-8-sig") as handle:
        rows = list(csv.DictReader(handle))
    ids = [row["id"] for row in rows]
    if len(ids) != 241 or len(set(ids)) != 241:
        sys.exit(f"expected 241 unique corpus ids in {path}")
    return {row["id"]: row for row in rows}


def is_sfen(value):
    return re.fullmatch(r"(?:[1-9+plnsgbrkPLNSGBRK]+/){8}[1-9+plnsgbrkPLNSGBRK]+ [bw] [-0-9plnsgbrPLNSGBR]+ [0-9]+", value) is not None


reference = ledger(args.repository / "bench/corpus/corpus.csv")
actual = ledger(args.local_ledger) if args.local_ledger else reference
if reference.keys() != actual.keys():
    sys.exit("local ledger ids differ from the pinned repository ledger")
available = []
complete_by_split = collections.Counter()
missing_by_split = collections.Counter()
for id_, row in reference.items():
    value = actual[id_]["sfen"].strip()
    disclosed = row["sfen"].strip()
    if is_sfen(disclosed) and value != disclosed:
        sys.exit(f"published SFEN differs for {id_}")
    split = row["split"]
    if is_sfen(value):
        available.append((id_, split, "attacker", value))
        complete_by_split[split] += 1
    else:
        missing_by_split[split] += 1
print(f"Corpus valid SFEN counts: {dict(complete_by_split)}", file=sys.stderr)
print(f"Corpus unavailable SFEN counts: {dict(missing_by_split)}", file=sys.stderr)
if missing_by_split and not args.available_only:
    sys.exit("full gate requires all 241 SFENs from --local-ledger")

with (args.repository / "bench/foundation/corpus.tsv").open(newline="", encoding="utf-8") as handle:
    foundation = list(csv.DictReader(handle, delimiter="\t"))
known = {(sfen, role) for _, _, role, sfen in available}
for row in foundation:
    role = "defender" if row["category"] == "edge_evasion" else "attacker"
    sfen = row["sfen"]
    if (sfen, role) not in known:
        known.add((sfen, role))
        available.append((f"foundation/{row['name']}", "fixture", role, sfen))
print(f"Total distinct manifest rows including fixtures: {len(available)}", file=sys.stderr)
with args.output.open("w", newline="", encoding="utf-8") as handle:
    csv.writer(handle, delimiter="\t", lineterminator="\n").writerows(available)
