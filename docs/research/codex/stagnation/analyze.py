#!/usr/bin/env python3
"""Summarize a schema-1 cold trace; fail closed on missing identity or hierarchy."""
import argparse
from collections import defaultdict
import csv
import hashlib
from pathlib import Path


def read(path):
    with path.open(newline='') as f:
        return list(csv.DictReader(f, delimiter='\t'))


def main():
    p = argparse.ArgumentParser()
    p.add_argument('prefix', type=Path, help='prefix including .cold')
    p.add_argument('--out', type=Path, required=True)
    args = p.parse_args()
    meta, = read(Path(str(args.prefix)+'.meta.tsv'))
    if meta['schema'] != '1':
        raise ValueError('unknown schema')
    boards = {r['node']: r['sfen'] for r in read(Path(str(args.prefix)+'.nodes.tsv'))}
    events = read(Path(str(args.prefix)+'.events.tsv'))
    if len(events) != int(meta['recorded']):
        raise ValueError('trace incomplete')
    seen, contexts, totals = set(), [], defaultdict(lambda: defaultdict(int))
    children = defaultdict(list)
    near_top = []
    concentration = defaultdict(lambda: defaultdict(int))
    distributions = defaultdict(int)
    for i, e in enumerate(events):
        if int(e['id']) != i:
            raise ValueError('event ids not consecutive')
        pe = int(e['parent_event']) if e['parent_event'] else None
        if pe is not None and (pe >= i or events[pe]['child_node'] != e['parent_node']):
            raise ValueError('broken event ancestry')
        if e['parent_node'] not in boards or e['child_node'] not in boards:
            raise ValueError('missing concrete board')
        if pe is not None:
            children[pe].append(i)
        # Persistent interned tuple of exact SFENs: Python hashes only index exact equality.
        context = (contexts[pe], boards[e['parent_node']]) if pe is not None else (None, boards[e['parent_node']])
        contexts.append(context)
        key = (context, e['move'], e['attacker'])
        first = key not in seen
        seen.add(key)
        if first:
            category = 'first'
        elif int(e['history_blocks']):
            category = 'E'
        elif int(e['settled']):
            category = 'A'
        elif (e['pre_pn'], e['pre_dn']) != (e['post_pn'], e['post_dn']):
            category = 'B'
        else:
            category = 'C_expansion' if int(e['expansions']) else 'C_no_expansion'
        e['_class'] = category
        bucket = (e['depth'], category, e['outcome'], e['eligible_gap'] or 'missing', e['threshold_pn'], e['threshold_dn'])
        distributions[bucket] += 1
        concentration[key]['selections'] += 1
        concentration[key]['revisits'] += int(not first)
        concentration[key]['depth'] = e['depth']
        concentration[key]['last_class'] = category
        eligible = (category == 'C_no_expansion' and e['eligible_gap'] != '' and int(e['eligible_gap']) <= 1)
        e['_near'] = eligible
        ancestor_near = pe is not None and events[pe]['_ancestor_near']
        e['_ancestor_near'] = ancestor_near or eligible
        if eligible and not ancestor_near:
            near_top.append(i)
    for i, e in enumerate(events):
        for depth in ('all', e['depth']):
            out = totals[(depth, e['_class'])]
            out['events'] += 1
            out['eligible_gap_le_1'] += int(e['_near'])
            out['eligible_gap_missing'] += int(e['eligible_gap'] == '')
            for field in ('visits', 'estimate_nodes', 'elapsed_ns'):
                exclusive = int(e[field]) - sum(int(events[c][field]) for c in children[i])
                if exclusive < 0:
                    raise ValueError(f'negative exclusive {field} at {i}')
                out['exclusive_'+field] += exclusive
            out['history_blocks_inclusive_events'] += int(int(e['history_blocks']) > 0)
            out['repetitions_inclusive_events'] += int(int(e['repetitions']) > 0)
    root_visits = int(meta['root_visits'])
    summary = {'root_visits': root_visits, 'root_estimate_nodes': meta['root_estimate_nodes'],
               'recorded': meta['recorded'], 'dropped': meta['dropped'],
               'near_unoverlapped_events': len(near_top)}
    for field in ('visits', 'estimate_nodes', 'elapsed_ns'):
        summary['near_unoverlapped_'+field] = sum(int(events[i][field]) for i in near_top)
    summary['near_visit_share'] = (summary['near_unoverlapped_visits']/root_visits if root_visits else '')
    with args.out.open('w', newline='') as f:
        fields = ['depth', 'class', 'events', 'eligible_gap_le_1', 'eligible_gap_missing', 'exclusive_visits',
                  'exclusive_estimate_nodes', 'exclusive_elapsed_ns', 'history_blocks_inclusive_events',
                  'repetitions_inclusive_events']
        writer = csv.DictWriter(f, fieldnames=fields); writer.writeheader()
        for (depth, category), values in sorted(totals.items(), key=lambda x: (x[0][0] != 'all', int(x[0][0]) if x[0][0] != 'all' else -1, x[0][1])):
            row = dict(depth=depth, **{'class': category}, **values)
            if int(meta['dropped']):
                for field in ('exclusive_visits', 'exclusive_estimate_nodes', 'exclusive_elapsed_ns'):
                    row[field] = ''
            writer.writerow(row)
    if int(meta['dropped']):
        for field in ('near_unoverlapped_visits', 'near_unoverlapped_estimate_nodes', 'near_unoverlapped_elapsed_ns', 'near_visit_share'):
            summary[field] = ''
    summary['root_unselected_visits'] = (root_visits - sum(int(e['visits']) for e in events if not e['parent_event'])) if not int(meta['dropped']) else ''
    with Path(str(args.out)+'.summary.csv').open('w', newline='') as f:
        writer = csv.DictWriter(f, fieldnames=summary.keys()); writer.writeheader(); writer.writerow(summary)
    with Path(str(args.out)+'.distribution.csv').open('w', newline='') as f:
        writer = csv.writer(f); writer.writerow(['depth', 'class', 'outcome', 'eligible_gap', 'threshold_pn', 'threshold_dn', 'events'])
        for key, count in sorted(distributions.items()): writer.writerow([*key, count])
    with Path(str(args.out)+'.concentration.csv').open('w', newline='') as f:
        writer = csv.writer(f); writer.writerow(['context_sha256_display_only', 'move', 'attacker', 'depth', 'selections', 'revisits', 'last_class'])
        for key, value in sorted(concentration.items(), key=lambda item: item[1]['revisits'], reverse=True)[:20]:
            context, move, attacker = key
            writer.writerow([hashlib.sha256(repr(context).encode()).hexdigest(), move, attacker, value['depth'], value['selections'], value['revisits'], value['last_class']])

if __name__ == '__main__':
    main()
