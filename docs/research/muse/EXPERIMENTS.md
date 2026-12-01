# Experiments Log (Muse workstream)

One entry per experiment: date, commit SHA, hypothesis,
method, corpus, result, reproduction command. Raw numbers
also land in METRICS.csv.

## E0 — PR #8 baseline (2026-12-01, branch head f6edce3)

- Layer B: reference solver vs `oracle::solve_graph`, 600
  random graphs (4 configs): full agreement; all certificates
  pass local checks.
- Layer A hunt: 5 generator configs × 3 model configs ×
  1,000 seeds = 15,000 comparisons, 0 mismatches. Verdict
  distribution per 5,000 graphs: truth Mate 1,477 / NoMate
  3,523; stopgap+share 1,476 / 1,129 / 2,395 Unknown;
  stopgap+tree 1,477 / 1,105 / 2,418; unsafe+share 1,476 /
  3,514 / 10.
- Hand-built GHI counterexample (14 nodes, true mate in 7):
  unsafe model FalseNoMate; stopgap model correct Mate.
- Layer C: H4/H5/H6 + cancellation invariants hold on the
  shogi corpus with unmodified production solvers.
- Review (external) found 2 verifier bugs (Or-min check,
  mate-leaf in NoMate region); fixed in f6edce3 with
  negative tests. Full suite: 129 passed / 0 failed /
  1 ignored.
- Reproduce: `cargo test --release`,
  `cargo run --release --example hunt_soundness -- --seeds 1000 --nodes 9`

## E1 — Cycle 1: certificate enumeration + mutation (2026-12-01)

- Exhaustive assignments (values None ∪ 0..=2n):
  - cargo test corpus: handcrafted 6 graphs + generated
    n=4 × 12 seeds + n=5 × 4 seeds — accepted set is exactly
    {truth} in every case (C1-H1).
  - Scale run (`examples/cert_hunt.rs`): n=5 × 30 seeds ×
    248,832 assignments = 7.46M assignments, 0 unexpected
    acceptances.
- Single-node mutations of true certificates: n=8 × 100
  seeds in tests (5,000+ mutations, all rejected); scale
  run n=9 × 500 seeds = 85,500 mutations, 0 accepted by
  check_distances, 0 region acceptances over mate roots.
- Finding F5: C1-H2 as originally stated was refuted by the
  enumeration itself (region checker is region-local, not
  global). Hypothesis refined; contract documented and
  pinned by tests. Not a soundness bug.
- Reproduce: `cargo test --release --test soundness_tests`,
  `cargo run --release --example cert_hunt`.

## E1b — Cycle 1 adversarial review + fixes (2026-12-01)

- Independent subagent attacked both checkers without
  access to the author's conclusions: exhaustive n<=3 graph
  space (33,032 graphs incl. duplicate edges, self-loops,
  mate_leaf with children), generated n=4..6 enumeration,
  96,900 structured mutations, 1.2M random assignments,
  9.6M region calls, u32::MAX distance claims. **Neither
  claim was broken.**
- Two secondary findings, both fixed with regression tests:
  F6 (greedy region choice -> GFP existence semantics) and
  F7 (missing input guards -> panics on malformed input).
- After fixes: 17/17 soundness tests, exhaustive and
  mutation scale runs unchanged (0 unexpected acceptances).
- Before/after: checker acceptance on truth corpora is
  identical; acceptance on arbitrary assignments grew
  exactly by the previously-missed valid regions (F6 case),
  rejection of malformed input changed from panic to false.

## E2 — Cycle 2: structural GHI generation (2026-12-01)

- Mutation profile of the known counterexample (unsafe
  model): add-edge 181 mutations -> 158 still mate, 102
  still FalseNoMate (robust); del-edge 15 -> 8 still mate,
  2 still FalseNoMate (fragile to deletion). Stopgap model:
  0 FalseNoMate on all mutation corpora.
- Duplication: node 3 (repetition target) duplicated ->
  FalseNoMate gone. Node 5 (polluted node) duplicated ->
  FalseNoMate REMAINS: pollution relocates to the still
  shared node 9. The polluted set is a cone, not a node.
- Biased generator: v1 (F8) and v2 (F9) produced nothing
  (wrong anatomy; v2 was genuinely NoMate). v3 mirrors the
  original anatomy: 800 graphs, all mate, exactly 400
  FalseNoMate = precisely the terminal-decoy half, for all
  pads 0..=3. When the decoy cycles back to A, the polluter
  branch is genuinely mate and the phenomenon vanishes.
- Classification (C2-H1, refined): FalseNoMate requires
  (i) a shared node whose subtree contains the repetition
  target, (ii) an And node on the mate path requiring it,
  (iii) all other root branches truly non-mate.
- Reproduce: `cargo run --release --example ghi_struct_hunt`,
  tests `biased_ghi_generator_reproduces_pollution_by_construction`,
  `ghi_counterexample_robustness_profile`.

## E3 — Cycle 3: disproof-recovery comparison (2026-12-01)

Strategies (all `GraphDfpn::with_mode`, budget 50,000,
shared arena): Stopgap (production), Unsafe (naive sharing),
Pessimistic (repetition leaf priced Unknown), SccConditioned
(cache key = node + path∩SCC(node)). Reproduce:
`cargo run --release --example recovery_compare`.

- Random sweep (5 configs x 300 seeds, 1,500 graphs;
  441 mate / 1,059 nomate):
  Stopgap nomate 337/1059 (31.8%), false 0, visits 7,935.
  Unsafe nomate 1058/1059 (99.9%), false 0 *on this corpus*,
  visits 6,732.
  Pessimistic mate 438/441, nomate 384/1059 (36.3%),
  false 0, visits 7,469.
  SccConditioned mate 441/441, nomate 1059/1059 (100%),
  false 0, unknown 0, visits 10,493.
- Biased GHI family (800 graphs, all mate):
  Unsafe produces 400 FalseNoMate. SccConditioned decides
  800/800 correctly. Pessimistic decides 0/800 (Unknown):
  these mate proofs must pass through a cycle, and pricing
  the repeated edge as Unknown blocks the one-ply unrolling
  descent entirely.
- Mutations of the counterexample (196 graphs):
  Stopgap nomate 2/30 (6.7%). Unsafe 104 FalseNoMate.
  SccConditioned exact on all 196.
- `scc_exact_solve` (Tarjan + per-SCC attractor iteration)
  agrees with `reference_solve` on 2,000 random graphs plus
  the GHI family (test gate). It is the exact ceiling; the
  search-level result above is the contribution.
- Target check: >=90% NoMate confirmation with zero false
  verdicts — met by SccConditioned on all corpora tried.
  Adversarial review is running before this is called
  established (larger graphs, interleaved SCCs, budget
  variation, Tarjan cross-check).

## E2 addendum — adversarial review of Cycle 2 (2026-12-01)

- Claims 2 and 3 survive extended attacks: biased family
  pads 0..=24 both parities with zero deviations; stopgap
  FalseNoMate = 0 across 17,445 graphs (mutation corpora
  incl. kind flips, mate-flag toggles, double mutations,
  plus 12,000 random); duplication profile confirmed on
  the counterexample and the biased family.
- Claim 1 partially broken (F10): 70/720 FalseNoMate
  instances in the mutation corpora have two truly-mate
  root children. Three minimal instances reproduced
  locally and pinned as regression tests. Root-cause-node
  form of the pattern held in all 724 instances.
- Random hunting (30,000 graphs, 10 configs, incl.
  And-root graphs the generator cannot produce) found no
  FalseNoMate outside the structured topology; the 4 found
  in And-root graphs all conform to the corrected pattern.
- Budget robustness: the counterexample and biased pad 0
  give identical verdicts at budgets 1k/5k/50k/500k.

## E3 addendum — adversarial review of Cycle 3 (2026-12-01)

- Soundness of SccConditioned: zero false verdicts across
  ~72,300 graphs / ~1.08M runs, including a 15-point budget
  ladder (0..50,000), shuffled children (exploration-order
  attack), dense tiny graphs (edge rates up to 950 permille),
  a layered-SCC generator, and 4,198 mutations/walks around
  the GHI counterexample. The suspected signature-drift hole
  (key fixed at materialization, node later entered under a
  different live path) was specifically targeted and did
  not break.
- Completeness is scoped (F11): exact on alternating
  (shogi-like) configs through n=30; dense non-alternating
  duplicate-edge configs degrade to Unknown on true-NoMate
  roots from ~n=20 at budget 50k (most resolve at 200k).
  One hard ceiling at the model's step cap is pinned.
- Machinery: tarjan_scc vs naive SCC 2,400 graphs, 0
  mismatches; scc_exact_solve vs reference at n up to 40,
  0 disagreements.

## E5 — Cycle 5: stale-flag stopgap (2026-12-01)

Reproduce: `cargo run --release --example stale_hunt`
(budget 50,000, corpora as in E3).

- Random sweep (1,500): Stopgap false 0, decided 778,
  unknown 722. StaleStopgap false 0 *on this corpus*,
  decided 1,499, unknown 1 — the unsafe profile.
- GHI family (800): Stopgap false 0. StaleStopgap
  FalseNoMate 400 — identical to Unsafe.
- Mutations (196): Stopgap false 0. StaleStopgap
  FalseNoMate 104 — identical to Unsafe.
- Reading: the aggregation-time re-propagation of the
  history_dependence flag is the stopgap's entire
  protection in this model. Any production consumption
  path that reads a node's values from before its flag
  update (the GHI.md section 3 residual window) inherits
  the full unsafe failure profile, not a diluted one.
  This is a model result about a documented production
  risk window; whether the production solver has a live
  instance of the window is a separate question for the
  shogi layer (not tested here).

## E5 addendum — adversarial review of Cycle 5 (2026-12-01)

The collapse claim survives instance-level comparison and
is strengthened: StaleStopgap is verdict-for-verdict
IDENTICAL to Unsafe on all 39,744 graphs compared at
budget 50,000 (random sweep, GHI family, counterexample
mutations, 20,960 biased-family mutations, 8,924 mutation
walks, 5,253 children-order permutations, extra random
regimes to n=30) — identical FalseNoMate sets, identical
Unknown sets, zero divergences in either direction.
Budget ladders (500..1M, plus micro-budgets 1..233) show
no budget or step-cap dependence: both modes switch on
the false profile between budgets 8 and 13 alike.
Targeted probes against the two residual mechanisms
StaleStopgap retains over Unsafe (root distrust on direct
flags, unsharing of directly flagged nodes) could not make
them fire: in these dynamics the root's dn reaches 0 via
aggregation before its revisit branch can be selected,
and the one directly flagged node in the counterexample
(node 9) has no later-expanding parent. Stopgap itself:
zero false verdicts in >100,000 runs.

## E6 — Cycle 6: incremental SCC conditioning (2026-12-02)

Reproduce: `cargo run --release --example incremental_hunt`
(budget 50,000, corpora as in E3/E5).

- Random sweep (1,500): SccIncremental false 0, unknown 0.
- Biased GHI family (800): FalseNoMate 400 — the full
  unsafe count. Full-graph SccConditioned: 0.
- Mutations (196): FalseNoMate 100 (unsafe: 104 — near-
  total collapse, not instance-identical to unsafe).
- Mechanism: empty-signature collision across an SCC
  merge (see HYPOTHESES Cycle 6). The complete-graph
  soundness of Cycle 3 does NOT transfer to partially
  expanded graphs under the naive policy; invalidation
  design is Cycle 7's subject.

### E6 addendum — adversarial review (2026-12-02)

All C6 counts independently reproduced and extended:
biased-family mutations (20,880 graphs) FN 5,580;
larger/denser random corpora (2,100, n up to 30, back
edges to 800 permille) FN 0; children-order permutations
of structured bases FN 41/83. FN counts are budget-
invariant (1k-200k). Event-level instrumentation confirms
insert-empty -> merge -> hit-empty on 104/104 FN graphs.
The 4 incremental escapes (mutation idx 36/61/140/142)
are explained: the added edge pulls an ancestor common
to every disjoint approach into the merged SCC, making
the second path's signature non-empty.

## E7 — Cycle 7: invalidation strategy comparison (2026-12-02)

Reproduce: `cargo run --release --example recovery_incr`
(budget 50,000; FN/FM/unknown, total visits, total arena).

Random sweep (1,500):
- full-history: FN 0, unk 0, visits 12,029, arena 28,280
- drop-all: FN 0, unk 0, visits 24,222, arena 49,193
- generation: FN 0, unk 1,398, visits 13,577, arena 31,756
- certified: FN 0, unk 8, visits 11,409, arena 23,976
- full-graph SCC (oracle): FN 0, unk 0, visits 10,493, arena 24,830
- naive incremental: FN 0, unk 0 (random graphs are kind)

Biased GHI family (800):
- full-history: FN 0, unk 0, visits 12,800, arena 16,800
- drop-all: FN 0, unk 0, visits 33,200, arena 35,200
- generation: FN 0, unk 800, visits 19,600, arena 26,000
- certified: FN 0, unk 0, visits 10,000, arena 12,800
- full-graph SCC: FN 0, unk 0, visits 10,000, arena 12,800
- naive incremental: FN 400

Mutations (196):
- full-history: FN 0, unk 0, visits 3,128, arena 4,282
- drop-all: FN 0, unk 0, visits 9,630, arena 10,854
- generation: FN 0, unk 196
- certified: FN 0, unk 0, visits 2,688, arena 3,531
- full-graph SCC: FN 0, unk 0, visits 2,672, arena 3,558
- naive incremental: FN 100

Development path (each step measured): certified v1
(subtree closure) random unk 437 / mutations FN 0 unk
188; v2 (+ final validation) similar; v3 (derivation
closure) mutations FN 1 — the key-faithfulness hole;
v4 (+ signature check on repetition leaves, +
re-certification) FN 0 everywhere but GHI family unk
400 from the frozen-link problem; v5 (+ masked reads as
(1,1), + re-materialization at materialize/recursion,
after fixing a silently unapplied patch — see
FAILURES.md F13) reaches the table above.

## E7 addendum — adversarial review of Cycle 7 (2026-12-02)

Independent review in a copy; the E7 baseline reproduced
digit-for-digit (all corpora x modes, visits and arena)
before any attack. ~40,000 additional graphs: children-
order permutations (5,025), biased-family mutations at
80x scale (15,760), large/dense random in five configs
(1,500) plus n=30 dense (30), budget ladder 1k-200k.

SOUNDNESS: no false verdict for SccIncrCertified (or
DropAll, Generation, FullHistory) anywhere. The naive
anchor produced FN 273-4,020 on the same corpora, so the
corpora were live.

CORRECTION 1 (cost): visits/arena parity with the oracle
does NOT extend to wall-clock at scale. n=30 dense:
identical visits, Certified 82.5s vs oracle 8.9s (~9.3x)
for 30 graphs. The overhead is certification-specific
(per-merge scc_exact_solve + derivation walks over
~230k-entry arenas), not the incremental machinery.
This is the primary Cycle 8 target.

CORRECTION 2 (completeness at scale): on larger/denser
random corpora Certified leaves 27/1,500 Unknown vs the
oracle's 2/1,500 (worst cfg0: 16 vs 0). Zero gap on all
structured corpora and at every budget on the original
corpora.

MECHANISM REFINEMENT (ablations): of the three "necessary"
mechanisms, only KEY FAITHFULNESS guards soundness —
removing it gives 80 FalseNoMate on biased mutations
(witness: O>1,2;A>3,4;A>5,10;O>6,8;O>12;O>7;A>5;A>3,10;
A>9;A!;O>11;A!;A). The (1,1) masked read and re-
materialization guard COMPLETENESS only: disabling them
keeps FN=0 but Unknown goes 0 -> 280 / 0 -> 520 on the
mutation corpus.

ANGLE (b) CLOSED: disabling the search() repetition
direct-write for Certified changes nothing (bit-identical
visits/arena/verdicts on 21k+ graphs); certification
re-derives every decided value through eff(), so a
direct-written value survives only with an independent
certificate. Angle (e) (resurrection via re-certification
on an incomplete graph): no instance anywhere.

DROPALL NOTE: the review proved the reset trigger
complete — refresh_scc's member-set comparison is
over-inclusive (spurious merge events) but can never
miss a genuine merge.

## E8 (partial) — Cycle 8: signatures (2026-12-02)

Signature sizes on giant-SCC corpora (complete-graph
SccConditioned, budget 200k): n=30 (mean max-SCC 28.2):
sig_max 16, sig_mean 2.57, but arena explodes to 36.4M
entries over 200 graphs — the number of DISTINCT
signatures is combinatorial even when each is short.
n=60 (mean max-SCC 56.9): sig_max 31, sig_mean 2.07,
arena 9.7M over 100 graphs. Full-history keys fragment
just as much (47.5M / 9.7M). C8-H3 confirmed: key
fragmentation, not signature length, is the memory cost.

Bounded signatures (C8-H2): bounds 2/4/8 all collapse to
full-history behavior on n=30 (identical visits/arena) —
the fallback triggers on the searches that matter, and
completeness drops (unknown 27 vs 11 unbounded). Sound
but not useful at these bounds on these corpora.

C8-H1 CONFIRMED — entry-point signatures are UNSOUND.
On random corpora and the GHI family they matched the
unbounded scheme exactly (identical visits/arena), but
the adversarial hunt found 7 FalseNoMate, all mutations
of the GHI counterexample that add an edge back to the
root (e.g. node 3 gains child 0; node 13 gains child 0).
Mechanism: once the root lies on a cycle, the entry
point is the root for every node in the merged SCC, so
the signature degenerates to a constant — conditioning
vanishes exactly where pollution lives. REJECTED as a
standalone key. (In real position graphs the initial
position can recur, so this case is not exotic.)
