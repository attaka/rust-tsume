# Research Hypotheses (Muse workstream)

Status key: `untested` / `testing` / `supported` / `refuted` /
`rejected (with reason)`. A hypothesis moves only on measured
evidence recorded in EXPERIMENTS.md; impressions do not count.

## Cycle 1 — Verifier soundness (started 2026-12-01)

### C1-H1: check_distances characterizes the true distances — status: supported (Cycle 1 corpus)
Claim: for every finite AND/OR graph, the set of assignments
accepted by `check_distances` is exactly {the true least
fixed-point distance assignment}.
- Grounds: local conditions pin mate leaves to 0; Or = 1 + min
  over in-children; And = 1 + max over children (all in);
  None-nodes have no in-child (Or) / at least one out-child
  (And). Around any directed cycle the Some-values would have
  to strictly increase by 1 per edge and return to the start —
  impossible — so no spurious cyclic Some-assignment exists.
- Falsification: exhaustive assignment enumeration on small
  graphs (n ≤ 5, values None ∪ 0..=2n) and single-node
  mutation sweeps on larger generated graphs. One accepted
  non-true assignment refutes the claim.
- Success criterion: 0 unexpected acceptances across the
  enumerated + mutated corpora.

### C1-H2: check_nomate_region is sound and complete for roots — status: refuted as stated, refined (F5)
Original claim (too strong): accepts iff the whole assignment
is the truth. Refined claim: acceptance implies the root is
truly NoMate (soundness core), the true assignment is
accepted iff the root is NoMate (completeness), and entries
outside the visited region are uninterpreted.
- Soundness risk: the greedy closure follows one chosen None
  child per And node; closure conditions are clearly necessary.
  Sufficiency argument: if the closure completes, the chosen
  children define a defender strategy whose reachable set is
  closed and mate-leaf-free, so the attacker never mates.
- Falsification: exhaustive assignments on small graphs with
  a None root; mutated certificates over mate roots (any
  acceptance refutes soundness).

## Cycle 2 — Structural GHI counterexamples (planned)

### C2-H1: Pollution topology is necessary for unsafe FalseNoMate — status: supported with refinements (E2)
Refinements measured in Cycle 2: the polluted set is a cone
(duplicating one node relocates pollution to the next shared
node). CORRECTION (adversarial review, F10): the clause
"all alternative root branches are truly non-mate" is FALSE
in general — 70/720 structured FalseNoMate instances have
two truly-mate root children jointly disproved by one cone,
and downstream causal nodes may be consumed by Or parents.
The surviving form is existential: some root-cause node is
shared, repetition-tainted, and consumed on a mate route,
and splitting that node removes the FalseNoMate. (In the
biased family itself the dichotomy still holds exactly:
FalseNoMate appears precisely when the decoy is terminal,
because there the second branch is the polluted one.)
Claim: the unsafe-sharing model returns FalseNoMate only on
graphs containing the pollution pattern: a node X that (a) is
shared, (b) lies on every mate path of some ancestor, and
(c) is first expanded under a path where a repetition through
X is a leaf, while under another path it is not.
- Method: systematic mutation/composition of the known
  14-node counterexample (edge additions/deletions, subtree
  grafting, node duplication) + a biased generator targeting
  the pattern; classify all FalseNoMate instances found
  against the pattern.

## Cycle 3 — Recovering disproofs lost to the GHI stopgap (done, pending adversarial review)

Status (2026-12-01): C3-H1 realized as `scc_exact_solve`
(exactness vs the reference verified on 2,000+ graphs; it is
the ceiling, not a search strategy). The winning strategy is
a refinement of C3-H2: the history signature of a node is
its current-path intersection with its own SCC
(`GMode::SccConditioned`). Justification: a repetition leaf
fires only when a descent closes a cycle, and a cycle lies
inside one SCC, so ancestors outside the node's SCC cannot
influence its value. Measured (E3): exact verdicts on all
2,496 corpus graphs, NoMate confirmation 100% vs the
stopgap's 31.8%, zero false verdicts, ~1.3x the stopgap's
visits. C3-H3 (TCA proper) was not implemented; instead a
simpler sound variant, Pessimistic pricing (repetition leaf
= Unknown), was measured and is much weaker (36.3% NoMate
confirmation; 0/800 mate on the GHI family, whose proofs
must pass through a cycle). TCA remains an open comparison
point, not a claim.

Baseline (measured, PR #8): stopgap confirms 1,129 / 3,523
true NoMates (32.0%) on the combined random sweep; unsafe
confirms 3,514 (99.7%) but with a demonstrated FalseNoMate
failure mode. Provisional target set by the user: **≥ 90%
NoMate confirmation with zero false verdicts** on the model
corpus (random + structural).

### C3-H1: SCC-exact solving recovers most lost disproofs
Solve strongly connected components bottom-up: inside an SCC,
compute the exact attractor/reachability fixed point instead
of treating repetitions as history-dependent; acyclic
condensation behaves like a DAG. Prediction: confirmation
rate close to unsafe, false verdicts zero (exactness by
construction).

### C3-H2: History-conditioned disproof cache
Cache disproofs keyed by (node, relevant history signature =
set of ancestors that occur in the node's reachable region).
Prediction: recovers the subset of cases where pollution is
confined to few ancestors; weaker than C3-H1 on dense cycles.

### C3-H3: TCA-style threshold control
On detecting a cycle during expansion, adjust thresholds
instead of poisoning values. Prediction: improves over the
stopgap but cannot reach SCC-exact rates on graphs whose
NoMate proof inherently needs cycle reasoning.

## Cycle 4 — z206 stage-separated benchmark (running)

### C4-H1: The Full-mode failure on z206 is concentrated in
### post-proof stages, not in mate discovery
Evidence so far (Codex, old SHA 4b6367b): proof_ms ≈ 48 s of
an 88 s Unknown outcome; refinement consumed the rest.
Re-measure at main 85bed7c with stage separation before
drawing conclusions.

## Standing rules

- A hypothesis is `supported` only with corpus size, seed set,
  and reproduction command recorded in EXPERIMENTS.md.
- Timeouts are recorded as timeouts, never as success.
- Test expectations are never edited to make a run pass;
  a wrong expectation is itself recorded in FAILURES.md.

## Cycle 5 — The stopgap's load-bearing detail (done; adversarial review passed, claim strengthened to instance-level identity with Unsafe — see E5 addendum)

### C5-H1: Stale history-dependence flags collapse the stopgap to unsafe sharing
The production stopgap (as modelled) re-propagates
`history_dependent` from all children at every aggregation.
GHI.md section 3 documents the residual risk: a node that
finished aggregating before a child became history-dependent
keeps its stored values. Modelled as `GMode::StaleStopgap`
(flags set only by direct repetition events, never
re-propagated). Prediction: on structured corpora the
failure profile becomes identical to unsafe sharing.
Result (E5): confirmed exactly — GHI family 400 FalseNoMate
(= unsafe), mutations 104 (= unsafe), random corpus decides
1,499/1,500 like unsafe. The re-propagation is not one
detail among many; it is the entire protection.

### C5-H2: SCC conditioning is immune to this risk class by construction
Under `GMode::SccConditioned` the history_dependent flag
plays no role in sharing keys or in the root verdict, so
staleness of the flag cannot affect outcomes. (Stated as a
construction argument, not a separate experiment.)

## Cycle 6 — SCC safety on partially expanded graphs (done, pending adversarial review)

Status (2026-12-02): C6-H1 CONFIRMED decisively, and the
adversarial review verified the mechanism at the event
level (insert-empty → merge → re-hit-empty on all 104 FN
graphs; first-insertion signatures empty in 317/317
candidate instances). C6-H2 survives only qualified
(FAILURES.md F12): necessity holds for the pollution
*cone*, not a single node, and it is not sufficient —
the false disproof must also be consumed on the deciding
path (55 correct-despite-merge graphs). The 4 mutation
graphs where incremental escapes while unsafe fails are
exactly the contrapositive: an added edge pulls the root
(or the critical And) into the merged SCC, so the second
path's signature becomes non-empty and no collision can
occur. No FalseMate in ~26,000 graphs. The naive
incremental variant (`GMode::SccIncremental`: SCCs over the
discovered subgraph, refreshed at each expansion, entries
never invalidated) reproduces the unsafe failure profile
on structured corpora: GHI family 400 FalseNoMate (=
unsafe), mutations 100 (unsafe: 104), random sweep clean.
Mechanism (empty-signature collision across a merge): the
polluted node is first cached under an empty signature
because its SCC has not formed yet — the cycle-closing
edge is discovered only during the polluting descent
itself. After the merge, a genuinely disjoint path to the
same node also computes the empty signature, the stale
entry is hit, and the path-dependent disproof is believed
as history-free. C6-H2 (merge must hit an already-cached
node on a mate path) is the adversarial review's target.

Setting: production search never sees the full graph. A
node's children become visible only at expansion, so SCCs
exist only over the *discovered* subgraph and change as
edges are revealed. A newly discovered edge can merge two
SCCs; a cache entry keyed (v, P ∩ SCC_old(v)) may then be
read in a context where SCC_new(v) is larger and the
signature no longer captures all relevant history.

### C6-H1: Naive incremental SCC conditioning is unsound
If signatures are computed under the current discovered
partition but old entries are kept after merges, the
model will produce FalseNoMate on cyclic corpora where
the complete-graph SccConditioned is exact.
### C6-H2: Merge-on-mate-path is necessary
Every such failure involves an SCC merge that (a) happens
after a node was cached under the smaller partition and
(b) enlarges the SCC of a node on the root's mate path.
Merges elsewhere are harmless.

## Cycle 7 — invalidation strategies (done, pending adversarial review)

Four strategies on the incremental setting, compared in
E7. Result: **certificate-based selective reuse
(`SccIncrCertified`) is the winner** — sound on all
corpora and, on the structured corpora, visits/arena
statistically identical to the complete-graph SCC oracle
(GHI family 10,000/12,800 vs 10,000/12,800; mutations
2,688/3,531 vs 2,672/3,558), because valid proofs survive
merges and only polluted derivations are re-searched.
Full-history caching is sound and complete but pays the
exactness tax on random graphs. Drop-all is sound and
complete but the most expensive everywhere. Per-node
generation counters are sound but decide almost nothing
on structured corpora: version bumps are derivation-
blind, so they invalidate entries whose derivations never
touched the changed region, and the search churns
(64,200 invalidations on the GHI family).

Three implementation lessons, each forced by a measured
failure (see EXPERIMENTS E7):
1. Masked entries must read as a fresh node's (1, 1),
   not (INF, INF): infinitely-hard-both-ways values
   degenerate df-pn thresholds and starve the proving
   branch. (1, 1) is verdict-safe because aggregation
   reaches a decided 0 only through genuinely decided
   children.
2. Masking alone cannot restore completeness: a parent's
   child link freezes the entry's creation-context
   subtree, repetition leaves included. Masked children
   must be re-materialized under the current path (in
   materialize and at the search recursion site) — the
   model's version of "ignore the stale TT entry and
   re-search the node in the current tree".
3. Certification must check key faithfulness, not just
   the value: a derivation containing a repetition leaf
   that targets an ancestor outside the entry's signature
   is not reusable under that key, however correct it was
   on its derivation path. Also, the entry under
   certification is read raw; only other entries are read
   through the mask.

## Cycle 8 — history-signature compression

The SCC signature (path ∩ SCC(v)) is the cache key's
variable part. In a large SCC it can grow to O(|SCC|)
entries per key — a real memory cost at production scale
(long tsume problems induce huge SCCs in the position
graph), and the owner's Cycle 7 directive puts memory
efficiency on equal footing with soundness.

### C8-H1: Entry-point-only signatures are unsound
Keeping only the first SCC member on the path (the entry
point) discards *which* SCC members are blocked as
repetition targets. Prediction: FalseNoMate returns on
structured corpora, because two paths entering through
the same node can block different internal nodes.
### C8-H2: Bounded signatures with full-history fallback are sound but costly where SCCs are large
If |signature| > k, keying by the full path instead is
sound by construction (the fallback key is exact). The
open question is quantitative: fallback frequency and
arena growth on large-SCC corpora vs. unbounded SCC keys.
### C8-H3: Signature length is a first-order cost on large-SCC corpora
Measured mean/max signature length under SccConditioned
will be a substantial fraction of SCC size on giant-SCC
corpora (vs. ~0-2 on the GHI family, whose SCC has 4
nodes) — i.e., compression matters exactly where the
complete-graph scheme is otherwise strongest.

### C8-H4: The exact-solve backstop in certification may be redundant
validate_decided currently requires BOTH agreement with
scc_exact_solve on the discovered graph AND a certifiable
derivation. Hypothesis: the derivation check (closure +
key faithfulness) alone is sufficient, and the exact
solve — the most expensive part — can be dropped.
Falsifiable: a CertifiedNoExact FalseNoMate anywhere.
### C8-H5: Repetition-free entries never need revalidation
An entry whose derivation contains no repetition leaf
(history_dependent == false) rests only on terminal facts
and fully materialized children; adding edges elsewhere
cannot change its decided value. Hypothesis: skipping
such entries in validate_decided is sound and removes
most of the validation work.
### C8-H6: Most expansions cannot change the SCC partition
The partition changes only when a newly revealed edge
closes a cycle. A reachability pre-check (does any new
child reach back to the expanded node in the discovered
graph?) can skip the full Tarjan rebuild with zero
behavior change. Hypothesis: the large majority of
expansions are skippable.

### C8-H7: Differential validation (owner-directed)
Validate only decided entries whose gid lies in a
changed component or whose derivation intersects one.
Safety precondition to document and test: the dependency
relation (entry -> entries its derivation references)
must be complete; a missed dependency is a stale
certificate. Adversarial probe: merges engineered to
touch a derivation indirectly (through a shared child)
must still trigger revalidation of the parent.
### C8-H8: Validation-result reuse (owner-directed)
Memoize certification outcomes and reuse them while
nothing in the entry's derivation cone changed.
Safety precondition: reuse is valid only if every entry
in the cone is unchanged since certification (values,
mask state, component membership). Adversarial probe:
certify, then merge a component inside the cone, then
confirm the stale result is NOT reused.
### Owner's Cycle 8 pass criteria (2026-12-02, provisional)
Zero false verdicts; all Cycles 1-7 counterexamples in
regression tests; per-graph wall time median/P95/P99/max;
memory and cache hit rate measured; time gap vs the
complete-graph oracle within 2x (was ~9x); Unknown rate
not worsened; deliberate key collisions, invalid
certificates, and stale validation reuse induced and
shown to be rejected. Note (owner): ~40k graphs with
zero false verdicts is strong experimental evidence,
not a mathematical soundness proof — keep the two
distinct in all reporting.

## Soundness preconditions per adopted optimization (Cycle 8; stated for future formal verification)

Notation: a "decided" entry claims pn=0 (proof) or dn=0 (disproof). eff(i) is the entry's value as read by others: stored value if valid, else (1,1). A certificate for entry i is a finite derivation tree whose internal nodes are arena entries read via eff (the root read raw), whose leaves are genuine terminals or repetition leaves faithful to (walk, sig(i)).

1. Two-phase validation. PRECONDITION: within one validation pass, mask changes may lag the state they were computed from by one round, PROVIDED (a) every read of another entry goes through eff(), so a not-yet-unmasked stale entry can only be read at its stored (possibly wrong) value by a certification that ALSO re-verifies it structurally in the same pass... precise form: a verdict is only returned by solve_root after a validation pass in which NO mask changed (fixpoint). Under that rule, the final pass's decisions were all computed against exactly the mask state that produces the returned verdict, so the sequential and two-phase outcomes coincide at the fixpoint. Empirically verified; the fixpoint argument is the formal core.
2. hd-gate. PRECONDITION: entry i has hd(i)=false, defined as: the aggregate computation of i's (pn,dn) never consumed a repetition leaf and no deciding child has hd=true. Claim: i's stored value is then independent of the search path, hence of any SCC merge; re-walking its derivation can only re-derive the same value from path-independent parts. (Aggregate sets hd conservatively: any repetition-leaf child, or any hd child, sets it.)
3. Differential validation (flag, not default). PRECONDITION: the dirty set is a SUPERSET of entries whose certification inputs changed since their last validation, and revalidation covers the ancestor closure of dirty (via parents lists, which are append-only and therefore over-approximate). If dirty-tracking misses a mutation path, stale reuse is unsound — this is the claim the Cycle 8 adversarial review attacks directly. Parents lists must never shrink while the arena entry lives.
4. no-exact (flag). PRECONDITION: the derivation walk (finite tree, complete discovery, key faithfulness) alone is a complete certificate checker — i.e., the exact-solve agreement was redundant defense-in-depth. Status: empirically indistinguishable on all corpora; flagged as the least-proven precondition, hence not the default.
5. Canonical merge diff. PRECONDITION: discovered edges only grow, so SCCs only merge; comparing member sets detects exactly the merges. If edges could be REMOVED (production TT eviction), splits become possible and this precondition fails — production integration must re-examine it.

## Cycle 9 (autonomous night run, 2026-12-02) — Req-set DAG certification: full evaluation

Pre-registered BEFORE any dag_certify measurement in this
worktree (branch research/autonomous-c9plus-20261202, base
442c46e). The prototype `dag_certify` landed at HEAD
unmeasured; this cycle subjects it to the three-way
comparison NEXT.md requires. Hold-out discipline: seeds
100000+ (dense, altered parameters) and 200000+ (random
n=20) are validation-only; no cap/constant may be tuned
against them.

### C9-H1: DAG certification is verdict-equivalent to the walk
Claim: with cert_dag on (walk fallback retained for
DAG-negative targets), final verdicts are identical to
walk-only Certified on every corpus graph, and with
no_exact ALSO on (DAG-positive accepted without the exact
gate), zero false verdicts (FN=0, FM=0) vs reference_solve.
Falsification: one verdict divergence walk-vs-DAG (with
exact gate) refutes equivalence; one false verdict in the
no_exact+DAG configuration refutes the stronger claim.
### C9-H2: DAG certification closes the dense wall-clock gap to <=2x of oracle
Claim: on dense n=30 (dev seeds 0..30 and hold-out seeds
100000..100030), cert-best+DAG total wall time is within
2x of the SccConditioned oracle at p95, and validation
walk calls (cert_rec_calls) drop by >=90% vs cert-best.
Falsification: p95 ratio >2x on either seed band, or
cert_rec_calls drop <90%.
### C9-H3: DAG does not worsen completeness
Claim: Unknown count under cert-best+DAG <= Unknown under
cert-best (walk) on every corpus, dev and hold-out.
Falsification: any corpus where DAG adds an Unknown.
### C9-H4 (risk hypothesis): antichain overflow is the binding constraint on dense graphs
Claim: on dense n=30, dag_overflows > 0 and dag_fallback
is a substantial fraction (>25%) of checked entries,
i.e. CAP=16/CROSS_CAP=64 bind before the fixpoint does.
Measured either way; if refuted, the binding constraint
is elsewhere (report what the counters say).
### C9-H5: production-layer audit (carried from NEXT.md)
Claim: production DfpnSolver with the stopgap ON produces
zero false verdicts vs the position oracle on the
prod_audit corpus; the unsafe mode's false verdicts, if
any appear at the shogi layer, are all covered by the
stopgap. Any FALSE-SAFE is report-first (no production
fix in this branch; minimal SFEN recorded).

## Cycle 10 candidates (to be fixed after C9 evidence)
- If H4 holds: raise/restructure caps (set representation:
  bitsets over SCC members; or per-SCC factoring of Req
  sets) and re-measure — tuning on dev corpora only,
  hold-out reported separately.
- If H2 fails for a different reason: extraction-type
  certificates (verify-once DisproofDag) or SCC-amortized
  validation, per the owner's direction change rule.

## Cycle 10 (autonomous, 2026-12-02) — fixpoint recomputation cost

Evidence base (E9 autonomous part 2): with DAG certification
the walk is gone (1,535 calls), but dag_us = 23.0s on dense
dev is the new bottleneck: dag_certify recomputes the full
cone fixpoint from scratch at every validation round, using
full sweeps (up to cone-size+2 passes over all entries).

### C10-H1: Worklist propagation computes the identical least fixpoint at a fraction of the cost
Replace full sweeps with chaotic worklist iteration
(recompute an entry only when a child's Req changed;
parents links inside the cone). Claim: certification
outcomes are IDENTICAL to the sweep version (same
dag_certified / dag_fallback totals per corpus, same
verdicts, zero divergences vs walk), and dag_us on dense
dev falls by >=50%. Falsification: any outcome difference,
or dag_us reduction <50%.
### C10-H2 (conditional): Persistent Req with boundary freezing
Only if C10-H1 leaves dag_us dominant: cache Req per arena
entry across validation rounds; recompute only the dirty
ancestor-closure, freezing cached Req at the boundary.
Soundness precondition (to state as a theorem): an entry
outside the ancestor closure of all changes has its entire
descendant cone unchanged, hence its least-fixpoint Req is
unchanged. Falsification: any verdict/outcome difference
vs the from-scratch version.

### C10-H3: Closing the terminal/discovered coverage gap is safe and raises DAG coverage
Theorem A (THEOREMS.md) identifies the one proven
divergence class: dag_certify's base case requires
discovered(gid) even for TERMINAL entries, while the walk
accepts genuine terminals and faithful repetition leaves
without that check. Claim: skipping the discovered check
for terminal entries only (flag cert_dag_term_open) makes
D match W on this class exactly — dag_certified rises,
verdicts and Unknown counts unchanged, zero divergences,
zero false verdicts on dev corpora; final validation on
the hold-out band plus a FRESH band (seeds 300000+) that
played no part in motivating the change.
Falsification: any divergence or false verdict with the
flag on.

### C10-H2 disposition (2026-12-02, autonomous): DEFERRED with reason (not refuted, not attempted)
Theorem C's precondition machinery (dirty ancestor closure)
already exists, but E8 measured that on dense graphs the
search dirties nearly every decided entry's cone between
validations — the frozen fraction H2 lives on is ~0 exactly
on the corpus class where dag_us matters. Expected value
is therefore low where it counts and nonzero only on
structured corpora whose wall time is already negligible.
Implementing it would also make a second load-bearing use
of dirty-marking completeness. Decision: do not build it
tonight; revisit if a workload appears with sparse merges
between validations (e.g. production searches with rare
SCC merges). The remaining dense dag_us is the cost of
re-deriving large shared cones per round; no cheaper lever
was identified this cycle.
