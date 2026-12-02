# Theory integration — Theorems A/B/C cross-checked (2026-12-02)

Source: Line B's THEOREMS.md (branch
research/autonomous-c9plus-20261202, preserved at 0c059da).
Cross-checked against Line A's implementation and review
results. Status discipline: [argued] = proof sketch at the
model level, [empirical] = experiments only. Nothing here
is a machine-checked proof.

## Theorem A — walk certification W equals Req-set
## certification D (modulo the terminal/discovered gap)

Preconditions (from THEOREMS.md): P1 link fidelity, P2
read discipline (root raw, others via eff, same mask
state), P3 value gates, P4 frozen state within a round,
P5 caps degrade to rejection.

Implicit assumptions made explicit:
- A-i. sig(i) is read from the CURRENT shared map at
  validation time. (Line B review finding c5: sig_of is
  built by last-write over `shared` iteration; sound
  under the current materialize discipline, unguarded if
  that discipline changes.) The root subset test is the
  ONLY place sig enters D; Req itself is sig-free.
- A-ii. The root step's raw read is load-bearing: the
  target's own stored value is the claim being certified,
  while every other entry is read via eff. Both lines
  implement this identically.
- A-iii. The gap closure (accepting genuine terminals
  without discovered[gid]) rests on a materialize-time
  invariant — a terminal entry's leaf fact is established
  when the entry is created and never revised — which is
  a property of the solver's entry lifecycle, not of the
  graph. Line A adopted the closure unconditionally
  (Cycle 9 review F3); Line B gates it behind
  cert_dag_term_open. Under A-iii both are the same
  function; without A-iii, Line B's default (gap open)
  is the conservative choice. KEEP A-iii STATED wherever
  the closure is used.
- A-iv. Finiteness: W's trees are finite by the visiting
  check; D's fixpoint ranges over antichains of subsets
  of a finite gid set, hence a finite lattice. The
  equivalence proof's stage induction is the only
  non-routine step (both lines agree).

Cycle 11 interaction: persistence (Theorem C) must
preserve P4 in the form "no input of a cached Req entry
changes without dirty-marking" — P4 generalizes from
"frozen within a round" to "changes are exactly the
dirty set".

## Theorem B — worklist iteration equals sweep iteration

Uncapped: [argued] standard chaotic-iteration result for
a monotone operator on a finite lattice; both lines'
implementations satisfy fairness (full seeding + parent
re-enqueue on change).
Capped: EQUIVALENCE IS NOT A THEOREM for either line.
The caps are different budgets over a non-monotone
operator (A: 30m+100 pops; B: 128m+1024 pops; sweep:
m+2 passes), so neither capped variant's accepted set
provably contains the other's. What DOES hold for both,
and is the only direction soundness needs:
  capped-D(i, w) = true  ==>  W(i, w) = true
because overflow only ever REMOVES antichain sets
(degrades toward rejection), and every surviving set is
genuine (Theorem A invariant). The converse direction
(completeness under caps) is [empirical] only: A ~1.7M
engaged certifications with zero divergence, B ~22.8k
runs with per-graph outcome identity.

## Theorem C — boundary freezing (persistence), by
## change type

Statement: if A-set ⊇ ancestor closure (via reversed
children links) of every entry whose INPUTS changed
(values, mask, children links, terminal status,
discovered status), then Req(j) for j outside A-set is
unchanged, and recomputing only A-set (reading out-of-A
children at cached Req) yields the same global least
fixpoint.

Per change type:
- Entry ADDITION: holds. New entries start with base
  Req; the only entries whose inputs change are the
  expanders that link to them — dirty by construction.
- Value / mask change: holds, given the write-site audit
  discipline (every mutation site marks its entry).
- discovered flip: holds; monotone (false->true) in
  this solver, and it is a base-case input, so the
  flipped entry must be in the dirty set.
- SCC merge/split: NOT an input to Req at all. Req
  depends on links/values/masks/discovered, never on
  SCC ids. Merges matter only through the validations
  they trigger. (Splits cannot occur in this solver:
  `discovered` is monotone and links are append-only.)
- Dependency REMOVAL (link deletion, entry eviction):
  THEOREM C FAILS in general. Counterexample shape:
  entry p's cached Req contains a set whose derivation
  passes through child c via link p->c; delete p->c.
  The ancestor closure of the change, computed over
  CURRENT parent links, no longer reaches p (the link
  that made p a parent of c is gone), so p is never
  recomputed and its stale Req can still certify —
  over-acceptance. Sufficient repairs: (a) links are
  append-only while entries live (the graph solver's
  actual discipline — C holds), or (b) a removal marks
  the FORMER parents dirty BEFORE the link is dropped,
  or (c) cached Req entries carry their support and a
  reuse-time existence check rejects certificates whose
  support was evicted (the production design in
  CYCLE10_DESIGN.md). Cycle 11 implements (a) and must
  not silently assume more.
- Signature change: sig is not an input to Req (only to
  the root test), so no Req invalidation; the root test
  must read the current sig (assumption A-i).

Necessary-and-sufficient framing for Cycle 11: reuse of
cached Req(j) is verdict-equivalent to full recomputation
IFF every input change since the cache was computed has
its ancestor closure inside the recomputed set. The
"if" is Theorem C. The "only if" is shown by the removal
counterexample above and by a value-flip counterexample
(flip one leaf's claim in j's cone without marking j:
cached Req certifies a claim the new graph refutes —
constructions in the Cycle 11 test plan). In practice
Cycle 11 adopts the conservative sufficient condition:
dirty = write-site-marked entries, recompute set =
ancestor closure of dirty, links append-only.

## Lean 4 formalization path (side artifact, must not
## delay the main line)

Abstract model: finite directed graph of entries with
labels (kind, terminal class, value claim, mask); W as
an inductive predicate over finite trees; Req as the
least fixpoint of a monotone operator on antichains
(Mathlib: complete lattice of antichains is overkill —
model Req as sets of sets with the information order and
prove the fixpoint exists by finite iteration bounded
by the lattice height). Theorem A: stage induction.
Theorem B: chaotic iteration = Kleene iteration for
monotone maps on finite lattices (fairness as a
hypothesis). Theorem C: a locality lemma about
fixpoints under input changes confined to a
downward-closed complement. Caps: model as a separate
refinement that only removes sets; prove the
one-directional soundness (capped-D ==> W) and state
the equivalence as an explicit non-goal. Estimated
skeleton: definitions + statements with `sorry` proofs
is a small artifact; full proofs are a separate project.
