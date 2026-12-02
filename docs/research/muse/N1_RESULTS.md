# N1 results — Certified DisproofDag, minimal configuration

Date: 2026-12-02. Branch: research/n1-disproof-dag.
Design: N1_DESIGN.md (criteria S1-S3 fixed in advance, section 6b
amendment recorded before the second measurement).

## Hypothesis verdicts

- **H-N1-a (soundness): a single-Req certified disproof, admitted
  only through the independent walk checker and reused only under
  T1 inclusion (req subset of current path gids, rem <= horizon),
  introduces no false verdicts.**
  Verdict: **SUPPORTED** (experimental support only, not a proof).
  8,995 ladder queries across GHI family, edge mutations, random
  shogi-like, dense graphs and a never-developed hold-out band:
  FalseNoMate = 0, FalseMate = 0 in both configurations of the
  mechanism; verdict sets identical to baseline except one dense
  hold-out query moving Unknown -> decided (correctly).
- **H-N1-b (utility, cross-solve persistence only): storing certs
  at end of solve and reusing them at node creation cuts detaches
  or visits by >= 10% (S2) at acceptable memory (S3).**
  Verdict: **REJECTED**. Cert hits = 9 in 8,995 queries; repairs
  unchanged (1,503,738 both modes); visits -0.0%; cert store
  3.52M words. The bounds intervals already absorb the cross-solve
  value on these workloads; detach events happen inside a solve,
  where this configuration never looks.
- **H-N1-c (utility, detach-point conversion, amendment 6b): the
  same acceptance condition applied at the detach point converts
  detaches into verified reuse and meets S2/S3 on the ladder
  total.**
  Verdict: **REJECTED on the full workload; SUPPORTED on the
  sparse/random sub-workloads.** Conversions engage (30,239 total;
  558,806 cert hits after conversion populates the store), and on
  random corpora repairs fall 17-27% and visits 2.4-9.0%. On
  dense graphs the search shape changes, total detach events
  rise, conversion attempts saturate the per-solve cap, and time
  and memory regress (dense dev 9.5s -> 13.6s, dense hold-out
  7.4s -> 12.8s; cert store 3.06M / 3.56M words). Ladder totals:
  repairs +36.8%, visits -0.4%, cert words 6.64M. S2 FAIL, S3 FAIL.
- **Production connection (z206 41-ply disproof etc.):** NOT
  ATTEMPTED. The pre-registered gate (proceed only if S1-S3 all
  hold) was not satisfied. Per the owner's instruction this is
  recorded as a gated non-execution, not as a negative result
  about the production solver.

## Raw data (examples/n1_eval.rs, budget 50,000 per query,
ladder depths {55,34,21,13,8,5,3} capped at 2n+2, shared bounds)

Configuration 1 (cross-solve persistence only):
```
ghi800        base visits=19100  repairs=0       | n1 hits=0 stored=800    words=6400    visits=19100
mutations196  base visits=3742   repairs=3       | n1 hits=5 stored=248    words=2454    visits=3737
random14-dev  base visits=2710   repairs=258     | n1 hits=3 stored=800    words=15140   visits=2708
dense30-dev   base visits=744747 repairs=749194  | n1 hits=0 stored=44560  words=3108981 visits=744747
random14-HO   base visits=1567   repairs=190     | n1 hits=1 stored=572    words=13222   visits=1566
random20-HO   base visits=1371   repairs=510     | n1 hits=0 stored=663    words=22542   visits=1371
dense30-HO    base visits=753573 repairs=753583  | n1 hits=0 stored=3517   words=351205  visits=753573
TOTAL FN=0 FM=0 both modes; unk=29 both; repairs change +0.0%; visits -0.0%
```

Configuration 2 (detach-point conversion, demand-driven admission):
```
ghi800        base repairs=0       unk=0  | n1 repairs=0       hits=0      conv=0     stored=0     words=0       visits 19100->19100   ms 197->218
mutations196  base repairs=3       unk=0  | n1 repairs=3       hits=0      conv=0     stored=3     words=40      visits 3742->3742     ms 75->23
random14-dev  base repairs=258     unk=0  | n1 repairs=213     hits=8      conv=29    stored=351   words=6462    visits 2710->2644     ms 104->102
dense30-dev   base repairs=749194  unk=14 | n1 repairs=1060134 hits=312893 conv=15435 stored=42081 words=3056129 visits 744747->742267 ms 9499->13606
random14-HO   base repairs=190     unk=0  | n1 repairs=140     hits=7      conv=27    stored=260   words=5688    visits 1567->1506     ms 81->115
random20-HO   base repairs=510     unk=0  | n1 repairs=370     hits=33     conv=77    stored=434   words=13522   visits 1371->1247     ms 37->94
dense30-HO    base repairs=753583  unk=15 | n1 repairs=996457  hits=245865 conv=14671 stored=50046 words=3561202 visits 753573->750192 ms 7361->12821
TOTAL FN=0 FM=0 both modes; unk 29 -> 28; repairs +36.8%; visits -0.4%; cert words 6,643,043
```

Memory / throughput note (long-search resource policy): the
dense workloads are the long searches here (~750k visits,
~750k-1.06M detach events per corpus). Effective throughput
fell under certs (dense dev 78.4k -> 54.6k visits/s; dense
hold-out 102.4k -> 58.5k visits/s) because conversion walks,
harvest walks and a multi-million-word cert store cost more
than the re-search they avoid. Cert store words are the
memory proxy fixed in the design (no RSS instrumentation in
the harness).

## Reproduction

```
cargo build --release
cargo test --release --test n1_tests        # 5 tests incl. positive controls
cargo test --release --test shortest_tests  # pre-existing suite, must stay green
cargo run --release --example n1_eval       # the tables above
```

Counterexamples: none found against the mechanism (no false
verdict in 8,995 queries x 2 configurations, hold-out included).
The positive controls in tests/n1_tests.rs (shrunken Req,
wrong Req member, incomplete Or coverage) confirm the checker
rejects the forgeries it is required to reject.

## V2 measurement (criteria S4/S5, fixed in N1_DESIGN.md 6c
BEFORE this run; intra/inter split and cost counters were
unmeasured at fixation time)

Reuse split (hits on certs born in the same solve = intra;
born in earlier solves = inter; conversions are intra by
definition):
- Totals: intra hits 171,761; inter hits 387,045; conversions
  30,239. Inter-search reuse exists almost only on dense
  corpora (217,787 + 169,258); on all random corpora inter = 0
  and every hit is intra. The cross-solve value that
  configuration 1 failed to find appears only in the
  high-detach dense regime — the same regime where costs
  explode.
- Total certificate cost vs saved search cost (S5):
  extraction walks 4,969,584 nodes; checker walks 5,969,263
  nodes; find_cert lookups 2,083,270 calls scanning
  204,573,907 stored entries (linear scan over a store of up
  to 4,096 certs is the single dominant cost); retained store
  6,654,424 words. Search cost saved: 6,112 visits (-0.4%)
  and one additional decided query. Gross savings are two to
  four orders of magnitude smaller than the mechanism's own
  operating cost.
- S4 net (median-of-3 wall time, full workload): baseline
  24,819 ms -> certs 48,543 ms (+95.6%); visits -0.4%.
  **S4 FAIL.** Per corpus, certs are time-neutral on
  mutations (+/-1 ms), slightly positive on random14-dev
  (190 -> 183 ms), negative on random hold-outs (18 -> 71 ms,
  29 -> 79 ms; fixed overhead dominates small workloads) and
  heavily negative on dense (16,796 -> 27,676 ms;
  7,417 -> 20,214 ms).
- S1 re-confirmed in this run: FN = FM = 0, unk 29 -> 28.

Updated verdict for H-N1-c under the net criterion:
**REJECTED** (not merely "rejected on the total, supported
locally"): even where gross reuse is largest (dense, 558k
hits), the net balance is strongly negative, and the random
sub-workloads' gross gains do not survive their own overhead
except random14-dev time (-3.7%, within noise range of a
3-run median).

Consequence recorded for the Conditional Proof TT decision
(owner instruction 2026-12-02): N1's minimal configuration
shows NO net performance benefit. The core hypothesis —
history-conditioned certified reuse pays for itself — is
therefore NOT supported at this configuration and scale, and
the entry conditions for Conditional Proof TT are not met
by this result.

## Adversarial review (fresh-context reviewer, 2026-12-02)

Reproduction artifact: examples/n1_adv_probe.rs (kept in tree).
Differential fuzz: 395,584 queries (GHI original + add/remove
mutations, gen_ghi_biased, shogi-like n=14/20, dense n=16/30
including the 700000+ hold-out band, cycle/duplicate-edge and
hand-built cyclic graphs; all roots x depths {1,2,3,5,8,13,21,
34,55,62}; shared bounds, ascending and descending ladders,
certs ON and engaged: 11,418 hits, 19,104 conversions, 81,034
stored). Result: **FalseNoMate = 0, FalseMate = 0**; post-hoc
revalidation of every stored cert against the final bounds:
0 failures; no stored cert ever vanished or was replaced by a
weaker one.

Attack verdicts:
1. History forgery via rep_deps under-reporting / cert_leaf
   aggregation: FAILS (first-occurrence dep rebuild is on the
   safe side of the parent filter; no in-place dep rewriting
   exists). 
2. Horizon off-by-one / MateLen encoding / Bound-leaf
   monotonicity: FAILS (exact-depth probes accepted/rejected
   at the correct horizon; clear() wipes entries and certs
   together).
3. CertRef circularity / staleness: FAILS (replacement is
   monotone in horizon and Req, so justification chains cannot
   be left dangling; no horizon amplification constructible).
4. UNBOUNDED promotion leak: FAILS (leaf-purity gate covers
   all variants; promotion exists only in harvest).
5. admit_cert weakening replacement: FAILS (replacement only
   by horizon >= and Req subset; verified over all snapshots).

One real defect found, in the checker ALONE: the Rep leaf
(and by delegation Bound/CertRef) did not check
`!mate_leaf`, so a hand-forged tree (reviewer Part A:
"O>1;A!", Rep(1) with req=[1], and Or[Rep(1), Empty]) was
accepted by check_cert_tree in isolation. The reviewer proved
it unreachable through the current pipeline (mate gids never
enter path_nodes/rep_deps; harvest excludes terminals;
try_convert only touches registered arena nodes), so no false
verdict was constructible — but the design declares the
checker the standalone gate. HARDENED after review: Rep,
Bound and CertRef leaves and the checker entry now reject
mate_leaf outright; regression tests added
(checker_rejects_rep_leaf_on_mate_leaf). The post-hardening
eval run reproduces the v2 counters exactly (the hardened
branches reject only trees the pipeline never emits); its S4
median was +31.6% (vs +95.6% in the v2 run — wall-time noise
between runs, direction and verdict unchanged).

One item left UNDETERMINED by the reviewer (no counterexample
constructed, fuzz clean): try_convert transfers the source
node's disproven_len — possibly UNBOUNDED — onto the
materialized terminal, while the checker verified the tree
only at the finite horizon rem; and the And deciding child
chosen by extraction is not guaranteed to be the one the
solver's aggregation used for its dlen/rep_deps bookkeeping.
The transfer therefore rests on T1 plus solver-derivation
genuineness, not on the checker. Recorded as a proof-obligation
gap for any future production connection.

## What would have to change before retrying

1. The lookup itself: find_cert is a linear scan (204.6M
   entries scanned). An index by gid (and horizon bucketing)
   is a precondition for any retry; it removes the dominant
   cost but not the generation/verification walks (10.9M
   nodes), which alone already exceed the visits saved.
2. Dense-graph detach storms: conversion must be attempted
   selectively (e.g. only when the detached subtree is large)
   and the attempt budget must be spent on those, not on the
   first 4,096 small detaches.
3. The cert store needs an eviction/size policy tied to reuse
   (admit-on-second-detach, or LRU by words); demand-driven
   admission does not restrict dense graphs, where nearly
   every gid detaches.
4. Antichain extension is NOT recommended on this evidence:
   the bottleneck is not Req-set expressiveness (single sets
   already convert where inclusion holds) but conversion cost
   and store growth in high-detach regimes.
