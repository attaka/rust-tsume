# Stagnation observation driver

Use a release `bench_one` built with `research-stagnation`. The binary must be
built from the exact source revision being measured; save build command, commit,
dirty status, machine, and configuration with results. Run from a fresh output
directory, for example:

```
python3 docs/research/codex/stagnation/run.py --binary target/release/examples/bench_one --out /tmp/stagnation-pilot --kind fixed --ids z076 z010 z027 z147 z206 okamura-2004 symmetry-2010 shichijo-1990 tajima-1999 bare-king-gold lone-rook-cycle
python3 docs/research/codex/stagnation/analyze.py /tmp/stagnation-pilot/z027.r1.on.cold --out /tmp/stagnation-pilot/z027.analysis.csv
```

`run.py` retains each process's full stdout and stderr, raw events, nodes and
metadata, CSV rows for every trial, and a JSON manifest with binary and fixture
SHA-256 hashes. It strips inherited benchmark/trace settings. Runs are cold,
ProofOnly, one process per condition; ON/OFF order alternates by repetition.
Fixed pilot uses 2,000 visits and 30 seconds internal deadline; clock pilot uses
2 seconds internal and a 100 million visit budget. Both have 40 seconds external
kill margin and 256 MiB RLIMIT_AS for the *entire process*, including observer
and search: this is virtual address space, not RSS or a separately reserved
observer allowance. Address-space exhaustion or process kill may yield no
metadata or BENCH1; preserve it as missing, never count it as zero or NoMate.
`--deadline-ms`, `--external-seconds`, `--reps`, and `--address-mb` are explicit
overrides. Run fixed before clock and compare process resource costs and complete
selection sequences before considering longer measurements. A 30-second or longer
search requires the preregistered coverage and decision criteria.

Analyze only traces with metadata and nodes present. The event file is bounded:
`recorded` and `dropped` give coverage by event count, not resource coverage.
When dropped > 0, no trace-based rate is a full-run estimate; inclusive topmost
near-tie totals are observed lower bounds, and exclusive attribution can absorb
unrecorded descendants. Process termination can prevent trace export entirely.
See `PREREG.ja.md` for hypothesis and success criteria.

Each recorded selection is keyed by the exact node SFEN (squares, hands and
turn), attacker role, selected move, and ordered exact SFEN ancestor context.
IDs and hashes alone never establish identity. `first` is separate; subsequent
selections are classified by priority E (a directly observed history sharing
block within the descent), A (one or more internal terminal settlements), B
(pn/dn change), C with or without descendant expansion. E quantifies work
associated with an observed refusal, not its avoidable fraction; ordinary
history-dependent flags or repetitions are not by themselves a sharing refusal.
The unbounded TT can replace a hash-key entry, but no retention loss is directly
established by that counter: D is unobserved, never inferred from replacements.
A is internal settlement, not an independently verified proof. Depth is the
recorded selection depth. Per-class visits, estimate nodes and elapsed time are
exclusive: direct child event inclusives are subtracted, so nested work is not
summed twice. History and repetition event counts are inclusive and overlap.

The separate summary selects C without expansion or settlement and with an
eligible alternate gap <= 1, then sums only selections having no selected
ancestor in that same set. Its visit share divides by root visits. This is an
inclusive, unoverlapped measure of the observed qualifying subtrees, not a sum
of all nested C events. It reports estimate nodes and elapsed nanoseconds too;
these exclude time outside selected descents and cannot represent full-run wall
time. Raw `gap` may include ineligible children; only `eligible_gap` can qualify
an alternate. Missing eligible gaps are excluded. Thresholds, outcomes, TT and
history counters remain in the raw files for further inspection. Trace-on versus
trace-off result, visit, search counters and fixed-budget selection equality must
be checked separately; wall-time deadlines can legitimately change the path.

A schema-1 cap makes all exclusive resource attribution and near-tie resource
shares unavailable in the output. Distribution and depth counts remain only
those in the recorded prefix and are right-censored. The distribution file
retains outcomes, eligible gaps (including missing), and thresholds; the
concentration file reports the 20 most repeated exact contexts with a digest
for display only. Depth-level counts permit C/no-expansion and near rates to be
computed against all events at that depth, with missing eligible gaps shown
separately. `root_unselected_visits` covers root work outside recorded recursive
selection intervals. Internal `settled` records newly recognized terminal labels;
it does not count every aggregate pn/dn transition to zero. E says a block was
observed somewhere in a selected descent, not that the block caused that edge's
revisit.

C uses the narrow settlement counter described above; aggregate-only progress
can be included, so near-C resource share is optimistic for the registered
no-settlement hypothesis. The runner stops after a nonzero exit or external
kill, retaining that run; it does not silently proceed after a failed condition.
The manifest records machine and Git state as seen from the working directory,
which must be checked against the build provenance of the supplied binary.
