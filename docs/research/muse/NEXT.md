# Next Actions (Muse workstream)

Updated at every cycle boundary. Ordered; the top item is
what runs next.

1. **Cycle 1 (in progress)**: exhaustive certificate
   enumeration on small graphs (n ≤ 5) + single-node mutation
   sweeps; test C1-H1 / C1-H2. Then adversarial subagent
   review, fixes, before/after comparison, push.
2. **Cycle 4 (running in background)**: z206 stage-separated
   benchmark on branch `research/z206-stage-bench`
   (discover / dag / full / disproof41 / strict43, cold,
   deadline 300 s each). Integrate results into
   EXPERIMENTS.md + METRICS.csv when the run lands.
3. **Cycle 2**: structural GHI counterexample generation —
   mutate and compose the known 14-node counterexample;
   biased generator for the pollution topology; classify
   all FalseNoMate instances (C2-H1).
4. **Cycle 3**: DONE (pending adversarial review) —
   SccConditioned sharing reached 100% NoMate confirmation
   with zero false verdicts on all corpora (E3). Former
   plan: SCC-exact (C3-H1), history-conditioned disproof cache
   (C3-H2), TCA-style threshold control (C3-H3). Target:
   ≥ 90% NoMate confirmation, zero false verdicts, on the
   random + structural corpora.
5. **Cycle 5**: pick from Cycle 2–4 outcomes — candidates:
   model extension with estimation/delayed expansion
   (stopgap residual risk), shogi-layer SFEN construction
   of the pollution topology, 59-move stage benchmark.

## Blockers / waiting

- PR #8 awaits the user's merge decision (fixes approved
  2026-12-01 23:10 JST). Cycles continue on stacked branches
  meanwhile; no merge by the agent.

Cycle 5 (done, pending adversarial review): the stale-flag
experiment (C5-H1) — removing aggregation-time flag
re-propagation collapses the stopgap to the unsafe failure
profile exactly (E5). Remaining candidate work after the
five cycles: SFEN-ization of the pollution topology at the
shogi layer; initial-estimation / delayed-expansion model
extensions; TCA proper (C3-H3, still untested); the
Cycle 3 completeness ceiling (step-cap freeze) as a model
termination question.

## Second phase (owner goal, 2026-12-02): Cycles 6-10

Goal: Incremental SCC-conditioned DFPN for production
search, where the full graph is never known upfront.
Complete-graph soundness (Cycles 1-5) must not be confused
with partially-expanded-graph soundness.

6. **Cycle 6**: DONE (pending adversarial review) — naive incremental conditioning collapses on structured corpora (E6); mechanism = empty-signature collision across a merge. Former plan: SCC safety on partially expanded graphs —
   when a newly discovered edge merges SCCs, do cache keys
   computed under the old partition become invalid?
   (C6-H1: naive incremental conditioning is unsound;
   C6-H2: failures need a merge hitting an already-cached
   node on a mate path.)
7. **Cycle 7**: DONE (pending adversarial review) — certificate-based selective reuse wins: sound everywhere, oracle-identical cost on structured corpora (E7). Generation counters are sound but derivation-blind and decide ~nothing on structured corpora. Former plan: incremental SCC maintenance and cache invalidation strategies (drop-on-merge, epoch counters, signature widening), measured for soundness + cost.
8. **Cycle 8**: history-signature compression (SCC-local
   path sets blow up combinatorially in large SCCs;
   candidate: entry-point sets, bitsets, bounded signatures
   with sound fallback).
9. **Cycle 9**: shogi-layer application — SFEN positions
   exhibiting the pollution topology; does the production
   solver's GHI window manifest on real positions?
10. **Cycle 10**: experimental integration into the
    production df-pn behind a feature flag, fair comparison
    against the existing algorithm (wall-clock, solve rate,
    peak memory), as a separate PR. No direct main pushes,
    no unapproved merges.

Each cycle: independent adversarial review, mathematical
basis, counterexamples, measurements, failure records.

## API design note (owner review, 2026-12-02)

Malformed-input handling in the soundness module currently
degrades to false / None / Unknown. The owner notes a
Result-typed API would surface malformed input explicitly
in the long term. Candidate point: the Cycle 10 production
integration, where the model API meets production types —
do not churn the research API mid-program without cause.
