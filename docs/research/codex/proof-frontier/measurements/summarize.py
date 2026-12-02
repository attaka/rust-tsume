#!/usr/bin/env python3
"""Summarize the archived JSONL without extracting logs to disk."""
import collections, csv, json, statistics, tarfile
from pathlib import Path
here = Path(__file__).resolve().parent
groups = collections.defaultdict(list)
with tarfile.open(here / 'runs/raw.tar.gz', 'r:gz') as archive:
    for member in archive.getmembers():
        if member.name.endswith('/runs.jsonl'):
            run = member.name.split('/')[0]
            for line in archive.extractfile(member):
                r = json.loads(line)
                groups[(run, r['kind'], r['id'], r['nominal'], r['config'])].append(r)
fields = ['run', 'kind', 'id', 'nominal', 'config', 'repeats', 'verified_mates', 'mate_without_check', 'unknown', 'nomate', 'missing', 'median_visits', 'median_proof_ms', 'median_wall_s']
with (here / 'aggregate.csv').open('w', newline='') as output:
    writer = csv.DictWriter(output, fieldnames=fields)
    writer.writeheader()
    for (run, kind, name, nominal, config), rows in sorted(groups.items()):
        def count(pred): return sum(pred(r) for r in rows)
        def median(key):
            values = [float(r['bench'][key]) for r in rows if key in r['bench']]
            return statistics.median(values) if values else ''
        def checked(r): return any(x.get('result') == 'Some(true)' for x in r['check'])
        writer.writerow(dict(run=run, kind=kind, id=name, nominal=nominal, config=config,
            repeats=len(rows), verified_mates=count(lambda r: r['bench'].get('verdict') == 'mate' and checked(r)),
            mate_without_check=count(lambda r: r['bench'].get('verdict') == 'mate' and not checked(r)),
            unknown=count(lambda r: r['bench'].get('verdict') == 'unknown'),
            nomate=count(lambda r: r['bench'].get('verdict') == 'nomate'), missing=count(lambda r: not r['bench']),
            median_visits=median('visits'), median_proof_ms=median('proof_ms'),
            median_wall_s=round(statistics.median(r['wall_s'] for r in rows), 4)))
