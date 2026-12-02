# Failures and Rejected Approaches (Muse workstream)

Failures are assets: each entry states what was tried, the
measured outcome, the root cause when known, and what replaced
it. Nothing is deleted from this file; superseded entries are
marked as such.

## F1 — Verifier `any`-check accepted inflated distances (2026-12-01)
- What: first version of `check_distances` required only that
  *some* Or child matched d−1.
- Outcome: non-shortest distance certificates could pass.
- Found by: external review of PR #8 (not by own tests — the
  corpus only ever fed true certificates, so acceptance of
  false ones was never exercised).
- Fix: require min child distance = d−1; negative tests added.
- Lesson: a checker fed only true certificates proves nothing
  about its rejection behaviour. → Cycle 1 mutation testing.

## F2 — NoMate region check ignored mate terminals (2026-12-01)
- What: `check_nomate_region` never tested `mate_leaf`.
- Outcome: an all-None certificate over a mate-in-1 graph
  passed the region check.
- Found by: external review of PR #8.
- Fix: explicit mate-leaf rejection; negative test added.

## F3 — Model df-pn livelock on cyclic graphs (2026-12-01)
- What: first version of the graph df-pn model could loop
  forever re-selecting a child whose values never changed;
  the visit budget never fired because expansions were not
  the loop's currency.
- Outcome: first full hunt run hung > 2 min, killed.
- Fix: global step cap + no-progress break. Recorded as an
  open question whether production df-pn has an analogous
  stagnation mode (different guards exist there; unproven
  either way — see SOUNDNESS.md §7.5).

## F4 — Report transcription error (2026-12-01)
- What: verdict table in SOUNDNESS.md listed tree-search
  Unknown as 2,413 instead of 2,418 (rows summed to 4,995,
  not 5,000).
- Found by: external review. Fixed in f6edce3.
- Lesson: tables copied by hand from tool output drift;
  future tables are generated or sum-checked.

## F5 — C1-H2 overstated the region checker's contract (2026-12-01)
- What: my hypothesis claimed `check_nomate_region` accepts
  iff the *whole assignment* is the truth. Exhaustive
  enumeration (seed 0, graph `O>3;A;O;A`) produced an accepted
  assignment that lies about node 1 — a node unreachable from
  the root.
- Root cause: specification error in my claim, not a checker
  soundness bug. The region checker certifies the region it
  visits; entries outside it are uninterpreted.
- Resolution: hypothesis refined to the soundness core
  (acceptance ⇒ root truly NoMate) + completeness on the
  truth; the region-local contract is now documented on the
  function and pinned by a dedicated test
  (`nomate_region_ignores_entries_outside_the_region`).
  Callers needing a global certificate pair it with
  `check_distances`.
- Lesson: state the exact contract before testing; "the
  checker verifies the certificate" was ambiguous about scope.

## F6 — Region checker was greedy, not existence-deciding (2026-12-01)
- What: `check_nomate_region` committed to the first None
  child of each And node. On `A>1,2;O>3;A;O` with dist
  [None, None, None, Some(5)] a valid closed region exists
  (choose node 2) but the checker rejected it via node 1.
- Found by: Cycle 1 adversarial subagent review (executed
  counterexample). Did not violate the on-truth exactness
  claim, but the doc comment overstated the semantics.
- Fix: replaced the greedy closure with the greatest fixed
  point of safe nodes (Or: all children safe; And: some
  child safe or terminal). Acceptance now decides existence
  of a closed region. Regression test added.

## F7 — Region checker panicked on malformed input (2026-12-01)
- What: no length/bounds guard; over-long dist or
  out-of-range root/child indices panicked instead of
  returning false (its sibling checker already guarded).
- Found by: Cycle 1 adversarial subagent review.
- Fix: length, root-bounds, and child-range guards in both
  checkers; regression tests added.

## F8 — Biased GHI generator v1 produced no counterexamples (2026-12-01)
- What: `gen_ghi_biased` v1 (X = Or with a direct mate-leaf
  child, reached directly by the clean branch) generated
  800 mate graphs, 0 FalseNoMate.
- Root cause (structural misreading of the original): in
  the true counterexample the polluted node 5 has a *single*
  child and sits under an And node (node 2) that *requires*
  it; its mate route passes through node 3, which is an
  ancestor on the polluting path. In v1, X was provable
  locally via its leaf child regardless of pollution, and
  no And node required X. Pollution was therefore harmless
  by construction.
- Also learned: duplicating node 5 alone does NOT remove
  the FalseNoMate — the pollution relocates to node 9
  (still shared). The polluted set is a cone, not a node.
  Duplicating node 3 (the repetition target) does remove it.
- Replacement: generator v2 (And-required X, mate route
  through the polluting path's ancestor).

## F9 — Biased GHI generator v2 was genuinely NoMate (2026-12-01)
- What: v2 skeleton produced 800 graphs, 0 mate. The only
  path to the mate leaf ran through the critical And M,
  while M required X and X's only route looped back through
  M — a circular dependency with no entry point, so the
  least fixed point is empty.
- Root cause: again a misread of the original anatomy. In
  G*, the mate leaf hangs off the critical And directly
  (node 2 -> 6 -> 10), and the polluted node's mate route
  exits the cycle at the repetition target via a branch
  outside the polluted cone (3 -> 8 -> 11 -> 13).
- Replacement: v3 mirrors that anatomy exactly (see code).

## F10 — C2-H1 classification overgeneralized (2026-12-01, adversarial review)
- What: Cycle 2's classification claimed FalseNoMate
  requires all alternative root branches to be truly
  non-mate. The adversarial reviewer found 70/720 (9.7%)
  FalseNoMate instances in the mutation corpora where the
  Or root has TWO truly-mate children, jointly disproved
  by one pollution cone. Three minimal instances are
  pinned as regression tests
  (`false_nomate_can_kill_two_mate_root_branches`).
- Secondary deviation: downstream causal polluted nodes
  can be consumed by Or parents (dn summation) rather than
  "required by an And node"; the And-requirement holds
  only for the root-cause node.
- What survives: in all 724 FalseNoMate instances examined
  there is a root-cause polluted node that is shared,
  repetition-tainted, and consumed on a mate route;
  splitting it removes the FalseNoMate. Claims 2 (biased
  family dichotomy, extended to pads 0..24) and 3
  (duplication profile) survived extended attacks,
  including 17,445 graphs with zero stopgap FalseNoMate.
- Fix: C2-H1 reworded existentially over the root-cause
  node; the root-branch clause is dropped.

## F11 — Cycle 3 completeness claim needed scoping (2026-12-01, adversarial review)
- What: E3 reported SccConditioned as exact on all corpora
  tried — true for those corpora, but the adversarial
  review found the completeness boundary beyond them:
  Unknowns (never wrong verdicts) appear on true-NoMate
  roots in dense non-alternating duplicate-edge configs
  from ~20 nodes (up to 39% at n=30, budget 50k). The
  shogi-like alternating configs stayed complete through
  n=30. Most gaps close at budget 200k.
- Hard ceiling: one 20-node graph freezes at the model's
  300,000-step cap (visits 146,557 at budgets 200k and 1M
  alike); budget cannot fix it. This ceiling is a property
  of the model's step cap / no-progress guard, not of SCC
  conditioning itself; the production engine's termination
  machinery differs. Pinned as
  `scc_conditioned_known_completeness_ceiling`.
- Soundness itself survived ~72,300 graphs / ~1.08M runs
  (budget ladder 0..50,000, shuffled children, layered
  SCCs, mutation walks): zero false verdicts. Tarjan and
  scc_exact_solve cross-validated clean (2,400 graphs
  each, the latter up to n=40).
- Fix: claims reworded — soundness as established within
  the tested scope; completeness scoped to alternating
  graphs (all tested sizes) and dense graphs up to ~16-20
  nodes at budget 50k.

## F12 — C6-H2's single-node necessity form was too narrow (Cycle 6 adversarial review, 2026-12-02)

The hypothesis "every incremental FalseNoMate involves an
SCC merge enlarging the component of an already-cached
node on the mate path" survives only in cone form. A
single-node full-split intervention removes the FN in
only 5/104 graphs; the pollution lives in a cone (here
{5, 7, 9} — the repetition target 3 is never itself a
stored-disproof entry), and a fixpoint split of the whole
cone removes the FN in 104/104. Additionally the
condition is necessary but not sufficient: 55 graphs
satisfy it yet stay correctly Mate, because the false
disproof must also be *consumed on the deciding path* —
the root is Or, and if another branch's proof completes
without consuming the polluted entries, the stored
pollution decides nothing. Lesson, again: state necessity
claims at the granularity the mechanism actually operates
at (cones and deciding paths), not at single nodes.

## F13 — A silently unapplied patch (Cycle 7, process failure)

The masked-entry fall-through in `materialize` was
"installed" by a string replacement whose anchor did not
match the actual function (the real code had the stopgap
unsharing branch, not the simplified shape the patch
expected). The replacement was a no-op and the success
message was printed anyway; the defect surfaced only when
a trace showed re-materialization returning the masked
entry itself. Fix in process: every structural patch now
asserts its anchor, and surprising behavior is traced
before it is theorized about. The trace hooks (RT_TRACE)
and arena/certify debug dumps added for this diagnosis
are kept as research diagnostics.

## F14 — Cycle 7 cost claim was visits-scoped, read as general
My Cycle 7 summary claimed Certified's cost was
"essentially identical" to the complete-graph oracle.
True for visits and arena; false for wall-clock at
n=30 density (~9.3x slower, certification overhead).
First discoverer: adversarial reviewer. Lesson: cost
claims must name their metric; visits are not time.
This is why the owner's Cycle 8 directive (measure
wall time, validation counts, SCC time, memory) matters.

## F15 — refresh_scc partition diff is ID-based and over-fires
The changed-set compares member sets keyed by Tarjan
component IDs, which renumber between refreshes; an
unchanged component can compare as changed, producing
spurious merge events (11 events on a 14-node graph,
per the Cycle 7 review). Downstream, spurious events
trigger validations whose masking accidentally aided
completeness — so the precise cycle gate (C8-H6)
"regressed" Unknown 0->1 on mutations by removing
accidents, not by missing real merges. Fix direction:
canonical (ID-independent) partition diff, then
re-baseline every mode that consumes merge events.
First discoverer: Cycle 7 adversarial reviewer
(over-inclusion note); impact identified in Cycle 8.

## F16 — Memoized certification: fewer calls, more time (Cycle 8)
Claim attempted: memoize walk-independent subtree results across one validation round to cut the 43M cert_rec calls on dense graphs. Measured: calls fell to 30M, but validation time ROSE (8.1s -> 22.3s with Vec signature keys; 10.5s with interned u32 keys). Two compounding causes: (1) most subtree results in dense cyclic graphs are walk-DEPENDENT (repetition leaves are everywhere), so the reusable fraction is small; (2) per-call key handling (clone/hash/lookup) is paid on all 30M calls to save a minority. Lesson: for walk-shaped costs, count the DEPENDENT fraction before building reuse machinery; reuse pays only when the independent fraction dominates. Reverted completely (owner rule: ineffective changes are not adopted).

## F17 — Regression suite asserted DAG verdicts where the DAG never engaged (Cycle 9, found by the Cycle 9 adversarial reviewer)
- What: the original tests/cycle9_dag_regression.rs used graphs of 4-21 arena entries, all below the 64-decided-entry engagement threshold; dag_us was 0 in every case, so every asserted "DAG" verdict was a walk verdict. E9's claim "all known counterexamples pass under the DAG verifier" was therefore NOT supported by that suite (it is supported by the reviewer's own engaged corpora and, after the fix, by the rewritten suite).
- Root cause: the engagement threshold was added after the tests were designed, and the tests never asserted engagement. Same family as F13 (silent no-op): an optimization/gate quietly disabling the very path under test.
- Countermeasure: any test claiming a gated path's verdict must assert the path engaged (dag_us > 0 and dag_certified + dag_fallback > 0). The suite was rewritten with root-at-index-0 tilings sized to engage; cap-overflow and pop-cap paths are exercised via test-only overrides (review F2). Review F3 (base-case order asymmetry, completeness-only) was fixed to match cert_rec exactly.

## F18 — the positive control that could not fail (2026-12-02)
The C11 plan required the UNSOUND reverse-inclusion reuse to produce FalseNoMate on the GHI family as a positive control. It produced none (nor anywhere else) — only Unknown growth. Root cause, verified by reading cert_rec: certification checks each decided entry's ENTIRE derivation against that entry's OWN stored signature plus derivation-internal ancestors; a derivation assembled through a bogus reuse contains repetition leaves claiming ancestors outside the certified entry's signature, so certification fails and the entry is masked. Architectural consequence: in the Certified design, materialize-level sharing choices (exact, subset, superset, even adversarial) cannot manufacture false verdicts — they move completeness and performance only; the entire soundness burden sits in certification. The hunt's sensitivity is still validated, but by completeness damage (rev: Unknown 9->76 on random), not by false verdicts. A false-verdict positive control requires bypassing certification itself (e.g. the unsafe modes of Cycles 3/6, where FalseNoMate=400 was observed). C11_THEORY.md T1/T2 should be read with this scope: they characterize when certificates TRANSFER (productivity), which is what the implementation exploits; soundness of the whole remains the certifier's.
