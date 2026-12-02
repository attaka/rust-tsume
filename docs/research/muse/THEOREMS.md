# Theorem statements for the certification machinery (draft, 2026-12-02)

Status key: [argued] = proof sketch believed complete at the
model level, not machine-checked; [empirical] = supported
only by the recorded experiments. Nothing here is a formal
proof; the "formalization path" notes say what a Lean/Coq
development would need. Experimental support is cited per
theorem and must never be reported as proof.

## Setting and notation

Arena entries i, j range over the df-pn arena of
`GraphDfpn` (src/soundness.rs). Each entry has a graph node
gid(i), stored (pn, dn), a mask state (invalid flag), and
children links (arena indices) fixed at expansion.
eff(i) = stored value if not masked, else (1, 1).
sig(i) = the entry's cache-key signature (set of graph
nodes), or None for unshared/orphan entries (treated as the
empty set with walk-only discharge).
A claim direction w in {pn, dn}; entry i "claims w" iff its
stored value in direction w is 0.

Walk certification W(i, w, sigma): cert_rec accepts iff
there is a finite tree of arena entries rooted at i (read
raw), other entries read via eff, leaves genuine terminals
or repetition leaves whose target gid lies on the tree
path from i (the "walk") or in sigma, internal nodes
combining by (kind, w): Or/pn and And/dn existential,
And/pn and Or/dn universal (nonempty), every internal
entry expanded with discovered gid, and no entry repeated
on any root-to-leaf path (the visiting check).

Req-set certification D(i, w, sigma): the least fixpoint
Req_w over the arena cone as implemented in dag_certify,
with Req_w(leaf) = {{gid}} for repetition leaves,
{empty set} for genuine terminals, empty antichain for
non-claiming / unexpanded / undiscovered entries;
combining discharges gid(j) at each entry j; caps
(CAP=16 sets, CROSS_CAP=64 intermediate) degrade an entry
to the empty antichain on overflow. i is D-certified iff
one combining step at i (read raw) over children's Req
sets yields a set S with S subset of sigma ∪ {gid(i)}.

## Theorem A (equivalence of the two certifications) [argued]

Under preconditions P1–P5 below, for every entry i,
direction w, and sigma = sig(i):
  D(i, w, sigma) = true  ⟹  W(i, w, sigma) = true, and
  W(i, w, sigma) = true  ⟹  D(i, w, sigma) = true OR the
  derivation witnessing W uses a terminal entry whose gid
  is not discovered (the coverage gap, below).

P1 (link fidelity). Arena children links are exactly the
derivation links the walk follows; both passes read the
same links.
P2 (read discipline). Both passes read the root raw and
every other entry via eff, against the same mask state.
P3 (value gates). A non-terminal entry contributes to
either pass only if it is expanded, its gid is discovered,
and eff claims w; terminal entries contribute only their
leaf fact.
P4 (monotone growth). Within one validation round, mask
states and stored values are frozen (the two-phase
discipline of validate_decided).
P5 (cap safety). Overflow in D degrades to rejection, so
caps can only shrink D's accepted set.

Proof sketch. (D ⟹ W) Induction on the fixpoint stage at
which each Req set appears. A set S in Req_w(j) at stage
k+1 is built from children's sets at stage k; by IH each
child set corresponds to a finite walk-derivation of that
child whose undischarged repetition targets are exactly
the set members; discharging gid(j) is sound because j is
on every such derivation path below j... (the path in the
assembled tree passes through j). Assembling the child
derivations under j gives a finite tree; entries cannot
repeat on a path because a repeated entry would require a
strictly descending stage assignment around a cycle,
contradicting finiteness of stages. The root step is the
same assembly with sigma in place of an ancestor.
(W ⟹ D, modulo the gap) Induction on the walk tree:
assign each tree node the set of repetition targets on its
subtree discharged neither inside the subtree nor by
ancestors within the tree; show by induction from the
leaves that this set (or a subset) belongs to the
antichain the fixpoint computes for that arena entry —
antichain minimization only removes supersets, and the
subset test at the root is monotone in that removal.
The gap: P3 as implemented in dag_certify additionally
requires discovered(gid) for TERMINAL entries, while the
walk accepts genuine terminals (and faithful repetition
leaves) without that check. Hence D can reject where W
accepts; validate_decided falls back to W, so the gap
costs performance, never soundness. Closing it is a
one-line change whose safety rests on: a terminal arena
entry's leaf fact is established at materialization and
does not depend on discovered[]. [empirical: zero
divergences and identical Unknown counts on 1,526 dev
graphs + dense 30, E9 autonomous; the gap's frequency is
measurable via dag_fallback = 154 on dense dev.]

Formalization path: model the arena as a finite directed
graph with node labels; define W as an inductive predicate
(finite derivation trees) and Req as a least fixpoint over
the finite lattice of antichains of subsets of gids;
P1–P5 become hypotheses of the equivalence lemma. The
stage-induction is the only non-routine step.

## Theorem B (worklist = sweep) [argued]

The combine operator F on Req tables (componentwise, per
entry and direction, caps aside) is monotone in the
antichain information order (A ⊑ B iff every set in B has
a subset in A). Both the full-sweep iteration and the
chaotic worklist iteration start from bottom (base values
at terminals, empty elsewhere) and apply F until stable;
for a monotone operator on a finite lattice, every fair
chaotic iteration reaches the least fixpoint (standard
result). The worklist is fair: every entry is computed at
least once, and every change enqueues all cone-parents.
With caps, F is not literally monotone (overflow maps to
bottom); both iterations degrade to "not converged" on
their respective caps, which validate_decided treats as
certification failure for every target (walk fallback).
CAVEAT (Cycle 9/10 adversarial review, 2026-12-02): the
two caps are different budgets (sweep m+2 passes vs
worklist 128m+1024 pops) over a non-monotone operator, so
"same failure posture" is an empirical observation, NOT
part of this theorem: a graph where one iteration
converges and the other caps out, or where the capped
operator has distinct fixpoints reached by the two
iterations, is possible in principle. None was found in
~22,800 adversarial runs (per-graph outcome identity
held everywhere measured), but the capped case must be
reported as experimentally supported only.
[empirical: identical dag_certified / dag_fallback totals
on GHI 800, mutations 196, random14 500 — E10 when run.]

## Theorem C (boundary freezing, for persistent Req) [argued, not yet implemented]

Let A be a superset of the ancestor closure (via children
links, reversed) of every entry whose inputs changed since
the last fixpoint: stored values, mask state, children
links, terminal status, discovered status. Then for every
entry j not in A, j's descendant cone is disjoint from the
change set, so the least-fixpoint Req_w(j) is unchanged.
Consequently recomputing Req only on A, with out-of-A
children read at their cached Req, yields the same global
least fixpoint. Preconditions: parent/children links are
append-only while entries live (else the closure can miss
a dependent); every mutation site marks its entry dirty
(the Cycle 8 write-site audit discipline); arena entries
are never recycled under a different gid.
