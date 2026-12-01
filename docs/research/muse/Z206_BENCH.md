# z206 Stage-Separated Benchmark (Cycle 4, Muse workstream)

Baseline for Issue #7 milestone 1: z206 (nominal 43) split
into stages, measured at **main `85bed7c`** with the harness
`examples/z206_stages.rs` on this branch. One process per
stage (cold start). Production code is unmodified.

## Conditions

- SFEN: `l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1` (from `bench/problems_core.tsv`, stated 43)
- Machine: Muse VM, AMD EPYC 9D25, 1.5 shared vCPU /
  6 GiB allocation (nproc 4, host RAM visible 8 GiB).
  Wall-clock times are therefore *not* comparable to runs
  on the user's hardware; visits/nodes are.
- df-pn stages: internal deadline 300 s, visit budget
  100,000,000, default estimation (depth 3, budget 1200),
  dominance on, keep-proofs on.
- Independent-solver stages: external `timeout 300` (the
  AND/OR `Solver` has no internal cancellation); a kill is
  recorded as timeout, never as a verdict.
- Raw output: `z206-stage-results.tsv` in this directory's
  repo root of the worktree (kept with the harness commit).

## Results (2026-12-01, cold)

| Stage | Mode | Verdict | Time | Key numbers |
|---|---|---|---|---|
| (a) Mate discovery | ProofOnly | **mate** | proof 109,010 ms / total 109,015 ms | PV 53 plies, proven_bound 53, visits 75,682, nodes 50,527, est_nodes 6,229,990, max_depth 57, RSS 20 MB |
| (b) Verified ProofDag | ProofDagOnly | **mate** | total 162,891 ms | DAG 18,370 nodes / 631,188 bytes, harvest verify 107 ms, root verify 130 ms, RSS 23 MB |
| (c) Strict shortest | Full | **unknown** (300 s deadline) | proof 108,946 ms, then refine_andor 190,859 ms unfinished | proven_bound stays 53, RSS 283 MB |
| (d1) Shorter-length disproof | Solver, bound 41 | **timeout** (external 300 s) | — | no verdict |
| (d2) Strict confirmation | Solver, bound 43 | **timeout** (external 300 s) | — | no verdict |

## Reading

- C4-H1 is supported on this data: mate *discovery* succeeds
  (stages a/b), and the failure is concentrated in stage
  (c) — the strict-shortest refinement (`refine_andor`)
  consumes the remaining ~191 s without finishing. The
  proven upper bound after discovery is 53 against a
  nominal 43, so the strict distance is somewhere in
  43..=53 (nominal value itself comes from the composed
  work, not from this run).
- Stage (b) shows verified-DAG acquisition costs ~54 s
  beyond discovery here, of which the DAG verification
  itself is only ~0.24 s; the rest is search-side work in
  ProofDagOnly mode (it re-derives with DAG bookkeeping).
- visits/nodes (75,682 / 50,527) match Codex's earlier
  z206-clock run at SHA 4b6367b exactly, so the search
  itself is unchanged; the wall-clock difference
  (48 s there vs 109 s here) is machine difference, which
  is why this record keeps both.
- The independent AND/OR solver is not a viable strict
  oracle at 43 plies (both bounds time out at 300 s). The
  Phase S shorter-length disproof for z206 remains open;
  candidates are a df-pn-based bounded disproof or the
  ProofDag with depth-keyed reuse (agy's lane) — not
  attempted here to avoid lane overlap.

## Reproduce

```sh
export RT_STAGE_SFEN='l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1'
export RT_STAGE_DEADLINE_MS=300000
for s in discover dag full; do RT_STAGE=$s timeout 330 ./target/release/examples/z206_stages; done
for s in disproof41 strict43; do RT_STAGE=$s timeout 300 ./target/release/examples/z206_stages; done
```
