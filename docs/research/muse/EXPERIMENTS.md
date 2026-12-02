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

## E9 part 3 — DAG prototype three-way comparison (examples/dag_eval.rs)
Verdict equivalence is EXACT on all corpora (GHI 800, mutations 196, random 500, dense 30): walk vs DAG disagree=0, FN/FM=0/0 both, Unknown counts identical (1/9/3). No completeness regression.
Dense n=30: p95 walk 12.97s -> DAG 6.28s (2.1x), max 37.4s -> 13.9s. DAG certifies 153,392 of 153,548 checks (99.9%); max antichain 12, overflows 0. Oracle p95 is 1.57s, so DAG is still ~4x the oracle there.
Small corpora: DAG is slightly SLOWER at the median (GHI 205 vs 173us) — per-round fixpoint setup dominates tiny cones, and one mutation graph paid DAG+walk double cost (max 9.6ms vs 0.69ms). This is the owner's "cost shifted to construction" trap in miniature. Mitigation: adaptive threshold (DAG only for large validation rounds), then a worklist fixpoint.

## E9 part 4 — worklist fixpoint, dag-best, final accounting (2026-12-02)
- Worklist fixpoint (change propagation to cone parents only; genuineness invariant documented in code: every Req set at every moment corresponds to a real finite derivation, so even a capped state is a sound under-approximation): dense dag_ms 29.8s -> 12.3s total; dense p95 DAG 6.49s vs walk 23.7s (3.7x), max 7.3s vs 31.0s. Equivalence still exact on all corpora.
- dag-best (DAG + no_exact + hd_gate): dense p95 7.28s — no further gain (noise band). The remaining dense gap is the per-round DAG rebuild from scratch plus incremental-search overhead, NOT the exact solve or hd entries.
- Adaptive threshold (>=64 decided entries) removes the small-corpus regression entirely: GHI/mutations run walk-only and match walk timings; random partially engages and improves slightly.
- FINAL ACCOUNTING vs owner success criteria: false verdicts ZERO everywhere (three-way, all corpora); all known counterexamples pass (tests: 157, incl. cycle9_dag_regression with cyclic traps, history-condition encodings, transitive mutation agreement); completeness NO regression (Unknown counts identical to the walk verifier on every corpus); total time within 2x of the oracle: NOT met on dense (p95 ratio ~2.2-2.5x) and not on structured medians (~4.5x, where the DAG is off and the gap is the Cycle 8 incremental machinery itself). The oracle is a complete-graph idealization; the honest statement is that DAG certification removed the walk as the dominant cost (88% -> minor share) and improved dense totals 3.7x over the walk verifier, without reaching the 2x idealization bound. Next identified step: persistent Req across validation rounds, seeded by the dirty set (sound under the genuineness invariant if every eff/structure change re-seeds its cone) — a design-level change for a later cycle, with its own adversarial review.
- Hash-collision posture (owner item 5): the DAG path contains no probabilistic identity — compact indices are exact integers, Req sets are compared as exact Vec<u32>, cache keys remain (gid, Vec<usize>) exact. SCC split case: impossible in this model (Cycle 8 review, monotonicity of `discovered`); the production Cycle 10 study must re-examine it under TT eviction.
- Soundness theorem statement (Lean-formalizable form) is in the dag_certify doc comment: certification equivalence is claimed as "DAG accepts only if a finite faithful derivation exists", with invariants (I1) base cases genuine, (I2) combination preserves genuineness, (I3) minimization only drops sets, (I4) discharge at j removes only gid(j), justified because j is an ancestor of every node in its derivation subtree.

## E9 part 5 — Cycle 9 adversarial review (independent agent, 2026-12-02)
ALL 7 CLAIMS SURVIVE. ~690 fuzz graphs, ~4,800 solver runs over 7 flag combinations, ~1.7M DAG certifications on engaged corpora (tiled counterexamples, tiled/permuted GHI, second-order mutations, threshold-straddling chains, cycle traps with dense filler, dense, non-alternating): false verdicts 0, walk/DAG disagreements 0. Scope limits honestly recorded: duplicate-edge and dense n=45 families never engaged the DAG (only cross-combination verdict equality is evidenced there); CAP/CROSS_CAP/pop-cap branches never fired in natural corpora (F2, now covered by override tests); small hand-built cycle gadgets cannot engage alone (F1 fallout, now covered by tiled traps).
CORRECTION to E9 part 3/4 wording: "all known counterexamples pass" was, at the time written, supported for the DAG path only by dag_eval's dense corpora — the regression suite was vacuous for the DAG (F17). The claim is NOW supported by the reviewer's engaged corpora and the rewritten engagement-asserting suite (160 tests).
The reviewer explicitly notes: this is experimental evidence, not a mathematical soundness proof.

## E10 — production-layer audit (examples/prod_audit.rs, 2026-12-02)
Corpus: ~1,920 generated single-slider positions (4 families x 6 king squares x all slider squares). The exact position oracle (200k budget) could decide only 179; 1,741 were oracle-Unknown — the decided subset is necessarily the shallow end.
On the 179 decided positions: production solver with the stopgap ON (production default) — 179 decided, FALSE verdicts 0. Stopgap OFF (unsafe sharing) — 179 decided, FALSE verdicts 0, of which FalseNoMate 0. Stopgap cost on this corpus: 0 Unknowns.
Reading, kept deliberately narrow: (1) no production soundness break observed; (2) the unsafe mode's GHI failure did NOT reproduce at the shogi layer in this corpus — consistent with the graph-model failure needing a specific history-dependent repetition structure that single-slider positions rarely create; (3) this is NOT evidence about hard positions, where the oracle itself cannot decide. A corpus whose positions are oracle-decidable AND history-dependent remains an open construction problem (Cycle 10 Stage 1 includes building one via the graph-to-position direction: encode a known GHI graph gadget as a position family).

## E11 — performance cliff attribution (fwd900/back900, 2026-12-02)
Line B left the fwd=900/back=900 n=26 cliff as "mode unidentified". Reproduced and attributed (examples/cliff_scan.rs, per-process timeouts, budget ladder):
- Seed dependence is extreme: of 24 seeds at n=26/900/900, 22 decide at visits=1; seeds 17 and 23 exceed 120s at budget 50k. Generation and the exact oracle are instant in all cases (gen_ms=0, oracle_ms<=1); max_scc=26 (single SCC), edges ~620.
- Seed 17 budget ladder (walk mode): visits 1k/2k/5k/10k/20k -> arena 22k/44k/108k/212k/416k (~21 new entries per visit: signature fragmentation inside one giant SCC), cert_rec calls 90k/526k/10.4M/90M/601M, wall 0.04s/0.06s/1.0s/8.5s/57.8s. Only 26 validations occur; each re-walks derivation cones that grow with the arena, so walk certification grows superlinearly (~arena^1.6-2). Extrapolation to 50k visits: minutes to hours. THE WALK CERTIFIER IS ONE CLIFF.
- DAG mode (same seed/budget 50k): finishes in 5.2s (arena 1,012,355, validations 27, cert_rec 2,551, dag_certified 87,992). The DAG certifier does NOT cliff here.
- Oracle mode (SccConditioned): fast through 20k visits (0.37s) but exceeds 60s at 50k — a SEPARATE cliff with a threshold between 20k and 50k visits, attribution in progress (not the walk certifier; cert_rec=0 in this mode).
- Preliminary mechanism for the arena growth itself: with one SCC spanning all 26 gids, the SCC-conditioned signature (path ∩ SCC) is nearly path-unique, so the shared cache barely shares: ~21 entries/visit. This is the C8-H3 fragmentation effect at its extreme, and it is also the Cycle 11 motivation: validations are rare (26) but each is global.

## E11 correction (same day) — the "oracle cliff" was a harness artifact
The cliff_scan "oracle" mode ran the walk and DAG solvers in the same process BEFORE the SccConditioned run; the >90s timeouts at budget >=28k were the WALK solver stuck in validate_decided (cert_rec does not advance the step counter — a heartbeat probe showed steps frozen while visits grew). With an oracle-only mode: SccConditioned at budget 50k finishes in 1.14s (arena 1,013,621, steps 100,006 = 2.0/visit, max parents 12). FINAL ATTRIBUTION: exactly one cliff — the walk certifier. cert_rec growth vs visits (1k/2k/5k/10k/20k): 90k/526k/10.4M/90M/601M, i.e. roughly arena^1.7 (polynomial in arena over the measured range, not exponential in n); the arena itself grows ~21 entries/visit because, inside a single 26-node SCC, SCC-conditioned signatures are nearly path-unique (fragmentation; the worst case for distinct signatures is exponential in SCC size, unmeasured beyond n=26). The DAG certifier (5.2s at 50k, cert_rec 2,551) and the oracle mode (1.14s at 50k, but ~1M arena entries of memory) both avoid the time cliff. Minimal reproduction: gen_graph(seed=17, GenConfig{nodes 26, alternating, fwd 900, back 900, mate_leaf 150, no dup}) at budget >= ~28k, walk certification. Seed 23 behaves the same; 22 of 24 seeds decide at visits=1.

## E12 — causal table: the DAG gain is recompute elimination, NOT arena reduction (2026-12-02, user-accepted)
Per-mode single-process measurements (examples/mode_table.rs; seed 17, n=26, fwd900/back900, mate_leaf 150; wall times under background contention, counts and VmHWM are contention-free):
- budget 5000: walk arena=108090 keys=62738 sig_calls=75747 validations=26 recompute(cert_rec)=10,381,853 wall 1534ms VmHWM 36MB | dag arena=108090 keys=62738 recompute(pops)=7,685 wall 435ms VmHWM 68MB | oracle arena=109078 keys=63615 validations=0 recompute=0 wall 193ms VmHWM 33MB
- budget 10000: walk arena=212355 keys=125902 recompute=90,158,539 wall 14284ms VmHWM 70MB | dag arena=212355 keys=125902 pops=15,176 wall 960ms VmHWM 130MB | oracle arena=212810 wall 309ms VmHWM 61MB
- budget 20000: walk arena=415889 keys=251752 recompute=601,133,988 wall 92899ms VmHWM 133MB | dag arena=415889 keys=251752 pops=30,516 wall 2104ms VmHWM 252MB | oracle arena=416687 wall 807ms VmHWM 117MB
- budget 50000: dag arena=1012355 keys=632358 pops=136,096 wall 7107ms VmHWM 606MB | oracle arena=1013621 keys=633621 wall 2715ms VmHWM 267MB (walk not run: extrapolated hours-scale from the 20k point)
CONCLUSIONS: (1) Arena size and unique-key count are IDENTICAL between walk and dag at every budget, and the oracle's are slightly LARGER — the DAG certifier does not reduce the arena at all; 100% of its gain is eliminating duplicate recomputation (cert_rec grows ~x6-9 per budget doubling; dag pops grow ~x2). (2) Steps are identical across modes (~2.0/visit) and verdicts agree (all Unknown/ok on seed 17; seed 7: walk/dag NoMate at 3235 visits, oracle NoMate at 3217; seed 0 control: all Mate at visits=1) — budget, termination, scope and soundness are equivalent; only certification differs. (3) The DAG certifier PAYS ~2x peak memory for its Req antichains (606MB vs 267MB at 50k) — the C12 target. (4) Seed 7 vs 17 commonality so far: max_scc = n (18/18, 26/26), undecided-or-late root, keys/arena ~0.6; control seed 0 has max_scc 25/26 but decides at visits=1, so a giant SCC alone is not sufficient — the cliff needs the undecided search to keep wandering.

## E13 — prod_audit2 COMPLETE (2026-12-02)
The resumable production audit finished all 1,920 generated single-slider positions (results: ~/workspace/shogi/audit-results/prod_audit_results.jsonl, restart-safe format validated by two service restarts during the run). Outcome: 179 oracle-decidable positions (176 mate, 3 nomate), 1,741 oracle-unknown. ZERO false verdicts in either mode — no false_safe and no false_unsafe rows: on the decidable subset the production solver with the Phase 0-B stopgap AND with it disabled both agree with the exact oracle everywhere. Same scope limit as E10: the decidable subset is shallow; this is experimental evidence (about 179 positions), not a soundness proof, and the unsafe mode's GHI failure still does not reproduce at the shogi layer in this corpus. VmHWM was not populated by this harness (recorded 0); memory evidence for production comes from the real-shogi probe instead.

## E14 — real-shogi probe (2026-12-02, examples/real_shogi_probe.rs, budget 3M nodes)
Production DfpnSolver, stopgap ON vs unsafe OFF:
- z206: safe Mate 462s, visits 75682, nodes 50527, hd_unshared=849, VmHWM 169MB | unsafe Mate 561s, visits 73643, nodes 49919, hd=0, VmHWM 192MB. Verdicts agree. History-dependence pressure is REAL on real problems (849 suppressed disproof sharings), and on z206 the stopgap was FASTER than unsafe — its cost is not a simple tax; it changes guidance.
- embedded B (hard): safe Mate 431s, visits 10091, nodes 42297, hd_unshared=1270.
- embedded A (easy): Mate in 1.2s, hd_unshared=0.
- embedded B unsafe, C, D: not reached before the 1500s probe timeout (recorded as not-run, not as failures).
Reading: the production analogue of the graph model's history-dependence concentrates in hard problems (0 in the easy one, ~1k in the hard ones). The mechanism differs (production keys are exact board keys; there are no signatures), so the transfer claim is qualitative: certification/sharing of history-dependent disproofs is a real cost-and-soundness axis in production search, which is what CYCLE10_DESIGN addresses. Quantitative transfer of the graph-model DAG gains to production is NOT established by this probe.

## E15 — C10 growth-rate analysis (2026-12-02)
Training band budgets 1k-20k (seed 17), hold-out extrapolation at 35k (never used in fitting), cross-seed check on seed 23, ablations at budget 20k. All counts from examples/mode_table.rs.
- arena vs visits: LINEAR. slope 20.70 entries/visit, R2=0.99988; extrapolation to 35k within 2% (727,743 predicted vs 712,995 measured). Unique keys likewise linear (~12.4 keys/visit, keys/arena ~0.60).
- walk cert_rec vs visits: power fit exponent 3.00, R2=0.9986 on the training band — BUT the 35k extrapolation overestimates 1.90x (3.43B vs 1.80B measured), and the local exponent decays (5k->20k: 2.93; 20k->35k: 1.96). A pure quadratic underestimates (0.41x at 35k). Exponential in visits: R2=0.85, extrapolation 9.9e11 — REJECTED. Conclusion, stated with the required discipline: over the measured range the walk recompute grows polynomially with an effective exponent around 3 in the 1k-20k band decaying toward 2 by 35k; this is a finite-range description of two seeds in one graph family, NOT an asymptotic claim.
- Cross-seed: seed 23 local exponent 5k->20k = 2.99 (seed 17: 2.93) — same shape.
- dag pops vs visits: exponent 0.93 (linear), R2=0.9982, extrapolation within 11% (48,977 vs 54,222). VmHWM: dag ~2.3x oracle at every budget, both linear in arena.
- Ablation at budget 20k, seed 17 (walk cert_rec): (900,900) 601M, arena 415,889, edges 620, children/node 23.8 | (900,250) 8.1M, arena 245,665, edges 381, 14.7/node | (250,900) 8.0M, arena 279,203, edges 408, 15.7/node | (500,500) 4.9M, arena 239,390, edges 344, 13.2/node. max_scc=26 in ALL four — the giant SCC survives every density ablation at n=26, arena drops only ~40%, but cert_rec drops 74-123x. Factor separation: (i) giant SCC = necessary backdrop, present throughout; (ii) undecided root = present throughout (all Unknown), drives the linear arena growth; (iii) the cert_rec MULTIPLIER is branching/cone size (edges per node), not arena size alone — cone walks multiply along children. Fragmentation ratio (keys/arena) stays ~0.6-0.67 in all conditions.

## E16 — C11 signature-inclusion reuse (2026-12-02, examples/incl_eval.rs)
Variants on SccIncrCertified+dag, budget 50k, verdicts vs the independent reference everywhere:
- incl (subset reuse of ANY entry): GHI arena 12400->11600; mutations 3730->4331 (worse); random n=14 arena 11689->58253 and Unknown 9->60 (much worse); dense n=30 arena 773116->15413, wall 17.5s->0.74s; seed17 arena 1012355->11975, wall ~36s->0.66s. Corpus-dependent: spectacular where fragmentation dominates, harmful where contexts differ semantically.
- incl_dec (subset reuse of DECIDED entries only — reuse certificates, not search nodes; C11_THEORY T4): NEVER worse than base on any measured corpus. GHI 11600 (hits 400); mutations 3452 (base 3730), Unknown 1=base; random 8389 (base 11689), Unknown 9=base (incl's damage fully repaired); dense 35437 (base 773116), Unknown 0 (base 1), wall 329ms fastest; seed17 arena 48175 (base 1012355) and the search DECIDES the root within budget (base: Unknown), verdict oracle-correct. FN=FM=0 on every corpus and variant.
- Cost: inclusion scans. incl_dec on seed17: 5,804,115 subset checks, 483ms of its 725ms wall — the decided-only filter scans past undecided candidates repeatedly. Needs a decided-certificate index (C12). Unrestricted incl checks are cheap (38,871 on seed17) because it returns the first candidate.
- rev (UNSOUND reverse direction, positive control): FN=FM=0 everywhere — it produced NO false verdicts, only completeness damage (mutations Unknown 1->11, random 9->76, GHI hits=0 — the direction never even engaged there). See F18 for what this establishes.
Hypotheses: C11-H1 (inclusion reuse suppresses fragmentation) CONFIRMED for incl_dec on fragmented corpora, REFUTED as a general rule for unrestricted incl (random/mutations regressions). C11-H4 (decided-only restriction) born from the random-corpus failure and CONFIRMED on all five corpora. C11-H2 (no verdict changes) holds so far for incl_dec; adversarial review + hold-out still owed. RSS note: incl_eval runs variants in one process, so VmHWM is cumulative there — per-process RSS for incl_dec is a C12 measurement, not reported here.

## E17 — C11 trust-mode adversarial test (2026-12-02, examples/trust_eval.rs, blind_eval.rs)
Walk certification; trust = reused entries certified without re-walking.
- always_trust_naive (gid-sharing formation + trust): GHI FN=400/800 (matches Unsafe exactly), mutations FN=78/196, random FN=0. Counterexample: NoMate in 11 visits, trust fires=2 — FALSE.
- always_trust_epoch: counterexample still FALSE (fires=2). Epochs do not guard formation.
- always_notrust (same sharing, honest certification): FN=0 on all corpora; random Unknown 42 (base 9) — sound but completeness-expensive.
- Transfer-only arms (subset/reverse/blind over decided entries, exact-key formation), naive and epoch: FN=FM=0 everywhere, trust fires in the thousands. Subset arm = T1 prediction. Reverse arm exercised weakly (hits 0 on GHI; 17 mutations; ~500-700 random) — recorded as unrefuted-but-weakly-exercised, NOT as safe; T2 plus the blind_always channel say the direction is non-transferable.
- Conclusion: positive control established — the reference-comparison hunt detects false verdicts at scale when they occur, so the zero-FN results for the subset direction are evidence, not blindness. Certification is the soundness gate (constructive confirmation of F18); sharing discipline decides what can form; T2 decides what may transfer.

## E19 — Independent adversarial review of incl_dec (Cycle 11, reviewer harness rev11_hunt.rs)

Corpora per sweep (3,496 graphs): GHI variants 0/1 (800 each), 196 edge mutations of the counterexample, random n=14 (500 dev + 500 fresh seeds 5000+), dense n=30 (30), cliff n=26 (24, incl. seeds 17/23), dense n=20 (100), tiled constructions (46). >70,000 solver runs across modes. Zero false verdicts in ANY configuration, including the baseline.

- Claim 1 (incl_dec soundness): SURVIVED. FN=FM=0 everywhere at budget 50k, feature heavily engaged (incl_hits: GHI 400, mutations 147, random14 1,043, dense30 71,415, cliff26 177,529). Also clean: walk-only variant, backstop-removed variant (set_cert_no_exact — the exact-solve backstop is NOT load-bearing; certification alone caught everything), budgets 300/2,000/8,000. Positive evidence: seed17 decided NoMate in 6,758 visits (arena 48,175) vs baseline Unknown at 50k (arena 1,012,355); seed23 in 4,075 visits.
- Claim 2 (incl_dec completeness, "no verdict changes vs exact-match"): REFUTED. Three shrunk reproducers (13/10/8 nodes, encodings in tests/cycle11_review_regression.rs) where baseline decides NoMate and incl_dec returns Unknown. Mechanism: a decided entry linked under a superset path injects a subtree whose repetition leaves are faithful to the entry's signature but not to the certifying ancestor's signature ∪ walk; the ancestor fails certification and is masked. Reproduces under walk-only, no_exact, hd_gate+diff, sig_bound=2, local_scc — the loss is in the reuse linking itself. Net effect small and two-sided (incl_dec also decides baseline-Unknown graphs: dense30 UNK 1→0, cliff26 2→0; random-corpus damage ~0.2–0.4%). incl WITHOUT decided_only is far worse (random14 Unknown 9→60, 53 violations/500): decided_only is load-bearing.
- Claim 3 (F18 architecture claim): SURVIVED with two qualifications. (a) The trust arm is outside F18's premise and its empirical soundness is unexplained: it decides seed17 in 40 visits / 468 trust fires (vs 6,758 honest visits) — correct everywhere across ~25,000 solves but NOT certificate-backed; the epoch discipline does not cover descendant re-aggregation or expansions. (b) The designed positive controls cannot fire on the GHI family (rev incl_hits=0 on both GHI variants and tiled graphs), independently confirming F18's conclusion that hunt sensitivity there rests on the completeness signal and the unsafe modes of Cycles 3/6.
- Declared gaps: walk certifier hung >6 min on a cliff26 cell at high budget (known E11 pathology) — walk cells above budget 300 incomplete; some seed17/23 mutation tiers lost to a slow outlier plus a runtime restart. Verdict equivalence walk≡dag held on every corpus where both completed.

Disposition: C11-H2 is corrected to "verdicts can change in the Unknown direction only, in both directions of benefit and loss; false verdicts never observed". incl_dec carries a permanent completeness caveat with the three reproducers as regression tests. The trust arms stay fenced as adversarial experiments (now behind the research-unsound feature, P3); if ever promoted, they need their own soundness argument — T1/F18 do not cover them.
