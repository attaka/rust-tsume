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
