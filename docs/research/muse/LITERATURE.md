# Literature positioning (surveyed 2026-12-02, autonomous night run)

Purpose: separate what the published record already solves
from what this workstream (Cycles 1–10) actually adds.
Sources are the papers/posts themselves as retrieved;
interpretive claims are marked [synthesis].

## Already solved in the literature

### 1. GHI as a search-time discipline — Kishimoto & Müller (AAAI 2004)
"A General Solution to the Graph History Interaction
Problem" (https://cdn.aaai.org/AAAI/2004/AAAI04-102.pdf).
Store TT entries together with an encoded path when the
stored result depends on repetitions; store unconditionally
when it does not. Guarantees correctness for alpha-beta and
df-pn with small overhead; compatible with TT replacement
schemes (proof reconstruction: Kishimoto 2005). This is the
canonical solution to GHI *at search time*, in checkers and
Go experiments.
Relation to us [synthesis]: our SCC-conditioned key
(node, path ∩ own SCC) is a descendant of the same idea —
condition reuse on exactly the history that can matter.
K&M do NOT address: a cache whose validity must be
re-established after the *discovered* graph's SCC partition
merges (our incremental setting, Cycles 6–8), nor any
notion of a re-verifiable certificate for a cached entry.

### 2. Infinite loops, underestimation, overestimation — Kishimoto (AAAI 2010)
"Dealing with Infinite Loops, Underestimation, and
Overestimation of Depth-First Proof-Number Search"
(https://cdn.aaai.org/ojs/7534/7534-13-11064-1-2-20201228.pdf).
df-pn(r) (Kishimoto 2005) cures infinite loops by ignoring
repetition-tainted proof/disproof numbers but underestimates
them; TCA (threshold controlling) fixes underestimation by
raising thresholds when a loop threatens; SNDA (source node
detection) fixes the DAG double-counting (overestimation) of
pn/dn. On hard tsume-shogi: df-pn+TCA+SNDA solves 77/78,
df-pn(r) 64/78.
Relation to us: TCA/SNDA are *search guidance* results
(thresholds and pn/dn accuracy). They say nothing about
whether a reused disproof is *sound* after incremental
merges, and nothing about certificate re-verification cost.
Our C3 note stands: TCA has not been implemented in the
graph model; it remains an open comparison point, now with
a precise citation.

### 3. Production tsume solving — KomoringHeights (KHO) v0.4.0
Author's writeup: https://komorinfo.com/blog/komoring-heights-v040/
df-pn+ (position-dependent initial pn/dn), TCA for infinite
loops, a *complete* GHI countermeasure (author's claim;
details in his linked article), and — notably — only a
*heuristic* mitigation for pn/dn double counting under
confluence: the author states exact confluence detection
was considered too expensive and not adopted. Microcosmos
(1525 plies) solved in 2m49s.
Relation to us: KHO is the performance bar for production
tsume, and its design choices mark the practical frontier:
verdict soundness for GHI is claimed at the implementation
level, but there is no published formal model, no
adversarial counterexample corpus, and double counting is
handled heuristically (values, not verdicts). Our model's
contribution is on the verification side, not (yet) a
faster production search.

### 4. Game-solving theory — attractors and fixpoint acceleration
Winning regions of reachability games are least fixpoints
(attractor computation); the modal mu-calculus
characterization is classical. A recent formal-methods
relative: "Faster Game Solving by Fixpoint Acceleration"
(Hausmann et al., https://arxiv.org/html/2404.13687v1/),
which summarizes DAG substructures inside parity-game
fixpoints to speed convergence.
Relation to us [synthesis]: our scc_exact_solve is an
attractor computation over the discovered graph, and the
Req-set fixpoint is a fixpoint over summarized (shared)
subderivations. The acceleration literature solves *whole
games* from scratch; it does not certify entries of an
incremental heuristic search.

## What this workstream adds (the delta)

1. A counterexample-driven model of the *incremental*
   problem: SCC conditioning is exact on the complete graph
   (C3) but its naive incremental form collapses to unsafe
   sharing via the empty-signature collision across merges
   (C6, mechanism verified at the event level). Neither
   K&M 2004 nor TCA/SNDA formulate this setting: the
   partition itself is a moving target during search.
2. Certificate-based selective reuse (C7) and its cost
   theory: certification, not search, becomes the bottleneck
   (88% of wall time on dense graphs, C8), a cost category
   absent from the df-pn literature, which prices TT
   operations as O(1) lookups.
3. The Req-set transformation (C9–C10): pushing the path
   context into the certified *value* (antichains of
   required ancestors) turns walk-dependent certification
   into a context-free least fixpoint over the arena DAG,
   computable by chaotic worklist iteration, with an
   equivalence theorem against the walk (THEOREMS.md,
   argued, not machine-checked). Closest relatives: K&M's
   path-conditioned keys (key-side, search-time) and agy's
   ProofDag checker (proof side; its checked property is a
   pure function of exact positions, which is why it can
   memoize where our walk could not — F16).
4. Discipline artifacts: pre-registered hypotheses,
   hold-out seed bands, failure records with numbers
   (FAILURES.md), and adversarial reviews that have already
   falsified two of our own claims (F10, C9-H4).

## Still open (not solved by us or, to our knowledge, elsewhere in this exact form)
- TCA comparison inside the graph model (unrun since C3).
- Persistent Req across validation rounds (Theorem C,
  stated, unimplemented) — the remaining known lever on
  certification cost after the worklist.
- Production integration: certification machinery inside
  DfpnSolver under a feature flag with fair comparison
  (owner's Cycle 10), including TT eviction, which breaks
  Theorem C's append-only precondition and the canonical
  diff's monotonicity precondition (HYPOTHESES.md #5).
- Machine-checked formalization of Theorem A.
- The owner's 2x wall-clock target vs the complete-graph
  oracle: improved from ~8–9x to ~4x (sweep DAG) with the
  worklist expected to narrow it further; not yet certified
  as met on a contention-free run.
