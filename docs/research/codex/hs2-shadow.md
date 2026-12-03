# H-S2 write-only shadow experiment

Baseline main: `5cbfac51d981eebd0de2c9a8d7110a2d0ae63fcd`.

## Hypothesis and boundary

Board-level aggregation of unresolved estimates may reduce pressure from distinct hands sharing a board. This first instrumented prototype does not test that hypothesis: it retains the existing TT and only records a sample of unresolved stores in a separate 4096-slot direct-mapped cache. Default feature operation never reads the cache during search. When `RT_HS2_RANK=1` is also set, the cache is consulted solely to break ties between unresolved children with identical df-pn selection keys; only children with hints are compared. The cache compares all board squares, turn, fixed attacker, role and remaining ply, and rejects zero/infinite values. Exact hand signatures are intentionally omitted. It records only the `search_node` threshold-exit store site, not every TT store. Cache counters therefore do not estimate total churn or distinct signatures. It is experimental, isolated behind `research-hs2-shadow`, with writes enabled by `RT_HS2_SHADOW` and aggregate counters printed on drop when `RT_HS2_SHADOW_STATS` is set. The extra allocation is not charged against the existing TT capacity. Equal total memory comparisons are outstanding.

## Smoke measurements

Release, one run per condition, same compiled binary and environment, 32768 TT clusters, guidance disabled, target 19 plies and 100000 visits, z144 SFEN loaded locally from `bench/corpus/corpus.csv`. Record off/on: each stopped on node budget at 100001 visits, pn=1 and dn=1. On: writes 99391, same-key updates 49870, replacements 45705, capacity 4096. These are raw incomplete search numbers, not independently verified results or a solved position. They establish neither speedup nor correctness of H-S2.

For z076, `bench_one` Full, KH minimization, one run each, shadow off/on produced mate, strict upper bound 9, `pv_minimal=1`, minimization visits 1149 and proof visits 2688 in both. On: 788 writes, 407 updates, 34 replacements. Wall time 78/104 ms, too few runs to infer overhead. `nominal_certified=uncertified`.

Release `shortest_tests` passed 15/15 with feature off and on. Shadow-cache unit tests passed 2/2. Clippy library with feature enabled passed `-D warnings`. Full `cargo fmt --check` is not clean on baseline unrelated examples and tests; the new module passes `rustfmt --check`.

## Reproduction

Build `cargo test --release --features research-hs2-shadow --lib hs2_shadow_bounded_probe --no-run`. Set `RT_HS2_SFEN` from a local licensed corpus and run the ignored `shortest::shortest_tt::tests::hs2_shadow_bounded_probe` test with `--ignored --exact --nocapture`. Repeat with `RT_HS2_SHADOW=1 RT_HS2_SHADOW_STATS=1`. Do not publish the SFEN or answer line. The probe runs a raw internal bounded search, so its intermediate pn/dn must never be called a proof or disproof.

## Next steps and open questions

Review the complete store/merge pathways before counting all eligible unresolved entries. Review and adversarially test the experimental exact-board hint lookup and same-key tie-break, with OFF/write-only/rank ablation, and confirm hints never enter pn/dn, bounds, proof extraction, or certificate validation. Compare visits, CPU and peak RSS under equal aggregate memory, fixed visits and fixed time, against the baseline and an unresolved-entry-separated cache. Check exact oracles, GHI, proof and disproof certificates, cancellation, collisions and held-out positions. The present feature uses extra memory and offers no confirmed TT replacement reduction. Do not adopt without independent adversarial review and new-solve or predeclared performance criteria.

## Preliminary rank experiment

With the same z144 19-ply 100000-visit probe, all three modes stopped Unknown at 100001 visits. Write-only recorded 99391 writes, 49870 updates, 45705 replacements. Rank recorded 99359 writes, 48788 updates, 46772 replacements and 8197 tie-break updates. Single-run elapsed times were 0.431 / 0.422 / 0.475 seconds for off / write / rank; these are not statistically meaningful. The rank condition uses the separate hints only when the baseline best child and another equal-key candidate both have hints. It neither changes pn/dn nor the candidate set. The cache continues to occupy additional memory and does not reduce original TT occupancy. This is preliminary research code, not a production verdict boundary or an independent soundness proof. `shortest_tests` passed 15/15 with rank enabled; these finite tests cannot prove soundness.

## Follow-up on z144

The follow-up tests whether tie-break changes produce observable progress
on the root's 19-ply disproof and how often rank accesses an estimate
from another hand signature. The search probe reports the latest root
aggregation before stopping. This avoids interpreting the `(1,1)` returned
on abort as a progress measurement. The `refuted` field counts root
children whose current state has `dn == 0`, an available bound and no
history-dependence flag. These internal counters do not certify a result.

The cache records the source hands for measurement. `RT_HS2_SAME_HAND=1`
with shadow and rank enabled rejects hints from differing hands at lookup
while retaining the same board-level insertion and eviction policy.
`hint_hits` counts exact board-and-context matches before the hand filter,
including repeated reads. `cross_hand_hits` is the subset from different hands.
`rank_changes` counts improvements to the provisional tie-break candidate,
including multiple improvements during a single scan.

The ignored probe accepts `RT_HS2_VISITS`, `RT_HS2_TARGET`,
`RT_HS2_CLUSTERS` and `RT_HS2_DEADLINE_MS`. The runs use release builds
on x86-64, 32,768 TT clusters, 4,096 shadow slots, the 19-ply target and
the local z144 corpus entry. Dominance is enabled, and proof-DAG guidance
is disabled. Each row is one run. The timing control is a deadline of
four seconds with a 100-million visit ceiling. Construction of the table
is included in the deadline. Runtime and throughput can vary between runs.

| Budget | Mode | Visits | Root pn/dn | Refuted/checks | Tie-break updates | Cross-hand hits / hits |
|---|---|---:|---|---|---:|---|
| 1M visits | Off | 1,000,001 | 57 / 101,670 | 0 / 17 | | |
| 1M visits | Write | 1,000,001 | 57 / 101,670 | 0 / 17 | 0 | |
| 1M visits | Rank | 1,000,001 | 58 / 110,156 | 0 / 17 | 95,873 | 667,037 / 1,063,570 |
| 1M visits | Same-hand rank | 1,000,001 | 57 / 101,670 | 0 / 17 | 0 | 345,709 / 733,756 |
| 3M visits | Off | 3,000,001 | 65 / 127,486 | 0 / 17 | | |
| 3M visits | Rank | 3,000,001 | 66 / 128,374 | 0 / 17 | 379,947 | 2,427,328 / 3,707,333 |
| 4 s | Off | 974,592 | 57 / 101,388 | 0 / 17 | | |
| 4 s | Write | 1,033,216 | 57 / 101,670 | 0 / 17 | 0 | |
| 4 s | Rank | 957,952 | 58 / 108,442 | 0 / 17 | 90,248 | 631,610 / 1,012,068 |
| 4 s | Same-hand rank | 993,024 | 57 / 101,388 | 0 / 17 | 0 | 343,531 / 729,323 |

Every row stopped at its resource limit. At one million visits, 62.7%
of rank's matching lookups came from another hand signature. Filtering
those out eliminated tie-break updates in the matched ablation. At three
million visits, unrestricted rank made 379,947 provisional updates and
showed the same number of internally refuted root children as the
baseline. The pn/dn estimates reflect a different exploration trajectory
and cannot be converted into certified progress or compared as an exact
remaining cost.

**Decision.** Defer adoption of the rank heuristic on this evidence.
The experiment establishes that cross-hand data can affect ordering,
with no observed disproof gain at these budgets. The underlying retention
hypothesis remains open because all modes retain the ordinary TT policy.
A separate retention experiment should measure exact-signature misses
and revisits with the same total memory.
