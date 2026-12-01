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
4. **Cycle 3**: disproof-recovery comparison on the model —
   SCC-exact (C3-H1), history-conditioned disproof cache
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
