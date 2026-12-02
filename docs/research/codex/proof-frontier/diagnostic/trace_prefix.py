#!/usr/bin/env python3
"""Compare a validated source prefix to actual recursive selections in a PR #14 trace."""

import argparse
import csv
import sys
from collections import defaultdict
from pathlib import Path


def read_trace(prefix, expected_sfen):
    def reader(suffix):
        return Path(f"{prefix}.{suffix}.tsv").open(newline="")

    with reader("meta") as file:
        (meta,) = csv.DictReader(file, delimiter="\t")
        if meta["schema"] != "1":
            raise ValueError(f"unsupported schema {meta['schema']}")
    with reader("nodes") as file:
        nodes = {}
        for row in csv.DictReader(file, delimiter="\t"):
            node = int(row["node"])
            if node in nodes:
                raise ValueError(f"duplicate arena node {node}")
            nodes[node] = row["sfen"]
    if int(meta["recorded"]) and nodes.get(0) != expected_sfen:
        raise ValueError("trace root differs from the supplied canonical SFEN")

    events = []
    children = defaultdict(list)
    contexts = {}
    event_contexts = []
    arrivals = defaultdict(set)
    with reader("events") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            event = int(row["id"])
            depth = int(row["depth"])
            parent = int(row["parent_event"]) if row["parent_event"] else None
            parent_node = int(row["parent_node"])
            child_node = int(row["child_node"])
            if event != len(events):
                raise ValueError("event IDs must be consecutive in selection order")
            if parent is None:
                if depth != 1 or parent_node != 0:
                    raise ValueError(f"invalid root context on event {event}")
            else:
                if not 0 <= parent < event:
                    raise ValueError(f"invalid parent selection on event {event}")
                parent_row = events[parent]
                if depth != int(parent_row["depth"]) + 1 or parent_node != int(parent_row["child_node"]):
                    raise ValueError(f"inconsistent arena context on event {event}")
            # PR #14 encodes the child role, opposite to the selecting side.
            if int(row["attacker"]) != int(depth % 2 == 0):
                raise ValueError(f"role disagrees with depth on event {event}")
            # Intern ancestor chains structurally using exact SFEN equality.
            # The trace has one fixed attacker, identified by the root turn.
            child_role = int(row["attacker"])
            parent_board = (nodes[parent_node], 1 - child_role)
            child_board = (nodes[child_node], child_role)
            prior = None if parent is None else event_contexts[parent]
            context = contexts.setdefault((prior, parent_board), len(contexts))
            event_contexts.append(context)
            arrivals[child_board].add(context)
            events.append(row)
            children[parent].append(row)
    if len(events) != int(meta["recorded"]):
        raise ValueError("event count differs from trace metadata")
    overlap = {
        "distinct_selected_child_positions": len(arrivals),
        "positions_in_multiple_ancestor_contexts": sum(len(paths) > 1 for paths in arrivals.values()),
        "maximum_contexts_per_position": max(map(len, arrivals.values()), default=0),
    }
    return meta, children, overlap


def prefix_selections(source_moves, children):
    """Group visits to a node only when their complete ancestry followed the source."""
    incoming = [None]
    for ply, source in enumerate(source_moves, 1):
        rows = sorted((row for event in incoming for row in children.get(event, ())),
                      key=lambda row: int(row["id"]))
        side = "attack" if ply % 2 else "defence"
        if not rows:
            yield (ply, side, 0, 0, 0, "unknown", "-", "unknown", "-", "-")
            break
        attempted = list(dict.fromkeys(row["move"] for row in rows))
        incoming = [int(row["id"]) for row in rows if row["move"] == source]
        first = attempted[0]
        ordinal = attempted.index(source) + 1 if incoming else "unknown"
        yield (ply, side, len({row["parent_node"] for row in rows}), len(rows), len(attempted),
               "match" if first == source else "departure",
               first if first != source else "-", ordinal,
               int(rows[0]["id"]), incoming[0] if incoming else "-")
        if not incoming:
            break


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", help="trace prefix including the .cold phase suffix")
    parser.add_argument("sfen", help="original root in canonical SFEN")
    parser.add_argument("moves", type=argparse.FileType(), help="validated USI moves, one per line or - for stdin")
    args = parser.parse_args()
    moves = args.moves.read().split()
    if not moves:
        parser.error("source prefix must contain at least one move")

    meta, children, overlap = read_trace(args.trace, args.sfen)
    rows = list(prefix_selections(moves, children))
    first_departure = next((row for row in rows if row[5] == "departure"), None)
    last_selected = max((row[0] for row in rows if isinstance(row[7], int)), default=0)
    summary = {
        "recorded": meta["recorded"],
        "dropped": meta["dropped"],
        "root_visits": meta["root_visits"],
        "source_prefix_plies": len(moves),
        "deepest_source_selection_ply": last_selected,
        "first_departure_ply": first_departure[0] if first_departure else "unknown",
        "first_departure_side": first_departure[1] if first_departure else "unknown",
        "first_departure_selected_move": first_departure[6] if first_departure else "unknown",
        **overlap,
    }
    print("TRACE_PREFIX", *(f"{key}={value}" for key, value in summary.items()), sep="\t", file=sys.stderr)
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(("ply", "side", "arena_nodes", "selection_events", "distinct_selected_moves",
                     "first_relation", "first_departing_move", "source_selection_ordinal",
                     "first_event_id", "source_first_event_id"))
    writer.writerows(rows)


if __name__ == "__main__":
    main()
