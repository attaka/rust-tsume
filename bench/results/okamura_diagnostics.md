# okamura-2004 diagnostics (2026-12-03)

Purpose: separate the **stopping cause** (which budget ran out) from the
**root cause** (why the search does not converge). All numbers are measurements
on Apple M2, release `bench_one`, single cold runs. The 30 s diagnostics ran
while the autoloop was also active, so absolute rates are lower bounds; the
16/64/256 MB comparison is sequential on the same machine.

## Instrumentation added

`TtSolver` now reports TT hits/misses/stores/replacements, a depth-visit
histogram, estimation call count and time (total and per depth), and a root
pn/dn trace sampled every 1M visits. `bench_one` prints them as
`tt_hits`, `tt_misses`, `tt_stores`, `tt_replacements`, `tt_est_ms`,
`t_depth_visits`, `t_est_calls_by_depth`, `t_est_us_by_depth`, `t_pn_trace`.

## TT capacity ablation (30 s, ProofDagOnly, dominance on)

| TT | hit rate | replacements/stores | visits | root pn | root dn | est time |
| --- | --- | --- | --- | --- | --- | --- |
| 16 MB | 19.6% | 75.8% | ~11.0M | 166 → 262 | 111k → 279k | 4.04 s |
| 64 MB | 24.2% | 64.1% | ~10.5M | 180 → 302 | 127k → 317k | 3.62 s |
| 256 MB | 29.8% | 50.5% | ~10.9M | 178 → 332 | 126k → 377k | 3.35 s |

Capacity clearly improves reuse (hit +10.2 pt, replacements −25.3 pt), but the
root pn/dn still grows monotonically and visits are similar. The 300 s
256 MB run was also Unknown.

## Dominance control (30 s, 256 MB)

| dominance | hit rate | replacements/stores | root pn | root dn | est time |
| --- | --- | --- | --- | --- | --- |
| on | 29.8% | 50.5% | 178 → 332 | 126k → 377k | 3.35 s |
| off | 26.3% | 46.3% | 192 → 352 | 88k → 238k | 3.38 s |

Disabling dominance lowers dn but pn still rises; neither setting converges.

## Depth profile (256 MB, 30 s)

| depth | visits | est calls | est time |
| --- | --- | --- | --- |
| 8 | 1,079,521 | 2,202,688 | 187 ms |
| 10 | 2,425,136 | 8,134,454 | 677 ms |
| 11 | 1,347,068 | 11,861,935 | 285 ms |
| 12 | 2,046,253 | 11,955,586 | 969 ms |
| 13 | 898,023 | 11,562,192 | 275 ms |
| 14 | 604,050 | 7,059,375 | 556 ms |

Visits concentrate at depths 8–13; the reported max depth is 59 but deep
nodes are rare. Estimation averages ~50 ns/call and is ~11% of wall time on
the TT path (legacy: `est_nodes = 336,838,069`, a different engine).

## Hypotheses

- **H1 (TT thrashing is primary).** Support: hit/replacement improve with
  capacity. Falsification: convergence should improve at 256 MB. Result:
  **partially supported as a secondary factor, rejected as primary** — the
  pn/dn trajectory and Unknown verdict are unchanged.
- **H2 (estimation cost is primary on the TT path).** Falsification: est time
  should dominate. Result: **rejected** (~3.3 s / 30 s, ~11%). It remains the
  dominant cost in the legacy lazy run (est_nodes 336M, arena cap 3M).
- **H3 (search-space stagnation).** Support: root pn rises monotonically
  (178→332 in 30 s), dn remains 10^5–10^6, visits concentrate shallow, and no
  proof/disproof appears. Falsification: pn should fall toward 0 or dn toward
  0 within the run. Result: **supported**.
- **H4 (dominance pruning is the lever).** Result: disabling dominance does
  not restore convergence; **not the lever** at this scale.

## Stopping cause vs root cause

| run | stopping cause |
| --- | --- |
| Full TT64 300 s | 100M visit budget (263 s) |
| ProofDagOnly TT64 300 s | 100M visit budget (270 s) |
| legacy lazy+delayed | 3M arena cap at 187 s (est_nodes 336M) |
| TT256 500M 300 s | 300 s deadline (109M visits) |

Root cause: on this 59-move problem the proof search does not reduce the root
bound at the current scale; TT thrashing and estimation are secondary on the
TT path. **No run has been solved by increasing a budget.** If a future run
solves after only a budget increase, it must be labelled “solved by budget”;
an algorithm change (ordering, defence reduction, proof-number restart, etc.)
must be labelled separately.

## Blocked items (need external input)

- **Difficulty curve over the composed line**: the okamura-2004 sakui is not
  collected (`corpus_full_local.csv`: 未収録). A composer line or a permitted
  external line is required to build intermediate positions.
- **KHO / shtsume head-to-head**: their binaries are not on this machine. Prior
  docs report KHO solving okamura in ~240 s; that is external evidence, not
  reproduced here.

## Next experiments

1. Obtain the composed line, then measure pn/dn/visits on its prefixes.
2. Algorithmic: proof-number restart / better defence reduction / move
   ordering; measure whether pn falls, not just visits.
3. TT replacement policy (secondary; capacity alone is insufficient).
4. Do not run another TT-size-only sweep.
