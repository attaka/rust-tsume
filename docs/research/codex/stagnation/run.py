#!/usr/bin/env python3
"""Run bounded ProofOnly trials and retain all artifacts; see README.md."""
import argparse
import csv
import hashlib
import json
import os
import platform
from pathlib import Path
import resource
import subprocess
import time

HERE = Path(__file__).resolve().parent


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--binary', type=Path, required=True, help='release bench_one executable')
    p.add_argument('--out', type=Path, required=True, help='new output directory')
    p.add_argument('--problems', type=Path, default=HERE / 'problems.tsv')
    p.add_argument('--ids', nargs='+', required=True)
    p.add_argument('--kind', choices=['fixed', 'clock'], required=True)
    p.add_argument('--visits', type=int, default=2000)
    p.add_argument('--deadline-ms', type=int, help='default: 30000 fixed, 2000 clock')
    p.add_argument('--external-seconds', type=float, default=40)
    p.add_argument('--address-mb', type=int, default=256)
    p.add_argument('--reps', type=int, default=1)
    args = p.parse_args()
    assert args.visits > 0 and args.address_mb > 0 and args.reps > 0
    binary = args.binary.resolve(strict=True)
    rows = {}
    with args.problems.open() as f:
        for row in csv.reader(f, delimiter='\t'):
            if row and not row[0].startswith('#'):
                if len(row) != 3 or row[0] in rows:
                    raise ValueError(f'invalid/duplicate fixture {row}')
                rows[row[0]] = row[2]
    missing = set(args.ids) - rows.keys()
    if missing:
        p.error(f'unknown ids: {sorted(missing)}')
    args.out.mkdir(parents=True, exist_ok=False)
    deadline = args.deadline_ms or (30000 if args.kind == 'fixed' else 2000)
    budget = args.visits if args.kind == 'fixed' else 100_000_000
    manifest = {'binary': str(binary), 'binary_sha256': hashlib.sha256(binary.read_bytes()).hexdigest(),
                'fixtures_sha256': hashlib.sha256(args.problems.read_bytes()).hexdigest(),
                'kind': args.kind, 'deadline_ms': deadline, 'external_seconds': args.external_seconds,
                'visit_budget': budget, 'address_mb': args.address_mb, 'reps': args.reps,
                'ids': args.ids, 'clock': 'monotonic', 'mode': 'proof_only',
                'platform': platform.platform(), 'machine': platform.machine(),
                'git_head': subprocess.run(['git', 'rev-parse', 'HEAD'], capture_output=True, text=True).stdout.strip(),
                'git_status': subprocess.run(['git', 'status', '--short'], capture_output=True, text=True).stdout}
    (args.out / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    records = []
    for rep in range(args.reps):
        for pid in args.ids:
            for enabled in ([False, True] if rep % 2 == 0 else [True, False]):
                name = f'{pid}.r{rep+1}.{ "on" if enabled else "off"}'
                prefix = (args.out / name).resolve()
                env = {k: v for k, v in os.environ.items() if not k.startswith('RT_')}
                env.update(RT_BENCH_SFEN=rows[pid], RT_BENCH_SOLVE_MODE='proof_only',
                           RT_BENCH_PROOF_ONLY='1', RT_BENCH_REPEAT='0',
                           RT_BENCH_VISIT_BUDGET=str(budget), RT_BENCH_DEADLINE_MS=str(deadline))
                env.pop('RT_STAGNATION_TRACE', None)
                if enabled:
                    env['RT_STAGNATION_TRACE'] = str(prefix)
                def limit():
                    n = args.address_mb * 1024 * 1024
                    resource.setrlimit(resource.RLIMIT_AS, (n, n))
                start = time.monotonic()
                try:
                    proc = subprocess.run([str(binary)], env=env, stdout=subprocess.PIPE,
                                          stderr=subprocess.PIPE, timeout=args.external_seconds,
                                          preexec_fn=limit)
                    out, err, code, timed = proc.stdout, proc.stderr, proc.returncode, False
                except subprocess.TimeoutExpired as e:
                    out, err, code, timed = e.stdout or b'', e.stderr or b'', '', True
                wall = time.monotonic() - start
                Path(str(prefix) + '.stdout').write_bytes(out)
                Path(str(prefix) + '.stderr').write_bytes(err)
                line = next((s for s in out.decode(errors='replace').splitlines() if s.startswith('BENCH1\t')), '')
                bench = dict(field.split('=', 1) for field in line.split('\t')[1:] if '=' in field)
                record = {'name': name, 'problem': pid, 'rep': rep+1, 'trace': int(enabled),
                          'returncode': code, 'external_timeout': int(timed), 'wall_seconds': wall,
                          'bench_present': int(bool(line)), 'bench_json': json.dumps(bench, sort_keys=True)}
                records.append(record)
                with (args.out / 'runs.csv').open('w', newline='') as f:
                    writer = csv.DictWriter(f, fieldnames=record.keys())
                    writer.writeheader(); writer.writerows(records)
                print(name, 'timeout' if timed else code, f'{wall:.3f}s', flush=True)
                if timed or code != 0:
                    raise SystemExit(f'{name}: stopped after failed process; inspect retained artifacts')

if __name__ == '__main__':
    main()
