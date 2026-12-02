#!/usr/bin/env python3
"""Generate private fixture SFENs for the Symmetry legal-reply comparison."""

import argparse
import csv
from pathlib import Path
import tempfile

from run import CORPUS, private_kif, process, suffixes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--kif-dir", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)

    with (CORPUS / "sources.tsv").open(newline="") as file:
        (source,) = (row for row in csv.DictReader(file, delimiter="\t") if row["source"] == "cho022a")
    positions = suffixes()
    args.out.mkdir(mode=0o700)
    with (
        tempfile.TemporaryDirectory(prefix="frontier-private-") as work,
        (args.out / "cases.tsv").open("x") as fixtures,
        (args.out / "moves.tsv").open("x") as replies,
    ):
        kif = private_kif("cho022a", source, args.kif_dir, Path(work))
        for remaining, expected in ((45, 4), (25, 6)):
            sfen = positions["cho022a", remaining]
            first, source_reply = process(
                [binary, "published-prefix", sfen, kif, str(remaining), "2"]
            ).stdout.split()
            rows = process([binary, "source-replies", sfen, first]).stdout.splitlines()
            if len(rows) != expected:
                raise ValueError(f"unexpected legal-reply count for remaining {remaining}")
            for row in rows:
                reply_id, reply, interposition, child = row.split("\t")
                label = f"cho022a-{remaining}-reply-{reply_id}"
                fixtures.write(f"{label}\t{remaining - 2}\t{child}\n")
                replies.write(
                    f"{label}\t{remaining}\t{reply_id}\t{reply}\t{interposition}\t{int(reply == source_reply)}\n"
                )


if __name__ == "__main__":
    main()
