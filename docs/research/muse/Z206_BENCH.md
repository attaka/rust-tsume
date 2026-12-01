# z206 Stage-Separated Benchmark (Cycle 4, Muse workstream)

Baseline for Issue #7 milestone 1: z206 (nominal 43) split
into stages, measured at **main `85bed7c`** with the harness
`examples/z206_stages.rs` on this branch. One process per
stage (cold start). Production code is unmodified.

## Corrections after the PR #9 review (2026-12-01)

The first version of this record (head c6e24e2) contained
three defects, all pointed out by the external review and
fixed here:

- **P1 — wrong solver conditions.** The independent-solver
  stages ran with `Solver::new` defaults, i.e.
  `exclude_mudaai = true`, which measures the nominal line,
  not the strict distance. They were re-measured with
  `set_exclude_mudaai(false)` explicitly set. The verdicts
  did not change (both still time out at 300 s), but the
  first measurement was not evidence about strict distance
  and is superseded.
- **P2 — two misreadings retracted.** (1) "Verified-DAG
  acquisition costs ~54 s beyond discovery" is retracted:
  ProofDagOnly and Full explore identical node counts and
  both retain proofs, yet their search times differ by
  ~54 s, and two identical dag-stage runs here differ by
  ~10 s (162.6 s vs 152.1 s proof time). On this shared VM
  the difference cannot be attributed to DAG bookkeeping.
  (2) "The strict distance is somewhere in 43..=53" is
  retracted: the only independently proven fact is a mate
  in **at most 53** plies. No lower bound has been proven;
  43 is the nominal length of the composed work, not a
  proven bound.
- **P3 — reproducibility gaps closed.** Timed-out stages
  now emit their own TSV rows (internal timeout in the
  harness), all settings and the base commit are recorded
  in the TSV header, and the DAG size is reported both as
  the timings aggregate and as the root proof DAG alone
  (see below). Sakui (composed-line) derivation was **not**
  independently measured: `bench/problems_core.tsv` stores
  no sakui line for z206, and the derivation route inside
  Full (`pv_minimal`) never completed. This remains open.

## Conditions

- SFEN: `l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1` (from `bench/problems_core.tsv`, stated 43)
- Machine: Muse VM, AMD EPYC 9D25, 1.5 shared vCPU /
  6 GiB allocation (nproc 4, host RAM visible 8 GiB).
  Wall-clock times are therefore *not* comparable to runs
  on the user's hardware; visits/nodes are.
- df-pn stages: internal deadline 300 s, visit budget
  100,000,000, default estimation (depth 3, budget 1200),
  dominance on, keep-proofs on.
- Independent-solver stages: `Solver::new(u64::MAX)` with
  `set_exclude_mudaai(false)` (strict conditions), internal
  timeout 300 s enforced by the harness; a timeout is a
  data point, never a verdict.
- Raw output: `z206-stage-results.tsv` (worktree root),
  including settings and base commit in its header.

## Results (2026-12-01, cold)

| Stage | Mode | Verdict | Time | Key numbers |
|---|---|---|---|---|
| (a) Mate discovery | ProofOnly | **mate** | proof 109,010 ms / total 109,015 ms | PV 53 plies, proven_bound 53, visits 75,682, nodes 50,527, est_nodes 6,229,990, max_depth 57, RSS 20 MB |
| (b) Verified ProofDag | ProofDagOnly | **mate** | total 152,467 ms (re-run; first run 162,891 ms) | root proof DAG alone: 2,445 nodes / 121,032 bytes; timings aggregate (working DAG + final DAGs): 18,370 nodes / 631,188 bytes; harvest verify 149 ms, root verify 191 ms, RSS 23 MB |
| (c) Strict shortest | Full | **unknown** (300 s deadline) | proof 108,946 ms, then refine_andor 190,859 ms unfinished | proven_bound stays 53, RSS 283 MB |
| (d1) Shorter-length disproof | Solver, bound 41, strict | **timeout** (internal 300 s) | 300,026 ms | no verdict, RSS 264 MB |
| (d2) Strict confirmation | Solver, bound 43, strict | **timeout** (internal 300 s) | 300,016 ms | no verdict, RSS 264 MB |

## Reading

- C4-H1 is supported on this data: mate *discovery*
  succeeds (stages a/b), and the failure is concentrated
  in stage (c) — the strict-shortest refinement
  (`refine_andor`) consumes the remaining ~191 s without
  finishing. What is proven is an upper bound of 53 plies;
  the strict distance itself is undetermined (the nominal
  43 is unproven as a bound in both directions by this
  data: neither a ≤43 mate nor a ≥44 lower bound was
  established).
- The root proof DAG alone (2,445 nodes / 121 KB) is about
  1/7.5 of the timings aggregate (18,370 / 631 KB) that the
  first version of this record quoted as "the DAG". Any
  memory accounting for Phase S must use the root figure
  for the retained proof and the aggregate only for peak
  working state.
- visits/nodes (75,682 / 50,527) match Codex's earlier
  z206-clock run at SHA 4b6367b exactly, so the search
  itself is unchanged; the wall-clock difference
  (48 s there vs 109 s here) is machine difference, which
  is why this record keeps both.
- The independent AND/OR solver is not a viable strict
  oracle at the 43-ply scale under correct strict
  conditions either (both bounds time out at 300 s). The
  Phase S shorter-length disproof for z206 remains open;
  candidates are a df-pn-based bounded disproof or the
  ProofDag with depth-keyed reuse (agy's lane) — not
  attempted here to avoid lane overlap.
- Sakui derivation: not measured (see P3 above).

## Reproduce

```sh
export RT_STAGE_SFEN='l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1'
export RT_STAGE_DEADLINE_MS=300000
for s in discover dag full; do RT_STAGE=$s timeout 330 ./target/release/examples/z206_stages; done
export RT_STAGE_SOLVER_TIMEOUT_MS=300000
for s in disproof41 strict43; do RT_STAGE=$s ./target/release/examples/z206_stages; done
```
