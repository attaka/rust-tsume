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
