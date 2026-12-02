# Next (updated 2026-12-02, Cycle 8 close)

## Immediate
- Cycle 8 adversarial review: running (claims: canonical diff, two-phase fixpoint, dirty completeness, hd-gate, no-exact, F15 case). Fold verdicts into EXPERIMENTS.md when delivered; fix any refutation before Cycle 9.

## Cycle 9 (per owner): real shogi positions / SFEN counterexample generation
- Harness ready: examples/prod_audit.rs (built, not yet run). Compare production DfpnSolver (stopgap on/off) vs the position oracle on generated small positions; any production false verdict is report-first.
- Also: apply the graph-model findings to position graphs extracted from real searches.

## The DAG certification design (Cycle 8 output; candidate for Cycle 10 integration study)
Replace per-entry tree walks with ONE bottom-up fixpoint over the arena DAG:
for each entry j and want in {pn, dn}, compute Req_w(j) = an antichain of minimal "required ancestor" sets: a repetition leaf for gid g contributes {g}; combining at node j discharges gid(j) from children's sets (j is their ancestor); Or/pn takes the union of children's antichains (any child), And/pn the cross-product union (all children), capped; entry i is certified iff some set in Req_w(i) is a subset of sig(i). Cycles ground out naturally (no finite derivation -> empty antichain). This changes certification from O(tree size) per entry to O(arena x antichain work) per round, shares subtrees by construction, and is the same object as a ProofDag whose nodes carry discharged-assumption sets — the concrete commonality with Antigravity's work. Open questions: antichain growth bounds on dense graphs; incremental maintenance of Req under merges; equivalence proof against cert_rec (the req-set semantics must match the walk's faithfulness exactly, including the raw-root rule).

## Standing items
- Result-typed API for mate_within / public graph entry points (owner's long-term note; evaluate at Cycle 10).
- TCA comparison (from Cycle 3) still unrun.
- z206 exact-43 stage remains open (Stage separation showed the failure is in exact-shortest refinement, not mate discovery).

## Cycle 10 (opened 2026-12-02)
- Design: docs/research/muse/CYCLE10_DESIGN.md (certified disproof sharing, staged, flag-gated). Coordinate with agy's DisproofPieces (E-3) via Issue #7 before building — duplicate-work risk.
- prod_audit (production stopgap vs unsafe vs exact oracle on ~1,900 generated positions) running; results to EXPERIMENTS when complete.
- Persistent incremental Req (graph model) remains the identified next step for the 2x-vs-oracle target if the owner wants the graph line continued.
