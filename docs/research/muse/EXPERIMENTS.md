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

## E8 (part 2) — certification cost variants (2026-12-02)

cert_cost harness: base Certified vs no-exact (C8-H4),
hd-gate (C8-H5), local-scc cycle gate (C8-H6), combined.
GHI family / cx mutations / dense n=30, budget 50k.

Structured corpora: no-exact changes NOTHING anywhere
(0 exact-solve effect on verdicts; C8-H4 survives these
corpora, adversarial hunt still owed). hd-gate cuts
entries checked by ~40% (32,800->19,200 GHI; 7,041->
4,246 mutations) with zero verdict change. local-scc
skips 89-91% of refreshes and cuts validations ~4x
(8,800->2,000 GHI; 2,165->532 mutations) BUT visits rise
~7-8% and mutations gain one Unknown (0->1): the base
mode's behavior partly depends on SPURIOUS merge events
from refresh_scc's ID-based partition diff (the Cycle 7
reviewer noted the diff is over-inclusive: Tarjan IDs
renumber between refreshes, so unchanged components
compare as changed). The cycle gate is precise, so it
also removes the spurious validations that were masking
entries and thereby helping completeness. Finding: the
partition diff must be made canonical (ID-independent)
and both modes re-baselined before local-scc is judged.

Dense n=30 (the wall-clock corpus): base 26.4s/30 graphs.
NO variant helps: no-exact 26.3s (only 197 validations —
exact solves are negligible here), hd-gate 27.6s (nearly
all decided entries are history-dependent on dense
graphs, checked 153,549->153,548), local-scc 27.0s
(cycles close on 162/167 refreshes — nothing to skip).
The 9.3x gap from the review came from a different
corpus shape; on this corpus the cost is NOT
certification — it is search-side (signature-keyed
hashing, node cloning in aggregate, arena scale).
CONSEQUENCE: the time gap must be re-measured
apples-to-apples (same corpus, same budget, per-graph
median/P95/P99/max) against the SccConditioned oracle
before any optimization target is meaningful, and the
owner's differential-validation / validation-reuse
approaches target the validation walk that dominates
only on merge-heavy corpora.

## E8 part 3 — profiling decomposition, optimization verdicts, re-baseline (2026-12-02, post-directive)

### Profiling decomposition (owner item 3; dense n=30 slow seeds, Certified base)
Measured with in-model timers (refresh_us, exact_us, validate_us, cert_rec_calls):
seed 13 total 8.42s = validation walks 7.38s (88%, 43.1M cert_rec calls for 51k certifications, ~850 calls each) + search ~1.0s (oracle total: 0.99s). SCC recompute: 753us TOTAL over 30 refreshes (0.009%). Exact solves: 346us over 30 calls. Signature cloning: 0 (two-phase). Cache hit rate on dense: 0.175.
CONCLUSION (measured, not inferred): on dense cyclic graphs the derivation WALK is the only material cost; SCC recompute and exact solves — the Cycle 7 review's suspects — are noise here. On small structured graphs the picture inverts: fixed per-validation overhead dominates (GHI median cert 192us vs oracle 23us).

### Optimization verdicts (owner item 4: independent evaluation; ineffective changes NOT adopted)
- Two-phase validate_decided (decisions against frozen mask state, applied together): ADOPTED. Removes all signature cloning (460k clones -> 0); soundness argument: masking influence propagates through parent links and dirties ancestors, and solve_root validates to a fixpoint before reading any verdict; a masked entry is only ever READ through eff() as (1,1), i.e. undecided — a one-round delay in masking can cost completeness, never soundness. Empirically: verdicts unchanged on all corpora.
- hd-gate (skip re-walk for history-independent entries): ADOPTED (default on in cert-best). Checked -40% on structured corpora, verdicts unchanged; no effect on dense (nearly all entries are history-dependent there).
- no-exact (drop the exact-solve agreement check): verdicts unchanged everywhere measured; time unchanged (exact solve is noise). Kept as a flag; its value is architectural (removes a global recomputation dependency), not speed. Adversarial hunt specifically for a case the exact check would catch: see Cycle 8 review (pending at time of writing).
- Cone-level differential validation (dirty + ancestor closure): NOT adopted as default. On dense graphs it skips 32-168 of ~51k checks (between validations the search dirties nearly every decided entry's cone); on structured corpora it is roughly neutral; it improves the mutations tail (p99 813us -> 281us, max 8.8ms -> 0.3ms). Kept behind the flag for the tail behavior; the ancestor-closure premise fails when change is everywhere.
- Memoized certification walks: REJECTED after measurement (F16). Walk calls fell 43M -> 30M but wall time ROSE (validate 8.1s -> 10.5s interned keys; 22s with Vec keys): most subtree results are walk-dependent (not reusable), and per-call key handling cost more than the saved walks. Reverted in full.
- DAG certification (required-ancestor sets, one bottom-up fixpoint over the arena instead of per-entry tree walks): DESIGNED, not yet implemented — see NEXT.md. This is the only identified route that changes the walk's asymptotics, and it is structurally the same object as Antigravity's ProofDag (certificates as shared DAG nodes with discharged-assumption sets), which answers the owner's Cycle 7 commonality question in the affirmative at the design level.

### Re-baseline (owner item 2; examples/rebaseline.rs; budget 50k; POST-F15 only)
GHI 800: unsafe FN=400; naive-incr FN=400 (Cycle 6 reproduced post-fix); all sound modes FN=0 FM=0 unk=0. Medians: oracle 23us, cert-base 192us, cert-best 243us (diff overhead exceeds savings on small graphs; cert-best p99 2.4ms vs base 0.47ms — but mutations tail reverses: best p99 281us vs base 813us).
Mutations 196: cert unk=1 (the F15 regression case, tracked in tests); generation unk=11; stopgap unk=28.
Random n=14 500: cert unk=9 vs oracle 0; stopgap unk=224; full-history unk=0 but slowest growth.
Dense n=30 30: ALL sound modes drown on budget-exhausting graphs (oracle p95 1.23s; cert p95 8.9s, ratio ~7.2x at p95; medians are all tens of us because most graphs solve instantly).
IMPORTANT CORRECTION to E7: generation mode on the GHI family now finishes (unk=0, visits 13,200) — its E7 result (unk 800/800) was substantially an F15 artifact: spurious renumbering merges triggered constant invalidation. E7's generation verdict must be re-read with that caveat. (Its random/dense completeness remains poor.)
2x TARGET: NOT met (owner criterion). Best ratios: GHI median ~8x, dense p95 ~7x. The remaining gap is the walk; see DAG design.

### Regression suite
tests/cycle8_regression.rs (6 tests): GHI counterexample under all adopted schemes; the 5 entry-point collision encodings (adopted schemes return Mate, entry-point returns the false NoMate); the Cycle 7 faithfulness witness; mutation-corpus stale-reuse probe under cert-best (196 graphs vs reference); mutated-certificate rejection (>100 mutations); the F15 regression case tracked explicitly (oracle NoMate, Certified Unknown, never Mate).

## E9 part 1-2 — ProofDag comparison and DAG pre-measurement (2026-12-02)
- Comparison written to docs/research/muse/PROOFDAG_COMPARISON.md. Core contrast: agy's checker memoizes (ProofId, ExactBoardKey)->bool soundly because the checked property is a pure function of the key (exact positions, no history claims in the certificate). The graph model's property is walk-dependent (repetition leaves), which is why Cycle 8 memoization failed (F16) and why the Req-set transformation (context pushed into the value) is the design target.
- Pre-measurement (examples/dag_precheck.rs, instrumented cert_rec):
  dense seed 13: 43,126,578 walk steps vs 172,357 distinct entries touched (30 rounds) -> share potential 99.6% (~250x fewer node evaluations for a bottom-up pass). Seeds 17/23: 99.6-99.7%.
  Leaf outcomes on dense: genuine terminals 0; repetition leaves: sig-faithful 18.9M, walk-faithful 6.7M, unfaithful 1,190. Certifications walk-independent at the top level: 38,577/51,183 (75%) — yet subtree-level dependence is what killed the memo.
  GHI x100: share potential 69%, walks trivial (6,050 steps) — DAG will not move structured-corpus numbers; its target is the dense tail.
- DECISION: proceed to prototype. Main risks: antichain growth (bounded by SCC size per node), fixpoint convergence, exact equivalence with the walk semantics (three-way comparison required).

## E8 adversarial review — verdicts (2026-12-02, independent reviewer)
ALL SIX CLAIMS SURVIVE. Method: full source read + complete arena write-site audit + new harness examples/rev8_hunt.rs. Ground truth cross-validated (reference vs scc_exact vs check_distances on 1,426 graphs). Empirical base: ~2,794 graphs, 27,120 Certified solves over all 8 flag combinations (diff x no_exact x hd_gate), budgets 2k/50k/200k; controls on the same corpora: Unsafe 996 FalseNoMate, naive-incr 932 — corpora alive. Striking: the 8 flag combinations were verdict-IDENTICAL on every corpus.
- C1 canonical diff: survives with a code-level argument (member-set equality is exact; discovered is write-once-true, so SCCs cannot split in this model; the diff would notice splits anyway).
- C2 two-phase: survives; the circular-support counterexample is structurally impossible (a masked entry reads (1,1) via eff and can never serve as a deciding value in another entry's walk).
- C3 dirty completeness: survives (write-site audit complete, incl. the rematerialization-children case via parents closure; orphans get sig=None, the strictest setting).
- C4 hd-gate: survives (hd is recomputed atomically with values in aggregate; final-round root walks re-derive through current values).
- C5 no-exact: survives, scoped — no counterexample in ~13,500 solves; NOT a proof of redundancy.
- C6 F15 graph: never Mate under any variant (budgets up to 1M, 100 permutations all Unknown; truth NoMate).
Residual gaps: dense n=30 swept only 6 seeds (wall clock); local_scc spot-checked only. All verdicts are experimental except C1's monotonicity argument.
=> Cycle 8 FORMAL COMPLETION CONDITION MET (owner: review completion + findings resolved; there were no refuting findings).

## E9 (autonomous) — Cycle 9: DAG certification three-way comparison (2026-12-02, branch research/autonomous-c9plus-20261202)
Harness: examples/dag_compare.rs (this branch). Modes: oracle
(SccConditioned), walk-base, walk-best (diff+no_exact+hd_gate),
dag-best (walk-best + cert_dag), dag-exact (dag + exact gate +
hd_gate). Budget 50k everywhere. Baseline at base commit
442c46e: full release test suite 154 passed / 0 failed.

Structured corpora (dev):
- GHI 800: all modes FN=0 FM=0 unk=0; verdict divergences
  walk-best vs dag-best = 0, vs dag-exact = 0. dag-best
  walk_calls 40,000 vs walk-best 43,200 (small corpus, walks
  trivial); dag_cert=800, dag_fb=8,000, overflows=0,
  max antichain=1.
- Mutations 196: all sound modes FN=0 FM=0 unk=1 (the known
  F15 case); divergences 0. dag_cert=441/2,377 checked.
- Random n=14 500: all sound modes FN=0 FM=0 unk=9 (= walk);
  divergences 0. dag-best walk_calls 14,727 vs walk-best
  59,168 (-75%); dag_cert=4,908 of 7,593 checked; overflows
  =0, max antichain=4. Wall time NOT improved on these small
  corpora (dag_us overhead dominates: dag-best wall_tot
  313.7ms vs walk-best 297.0ms) — consistent with E9
  pre-measurement: DAG's target is the dense tail only.
Dense + hold-out: see continuation below (recorded when the
run completes).

### E9 (autonomous) part 2 — dense n=30 DEV (30 graphs, budget 50k)
- oracle: wall_tot 7.95s, p95 2.57s, unk=3.
- walk-base: wall_tot 118.8s, walk_calls 151,256,103,
  validate_us 106.6s. walk-best: 83.8s, walk_calls
  151,255,223 (hd_gate/diff/no_exact barely help on dense,
  confirming E8), p95 20.8s = 8.1x oracle p95.
- dag-best: wall_tot 30.2s (2.8x faster than walk-best,
  3.9x vs walk-base), walk_calls 1,535 (-99.999%),
  dag_certified 153,051 / 153,205 checked (99.90%),
  fallback 154, OVERFLOWS 0, max antichain 12 (< CAP 16).
  p95 10.3s = 4.0x oracle p95. dag-exact essentially tied
  (30.8s): the exact-solve backstop costs nothing measurable
  even with DAG on.
- Verdicts: FN=0 FM=0 unk=3 in EVERY mode; walk-vs-DAG
  divergences 0 (both dag-best and dag-exact).
=> C9-H1 SUPPORTED on all corpora so far (equivalence +
  zero false verdicts, incl. no_exact+DAG).
=> C9-H3 SUPPORTED (Unknown never worsens: 3=3 dense,
  0=0 GHI, 1=1 mutations, 9=9 random14).
=> C9-H4 REFUTED: overflow never binds on dense (0 events,
  max antichain 12/16). The binding constraint is elsewhere:
  dag_us = 23.0s of dag-best's 23.9s validate_us — the DAG
  fixpoint itself, recomputed from scratch over the full
  cone at every validation round, is the new bottleneck.
=> C9-H2 NOT MET as stated: p95 ratio 4.0x (target <=2x),
  though walk_calls fell far beyond the 90% criterion
  (-99.999%). The 2x gap is now a fixpoint-recomputation
  problem, not a walk problem. This defines Cycle 10.

## E10 — Cycle 10: worklist fixpoint (2026-12-02, autonomous)
Implementation: cert_dag_worklist flag; the combine step was
factored out of dag_certify unchanged, sweeps replaced by
chaotic worklist iteration over cone-parent links (pop cap
= 128*cone + 1024, same failure posture as the sweep's pass
cap: not converged -> all targets walk-decided).
Identity (the claim that matters): dag_certified /
dag_fallback / walk_calls IDENTICAL to the sweep version on
every corpus measured — GHI 800 (800/8000), mutations 196
(441/1936), random14 500 (4908/2685), dense dev 30
(153051/154, walk_calls 1535). Verdicts identical, zero
divergences vs walk everywhere.
Cost (dense dev, same-run comparison; absolute times in
this run are contention-inflated by parallel background
jobs, dag_us is in-process): dag_us 25.28s -> 10.41s
(-59%), validate_us 26.25s -> 11.40s, wall_tot 33.0s ->
18.2s. Structured corpora: dag_us also fell (mutations
74.3ms -> 20.3ms aggregate; random14 328.7 -> 153.0ms).
=> C10-H1 SUPPORTED (identity exact; dag_us -59% >= the
  50% criterion). Clean uncontended re-measurement of the
  headline ratios is recorded separately below.

### E9 (autonomous) part 3 — dense n=30 HOLDOUT (seeds 100000..100030, fwd 250 / back 900 / leaf 150; validation-only band)
- oracle: wall_tot 8.87s, unk=4. walk-base: 191.8s,
  walk_calls 378.8M. walk-best: 278.5s (contention-
  inflated), walk_calls 378.2M, unk=4.
- dag-best: wall_tot 47.5s, walk_calls 1,579,
  dag_certified 215,219 / 215,426 (99.90%), fallback 207,
  overflows 0, max antichain 13. FN=0 FM=0, unk=4 identical
  to walk. Divergences 0.
=> C9-H1/H3 hold on the hold-out band: no tuning was done
  against it and the equivalence + completeness picture is
  the same as dev. (dag-exact/dag-wl holdout rows and the
  random20 holdout: see continuation.)

### E9 (autonomous) part 4 — hold-out completions (old 5-mode binary)
- Dense holdout dag-exact: FN=0 FM=0 unk=4, certified
  227,592/227,802, divergences 0, overflows 0.
- Random n=20 HOLDOUT (300 graphs, seeds 200000+,
  shogi_like(20)): oracle unk=0; ALL Certified modes
  (walk-base, walk-best, dag-best, dag-exact) unk=15 —
  the incremental setting's known completeness gap vs the
  complete-graph oracle, IDENTICAL under walk and DAG
  (DAG neither fixes nor worsens it). FN=0 FM=0 everywhere,
  divergences 0. dag_cert share lower here (8,924/12,051 =
  74%): the Theorem-A coverage gap (terminal entries with
  undiscovered gid) plus genuinely uncertifiable entries
  fall back to walks, which decide them the same way.

## E10 part 2 — C10-H3: terminal/discovered gap closure (flag cert_dag_term_open, mode dag-full = dag + worklist + term_open)
Dev corpora (divergences vs walk-best = 0 and FN=FM=0 in
every cell; Unknown unchanged):
- GHI 800: dag_cert 800 -> 3,600; walk_calls 40,000 ->
  19,200. (GHI derivations route heavily through mate
  leaves whose gids are never expanded, hence never
  discovered — the gap was the norm here, not an edge case.)
- Mutations 196: dag_cert 441 -> 1,049; walk_calls 9,504
  -> 4,926; unk stays 1.
- Random14 500: dag_cert 4,908 -> 5,112; walk_calls
  14,727 -> 13,510; unk stays 9.
=> C10-H3 SUPPORTED on dev; fresh-band validation
  (seeds 300000+/400000+, never used for tuning) recorded
  separately when the run completes.

### E10 part 3 — fresh-band validation of C10-H3 (seeds 300000+/400000+, never used for tuning)
- Dense FRESH (fwd 350 / back 700 / leaf 120): dag-full
  certified 102,187 vs dag-wl 102,150; fallback 135 -> 98;
  walk_calls 1,032 -> 629; overflows 0; max antichain 10.
- Random20 FRESH (shogi_like(20)): dag-full certified
  10,316 vs dag-wl 10,132; fallback 2,933 -> 2,749;
  walk_calls 22,398 -> 21,130; max antichain 7.
- Both bands: FN=0 FM=0, Unknown identical to walk
  (2 dense, 13 rand20), divergences 0 for every mode pair.
=> C10-H3 SUPPORTED on the fresh band as well. (Wall/dag_us
  comparisons in this run are contention-inflated by
  parallel jobs; counts and verdicts are the reliable part.)
Full release test suite with all Cycle 9/10 changes:
154 passed / 0 failed / 1 ignored (same as baseline).
Clippy: zero new warnings in changed code (one new warning
found and fixed during the cycle).

## E9/E10 adversarial review — verdicts (2026-12-02, independent reviewer, worktree rust-tsume-review-c9 @ 202c746, harness examples/adversarial_c9.rs + probe_c9.rs, reviewer commit e47d154)
ALL FOUR CLAIMS SURVIVE (not refuted):
1. DAG verdict equivalence + zero false verdicts: ~22,800
   runs total (standard corpora 11,136; adversarial 11,636
   incl. budget ladders 2k/200k/1M, non-alternating x
   duplicate-edges x high-density sweeps, self-loops on all
   nodes, 2nd-order mutations (588), GHI pads 0..8 +
   node splits (980)) — divergence 0, FN=FM=0.
2. Worklist identity: held PER-GRAPH (stronger than the
   claimed totals) on every corpus; pop cap never fired.
3. Overflow: reviewer could NOT construct an overflowing
   family (layered hand-made graphs stall at antichain 1
   because search prunes ANY branches; random adversarial
   generation caps at 12). CAP non-binding stands.
4. Unknown parity: exact on every corpus/config/budget.
Reviewer reproduced ALL coordinator measurements exactly
(dag_cert/fb, walk_calls, max antichain, Unknown counts on
GHI/mutations/random14/dense dev/holdout dense/holdout
rand20).
Findings:
(c1) Coverage gap CONFIRMED with minimal repro
  "O>0,1;A!" (self-loop + mate leaf): dag_cert=0/fb=1
  pre-fix. This is exactly Theorem A's gap. Coordinator
  follow-up (examples/term_open_probe.rs): with
  cert_dag_term_open ON, the same graph gives dag_cert=1,
  fb=0, walk_calls=0 — the C10-H3 fix closes the reviewer's
  minimal repro. (term_open itself was outside the
  reviewer's branch point and remains independently
  unreviewed; the fix's target case is now verified.)
  Also: dag_certify's doc comment claimed "iff" — FIXED
  in this branch to the one-directional claim + gap note.
(c2) Theorem B's "same failure posture" for capped
  sweep/worklist is unproven in principle (different cap
  budgets over a non-monotone operator) — THEOREMS.md
  downgraded to empirical-only for the capped case.
(c3) Step-4 target condition is redundancy-laden and
  precedence-sensitive (cosmetic fragility; behavior
  matches the walk today).
(c4) ANY-branch CROSS_CAP is checked pre-minimization:
  spurious overflows possible in principle (conservative
  direction only; none observed).
(c5) sig_of built by last-write over `shared` iteration:
  sound under the current materialize discipline, no
  assert guards it if that discipline changes.
UNVERIFIED CORNER (performance cliff, not a soundness
counterexample): fwd=900/back=900 n=26 config did not
finish within 1500s (and 7500s SIGTERM on a single run);
which mode is the bottleneck is unidentified. Claims 1-3
are UNCONFIRMED in that corner.
