# First defender replies in Symmetry

After the published first check at residual 45, the published king reply
`2f3g` was the only legal reply whose child remained Unknown under the
one-second verified-TT budget. It used a median 215,424 outer visits
and 1,003 ms. The other three replies each produced a checked strict-mate DAG
in all three runs, using median 10-295 visits. All six replies at residual 25
produced checked DAGs in all three runs, with 1-19,446 median visits.

| Root residual | Reply ID | Reply | Interposition | Checked mates | Checked upper bound (plies from child) | Median outer visits |
|---:|---:|---|---|---:|---:|---:|
| 45 | 1 | `2f1e` | No | 3/3 | 5 | 15 |
| 45 | 2 | `2f1f` | No | 3/3 | 3 | 10 |
| 45 | 3 | `2f3g` | No | 0/3 | — | 215,424 |
| 45 | 4 | `R*2g` | Yes | 3/3 | 9 | 295 |
| 25 | 1 | `8d7c` | No | 3/3 | 1 | 1 |
| 25 | 2 | `8d9d` | No | 3/3 | 7 | 31 |
| 25 | 3 | `8d9e` | No | 3/3 | 19 | 1,326 |
| 25 | 4 | `R*8e` | Yes | 3/3 | 27 | 19,446 |
| 25 | 5 | `R*8f` | Yes | 3/3 | 5 | 21 |
| 25 | 6 | `R*8g` | Yes | 3/3 | 7 | 24 |

Every legal reply is included, with IDs following legal move generation order.
The verifier independently replayed each child's candidate DAG. Every child
started as a fresh problem with empty ancestor history, its own cold process,
and a separate one-second internal deadline on CPU 0. The process virtual
address cap was 512 MiB, including the 256 MiB TT. The cumulative budget is
up to one second per reply per repeat. The checked child results do not form
a root certificate and the Unknown child is unresolved under this budget.

`results/replies.csv` preserves the 30 trials. `None` in
`independent_dag_check` means no candidate DAG was checked. The companion
manifest records the Phase T revision, wrapper binary and harness hashes,
and fixture digest.

## Reproduce

Build the [diagnostic](README.md#reproduce) and prepare the
[baseline harness](../measurements/README.md) with the Phase T verified-TT
binary at its expected path. Generate private fixtures from the validated KIF
and the tracked SFENs. `source-replies` checks the source move, enumerates every
legal defence, and emits a 1-based ID, USI reply, interposition flag, and child
SFEN. The Python wrapper also records whether the reply follows the validated
published sequence. Omit `--kif-dir` to let it download the original into
temporary storage and verify its archived SHA-256.

```sh
diagnostic=docs/research/codex/proof-frontier/diagnostic
python3 -B "$diagnostic/reply_fixtures.py" \
  --binary "$diagnostic/target/release/frontier-diagnostic" \
  --out /tmp/symmetry-replies-private
python3 /path/to/baseline/run.py --configs phaseT-verified-tt --kinds clock \
  --clock-ms 1000 --reps 3 --cpu 0 --external 6 \
  --problems /tmp/symmetry-replies-private/cases.tsv \
  --out /tmp/symmetry-replies-rerun
```
