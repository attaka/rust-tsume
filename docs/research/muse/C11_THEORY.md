# C11 theory — signature-inclusion certificate reuse (2026-12-02)

Status discipline: everything below is [argued] at the
model level unless marked [empirical]. Zero observed
misjudgments in any experiment is NOT a proof; the
theorems below are the proof obligations, and the
implementation may only use conditions stated as
sufficient here. Anything else falls back to the walk
certifier or to Unknown.

## Semantics

Graph G = (V, kind, children, mate_leaf), root 0. SCCs
are taken over the graph relevant to the mode (complete
graph for the oracle view; discovered graph for the
incremental view — the statements below are relative to
a FIXED SCC partition under which signatures are
computed; if the partition changes, certificates are
re-validated, which the existing merge machinery does).

Path: a sequence of gids from the root to the current
node. Signature of gid g on path pi:
  sig(pi, g) = sorted set of pi-members belonging to
  SCC(g).
An arena entry e = (g, sigma) stores values (pn, dn)
and, implicitly, a derivation: the finite structure
obtained by following deciding children (pn claim: Or
needs one child, And needs all; dn claim: Or needs all,
And needs one). A derivation contains repetition leaves:
entry occurrences claiming "gid g' is an ancestor".
Such a leaf is GENUINE on path pi iff g' occurs in pi.

Req_w(e) (w in {pn, dn}) is the antichain of minimal
sets A subseteq V such that some genuine derivation of
e's w-claim has all its repetition-leaf targets inside
A union Internal(D), where Internal(D) is the set of
gids occurring as ancestors WITHIN D itself. Computed
as a least fixpoint (Cycle 9); the capped computation
returns an UNDER-approximation (sets only ever dropped),
so acceptance tests using it stay sound and lose only
completeness.

Acceptance: entry (g, sigma) is accepted for direction
w iff exists A in Req_w(e) with A subseteq sigma + {g}.

## Theorems

T1 (monotone reuse; SUFFICIENT). If (g, sigma) is
accepted for w, then for every sigma' superseteq sigma
(within the same SCC), the same derivation certifies
the w-claim on every path whose signature is sigma'.
Proof sketch: the witnessing A satisfies
A subseteq sigma + {g} subseteq sigma' + {g}; every
repetition target is either internal to the derivation
(path-independent) or in sigma, hence an ancestor of
any sigma'-path, since a path contains every member of
its own signature. Genuineness is preserved. []

T2 (exact per-reuse condition; NECESSARY AND SUFFICIENT
relative to the stored derivation family). Reusing
entry e on a path with signature sigma' is sound for w
iff exists A in Req_w^exact(e) with
A subseteq sigma' + {g}. Necessity is relative to the
derivations of the stored values: if every A contains
an element outside sigma' + {g}, every derivation of
the claim uses a repetition target that is not an
ancestor on the new path, so none is genuine there.
With capped Req (an under-approximation) the test
remains sufficient and may lose necessity — the safe
direction: it falls back to the walk or to Unknown.

T3 (direction separation). T1/T2 hold per direction
independently. A pn-certificate licenses reuse of the
pn claim only; the dn values of a reused entry are
uncertified unless their own Req test passes, and must
otherwise be read with masked (1,1) semantics. Proof
and disproof derivations have different shapes (the
deciding-children structure differs by direction and
node kind), so no cross-direction transfer is claimed.

T4 (undecided entries carry no certificate). If e is
not decided in direction w, there is no w-certificate
and inclusion reuse must not manufacture one. Sharing
an undecided entry as a search node is governed by the
system-wide invariant, unchanged from Cycles 7-9: NO
verdict is emitted without a certificate over the
ACTUAL stored derivation, checked against the REUSING
path's signature via T2. Intermediate value propagation
through shared entries is heuristic guidance only.

Applicability condition (move limits / thresholds).
In this graph model pn/dn are exact distances, so
certificates are threshold-free. Production df-pn
values are threshold-relative; transferring C11 to
production requires certificates over exact claims, or
re-validation per threshold. Recorded as a condition,
not silently assumed.

## Counterexample obligations (before/with implementation)
- Positive control: the REVERSE inclusion (reuse under
  sigma' strictly smaller than the certified sigma)
  must reproduce FalseNoMate on the GHI family. If the
  hunt cannot catch the known-bad rule, the hunt itself
  is invalid.
- Sound-rule hunt: T1/T2 reuse vs the independent
  reference solver over the GHI family, mutations,
  random and dense corpora, plus constructed cases with
  cycles, history dependence, undecided roots (tiled
  graphs whose root stays Unknown), and forced subset /
  superset signature relations.
- Any counterexample found is minimized (shrinker) and
  added to the regression suite; the rule is then
  restricted or abandoned, never patched around.

## Implementation boundary (Antichain method)
At materialization, an exact-key miss may fall back to
a stored DECIDED entry (g, sigma_s) with sigma_s
subseteq sigma_new whose T2 test passes for the
direction(s) being reused; uncertified directions are
masked. Inclusion checks are counted and timed (the
check itself is a cost). Expected effect (hypothesis
C11-H1): arena growth on fragmented corpora (seed 17
shape) drops materially because small-signature
certificates serve superset paths; C11-H2: no verdict
changes vs exact-match on any corpus (oracle-checked);
C11-H3: inclusion-check overhead stays below the saved
recomputation. All three are empirical until measured.

## Addendum (2026-12-02): adversarial verification of the semantics

### Fixed derivation vs position truth (the distinction everything rests on)
reference_solve computes the truth of the graph game: positional and
path-independent. A certificate, by contrast, certifies a FIXED
derivation — a finite structure of arena entries and repetition
leaves extracted from the CURRENT links at certification time —
relative to an ancestor set A. T1/T2 are statements about derivation
validity only. Position truth follows solely through the bridge
invariant of the solver: a verdict is read only from a root entry
whose derivation is certified under the root's own context
(A = sig(root) = empty at the root path, plus walk-internal
ancestors). Certificates certify the BOOLEAN claim (pn = 0 or
dn = 0); the walk re-derives decidedness from links and never
checks numeric distances, so distances are not part of the
certified semantics.

### Checklist audit (conditions the semantics must not omit)
- Ancestor conditions, positive form: every repetition-leaf target
  of the derivation lies in A or is discharged inside the
  derivation (an internal ancestor). Negative form: equivalently,
  no required target is absent from A. There is no leaf that
  asserts non-ancestry; the only negative-side precondition is on
  the KEY discipline — sig must not under-approximate the path's
  same-SCC ancestors, or certificates are attributed to contexts
  that lack claimed ancestors (the Cycle 8 entry-point failure,
  FN = 7, is exactly this violation).
- Proof / Disproof: Req_pn and Req_dn are independent antichains
  (T3). Neither licenses the other. (The implementation masks
  whole entries; certification itself is per-direction. The
  coarsening costs completeness only.)
- Remaining moves / search boundary: certificates are
  threshold-free exact claims about the graph game. The visit
  budget decides which derivations exist, never their validity.
  Values frozen by the step cap (Cycle 3) are search artifacts,
  not certificates; certification re-derives from links, so an
  artifact without a genuine derivation degrades to Unknown,
  never to a false verdict. PRODUCTION df-pn caveat (unchanged):
  pn/dn there are threshold-relative, so transfer to production
  requires exact claims or per-threshold revalidation.
- Undecided edges and graph updates: arena links are append-only
  EXCEPT the re-materialization rewrite (a masked child is
  replaced and the parent's link is rewritten), which changes
  the derivation itself. Certificates are therefore evaluated
  against the links and masks (eff) at certification time; any
  trust in a previously evaluated certificate must be revoked on
  rewrite, merge, or masking change (the epoch events).
- SCC structure changes: stored signatures are plain gid sets;
  T1/T2 are stated over gid sets and are partition-independent.
  A merge enlarges future signatures (keys become more
  specific: less sharing, completeness only) and triggers
  revalidation through on_merge. SCC changes do not alter the
  meaning of an already-stored set.
- Undecided values mid-search: T4 — an undecided direction has
  no certificate and nothing to transfer; the decided-only
  restriction in the implementation is T4 enforced. A stored
  value between formation and certification is a claim about a
  derivation that may have been rewritten since (the skew
  clause): verdict-time certification, or epoch-guarded trust,
  is what ties the value to the derivation actually certified.

### The positive control (E17): the hunt demonstrably detects false verdicts
Trust mode (certification skipped for reused entries) separates
the two failure channels:
- Formation + transfer (gid-only sharing incl. undecided
  entries, blind_always): WITH trust, FalseNoMate = 400/800 on
  the GHI family (the Unsafe mode's exact count), 78/196 on
  mutations, and the hand-made counterexample falls in 11
  visits with trust firing twice. WITHOUT trust (honest
  certification of the same shared entries): FN = 0 everywhere
  — certification alone catches every formed bogus value on
  these corpora (at a completeness price: random Unknown
  42 vs 9 baseline).
- Transfer only (subset / reverse / blind over DECIDED
  entries, exact-key formation): FN = 0 in all arms, thousands
  of trust firings. For the subset direction this is T1
  behaving as predicted. For the reverse direction it is NOT
  evidence of safety: reverse hits are rare and the formed
  counterexample entry is never re-materialized under a
  smaller signature in these trajectories; T2 marks the
  direction non-transferable and blind_always shows the
  failure channel is real when formation is enabled.
- Epoch discipline (trust revoked on merge / rewrite /
  masking) does NOT rescue blind_always: the counterexample
  still falls (fires = 2, poison formed and consumed inside
  one epoch). Epochs guard against staleness of once-valid
  certificates; they do nothing against context-invalid
  formation. The two channels must not be conflated.
