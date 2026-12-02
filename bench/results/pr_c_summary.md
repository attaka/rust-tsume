# PR-C measurements — verified TT engine as the default

All runs: Apple M2, macOS 27.0.1, `target/release/examples/bench_one`, Full
mode (guided minimization), default estimation, one cold run per (id, config),
visit budget 100,000,000, `RT_TT_MB=64` unless stated.

- `legacy` = `RT_TT_ENGINE=0`
- `tt64` = `RT_TT_ENGINE=1 RT_TT_MB=64`

## Stage 2 (50 short/mid problems, Issue #25)

SFENs came from the local full ledger (`corpus_full_local.csv`, not
distributed). Limits: 短編 60 s, 中編 120 s.

| metric | legacy | tt64 |
| --- | --- | --- |
| solved (Mate) | 33 | **44** |
| Unknown | 17 | **6** |
| non-minimal Mate | 1 (z038) | 6 (z038, z041, z068, z144, z211, z221) |
| `pvlen == nominal` | 22 | 27 |
| median solved wall time | 10.92 s | **7.87 s** |
| max peak RSS | 518 MB | 648 MB |
| crashes / errors | 0 | 0 |

- Newly solved by tt64: `z041 z045 z063 z068 z087 z090 z093 z144 z147 z211 z221` (+11).
- Solve regressions (mate → not mate): **none**.
- All measurable `proven_bound` values are ≥ the published nominal (no shorter
  mate than the composition claims was found); 0 bound < nominal.
- `pvlen` is a witness line, not the longest defence. `proven_bound` is the
  strict forced-mate bound; `pv_minimal` refers to the minimizer's result, not
  `pv.len()`.

The 5 newly solved but non-minimal positions (z041, z068, z144, z211, z221)
return a verified mate with `pv_minimal = 0`; they are honest partial results,
not false shortest-mate claims. Speeding up that refinement is the goal of the
BoundedTtDfpn work (PR #50), which is separate from this unbounded-engine
switch.

## z206 (43 moves): TT size

3 runs per config, Full mode.

| config | median | visits | peak RSS | result |
| --- | --- | --- | --- | --- |
| legacy | 15.52 s | 68,518 | 133–145 MB | mate 43 / bound 49 / minimal |
| TT 16 MB | **12.49 s** | 528,600 | 140–148 MB | same |
| TT 64 MB | 12.76 s | 533,342 | 149–172 MB | same |
| TT 256 MB | 12.78 s | 532,208 | 232–276 MB | same |

16 and 64 MB are within noise; 256 MB adds ~100 MB with no gain. 64 MB is the
default (headroom for longer mates).

## Long representatives (120 s limit)

| problem | legacy | tt64 |
| --- | --- | --- |
| okamura-2004 (59) | Unknown @120 s (94 MB) | Unknown @120 s (43 MB) |
| muso_030_shinkyoku (29) | Mate 29 / minimal (5.8 s, 99 MB) | Mate 29 / minimal (5.7 s, 138 MB) |

## Residuals

- `okamura-2004` at a 300 s deadline produced no `BENCH1` line once (253 s
  wall). Needs a separate crash/OOM investigation; not a PR-C regression
  (legacy and TT both time out at 120 s here).
- 35 of the 50 Stage-2 SFENs are not distributable; the raw positions stay in
  the local ledger, only the metrics are committed.
- The nominal length modulo mudaai (longest defence, not witness) is not yet
  recorded by `bench_one`; the current comparison uses the witness PV length.
- These numbers are from one machine. Relative comparisons are valid; absolute
  times are not portable.
