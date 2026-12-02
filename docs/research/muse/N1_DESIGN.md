# N1 design — Certified DisproofDag, minimal configuration (single Req set)

Date: 2026-12-02. Branch: research/n1-disproof-dag.
Base: soundness HEAD 305bffe + merge of origin/main 2db02d7
(graph_model / Bounded df-pn+ live in src/shortest.rs on main;
the merge keeps this branch's newer soundness.rs and muse docs).

Status discipline: hypotheses and success criteria are fixed
in this document BEFORE the experiment runs. Anything not
stated here as proven is empirical.

## 0. What is being tested

Current method (AGY graph_model, baseline):
- A disproof (dn = 0) whose derivation depends on repetition
  ancestors carries `rep_deps: Vec<(depth, gid)>`.
- Inside one solve it is shared only when the deps match the
  current path EXACTLY (depth and gid, `rep_deps_match_path`);
  on mismatch the node is detached and re-searched
  (`ghi_repairs` counts these detach events).
- Across solves it is NOT persisted at all: only dep-free
  disproofs enter `GraphSharedBounds` (`record_disproof` is
  called only when `rep_deps.is_empty()`), and the arena is
  discarded when `solve_graph_within` returns.

N1 minimal (this work): extract such a disproof, ONCE, into a
persistent certificate that carries a SINGLE Req set (not an
antichain), verify it with an independent checker, store it
in the bounds table, and reuse it in later solves when the
Req set is contained in the new path's ancestor set.

Antichains are explicitly OUT of scope for this cycle.

## 1. The certificate claim (five separated components)

```rust
pub struct DisproofCert {
    pub gid: usize,          // (a) position identity
    pub horizon: MateLen,    // (b) depth bound of the claim
    pub req: Vec<usize>,     // (c) history condition: ONE set
    pub tree: CertTree,      // the fixed derivation (see §3)
}
```

(a) Position identity: the graph node id `gid`, valid ONLY
    inside the graph bound to the owning `GraphSharedBounds`
    (`GraphIdentity` = full structural copy of kinds /
    children / mate_leaf). A cert must never be consulted for
    a graph that does not match the identity exactly. There
    is no attacker field: in the graph model the attacker is
    fixed by node-kind parity from the root (Or = attacker),
    and the root of every query on this graph has the same
    parity convention. This is a MODEL limitation, recorded:
    the shogi layer would need an explicit attacker/role key
    (as `ExactBoardKey` + attacker in production), and this
    design does not claim to cover it.
(b) Depth bound: the claim is BOUNDED and exact in the
    graph-game semantics: "from `gid`, the attacker cannot
    force reaching a mate_leaf within `dlen` plies", where
    plies are graph edges and `dlen` is the node's certified
    `disproven_len`. `dlen = UNBOUNDED` is the separate,
    stronger claim "cannot force mate at any horizon" and is
    only certifiable when the derivation contains no bounded
    (rem-exhaustion) leaf — see §2. A bounded claim must
    never be read as an unbounded NoMate (AGENTS.md
    invariant 1; Phase S finite/unbounded separation).
(c) History condition: `req` is the set of gids that must be
    ancestors of `gid` on the reusing path for the claim to
    hold. It is derived from the derivation's repetition
    leaves: every repetition leaf whose target lies strictly
    ABOVE the certified node contributes its target gid;
    targets inside the derivation are discharged and do not
    appear. Exactly ONE set is stored: the set belonging to
    the single derivation that was extracted. (The full
    Req_w of C11 theory is the antichain of minimal such
    sets over ALL derivations; storing one set is the
    minimal configuration and loses only completeness.)
(d) Attacker: fixed by the model (see (a)); not a free
    field, not transferable across parity conventions.
(e) Mudaai rule: NOT part of the claim. Graph-model plies
    are strict plies; nominal (mudaai-modulo) length is a
    shogi-layer concept with its own verifiers
    (`verify_line_modulo` etc.) and must not be mixed into
    this certificate. A cert says nothing about nominal
    length.

## 2. Extraction conditions

A cert is extracted from a finished solve's arena for every
node with dn = 0 and non-empty rep_deps, with
req = { gid | (depth, gid) in rep_deps } (depths dropped),
dlen = node.disproven_len — and is admitted to the store
ONLY IF the independent checker (§3) accepts it.
Additional extraction rules:
- If any part of the derivation rests on a bounded
  rem-exhaustion leaf, dlen is finite by construction
  (the solver's disproven_len already reflects that:
  all_unbounded tracking in the dn aggregation). The
  checker re-derives the claim from scratch, so a wrong
  dlen is caught there, not trusted here.
- Root nodes (depth 0) have empty rep_deps by construction
  and never produce certs; they use the existing dep-free
  persistence.
- Extraction is propose-only: the solver's stored values
  are never trusted. This mirrors the production
  discipline of `record_verified_disproof` (isolated
  verification before recording).

## 3. Independent checker (the soundness gate)

REVISED at implementation time (same day, before any
experiment): the checker verifies the FIXED DERIVATION,
not the game claim from scratch. Rationale: (a) C11
theory's addendum — a certificate certifies a fixed
derivation relative to an ancestor set; position truth
follows through the solver's bridge invariant, not
through the checker re-solving the game; (b) the
req-conditioned game is a game on (node, visited-set)
states and is exponential in the worst case, while a
derivation walk is linear in the derivation.

Extraction therefore stores the derivation as a tree
(walk-unrolled from the arena, depth <= |V| because any
repeated gid on the walk becomes a repetition leaf;
extraction is size-capped, overflow drops the cert):

```rust
enum CertTree {
    Bounded,                 // rem exhausted here: "no mate within 0 more plies"
    Empty,                   // graph node has no children: unbounded leaf
    Rep(usize),              // repetition leaf: target gid
    Bound(MateLen),          // dep-free bounds-table leaf with this dlen
    Or { gid, children: Vec<(usize, CertTree)> },  // ALL children
    And { gid, child: Box<(usize, CertTree)> },    // ONE deciding child
}
```

The cert's horizon R is the arena node's `rem` at
extraction (the horizon its derivation actually worked
under); the claim is "no mate within R plies". If the
solver's `disproven_len` is UNBOUNDED and the derivation
contains no Bounded and no finite Bound leaf, the claim
is promoted to horizon = UNBOUNDED; otherwise R stands.
(The solver's finite `disproven_len` bookkeeping is NOT
trusted for the cert claim; R is the conservative form.)

`check_cert_tree(graph, bounds, tree, horizon, req)`:
walks the tree carrying (remaining plies, ancestor gid
set). Internal node: gid's kind must match the variant;
Or children must be EXACTLY the graph's children of gid
(set equality); And child must be one of them; remaining
decreases by 1 per level. Leaves: Bounded requires
remaining == 0 and the node is not mate_leaf; Empty
requires the graph node to have no children; Rep(t)
requires t == the child gid it stands for AND
t ∈ req ∪ ancestors-on-this-walk; Bound(d) requires the
CURRENT bounds table to record a dep-free disproof of
that gid with dlen >= remaining (bounds only strengthen
monotonically, so an admitted Bound leaf stays valid).
Any mismatch rejects the cert.

This checker shares no code with the solver's aggregation
(it reads only the graph, the bounds table's dep-free
ranges, and the stored tree), the same separation as
reference_solve vs GraphDfpn in Cycles 1-9. Positive
control (obligatory): shrinking `req` below the
derivation's true external deps must make the checker
reject (the Rep leaf that needed the dropped member
becomes ungenuine); this is pinned by a regression test.

## 4. Acceptance (reuse) condition — T1 correspondence

A stored cert (gid, horizon, req) may be reused at a creation
site for node `gid` with remaining budget `rem` iff:
  (i)   the bounds table's GraphIdentity matches the graph;
  (ii)  rem <= horizon (the claim covers the needed horizon;
        UNBOUNDED covers every rem);
  (iii) req ⊆ Ancestors, where Ancestors is the set of
        gids on the current search path ABOVE the new node
        (the path at child-creation time, which includes the
        parent chain from the query root).
On acceptance the node is materialized as a terminal
dn = 0 node with disproven_len = dlen and rep_deps
reconstructed in CURRENT path coordinates:
(depth_of_first_occurrence_in_path, gid) for each req gid.
Downstream aggregation therefore sees an ordinary
history-dependent disproof and propagates deps unchanged.

Correspondence to C11 theory: the extracted derivation is
genuine on its formation path, whose ancestor set contains
req. By T1 (monotone reuse, SUFFICIENT), the same
derivation certifies the claim on every path whose
ancestor set is a SUPERSET of req — condition (iii) is
exactly that, with ancestor-gid sets in place of SCC
signatures (in this model the relevant ancestors are the
rep targets themselves, which is the graph_model analogue
of sig: rep targets are precisely the same-SCC ancestors
that can be repeated). Depth positions are NOT part of
the condition: genuineness of a repetition leaf depends
only on the target being an ancestor, never on its depth.
The baseline's exact (depth, gid) match is therefore a
strict special case of (iii).

Relation to T2: T2 states the exact condition relative to
the stored derivation FAMILY (the antichain Req_w^exact).
With a single stored set, condition (iii) is sufficient
but not necessary: another derivation of the same claim
might need a smaller/different req. Missed reuses degrade
to the baseline behaviour (detach / re-search), never to
a wrong verdict. Antichain storage is the documented
extension, to be evaluated only if this minimal form
shows a gain.

## 5. Invalidation

- Graph identity mismatch: the whole store is unreachable
  (existing `matches_graph` guard on every public entry).
- SCC merges: in this model the graph is FIXED (the full
  graph is known; there is no incremental discovery and no
  SCC partition in the acceptance condition — req is a
  plain gid set, partition-independent as in C11 theory's
  addendum). Merges therefore do not arise inside
  graph_model. This is a genuine model/production gap and
  is recorded as such: in the incremental Muse model,
  cert reuse must be re-validated on merge (the Certified
  machinery); nothing here claims otherwise.
- A cert is never mutated after admission. A stronger cert
  for the same gid (smaller req, larger dlen) may replace
  a weaker one; replacement is monotone in the safe
  direction only if the new cert independently passes §3.

## 6. Fallback

Any failed check — identity, horizon, req not contained,
checker rejection at extraction — degrades to EXACTLY the
baseline behaviour: exact-match sharing inside the solve,
detach + re-search on mismatch, dep-free-only persistence.
No code path turns a failed cert check into Unknown at the
root unless the baseline would also return Unknown; no
code path turns it into a verdict.

## 6b. Amendment (2026-12-02, after first measurement, before any
production connection)

First measurement of the cross-solve-only configuration
(examples/n1_eval.rs, ladder workload, 8,995 queries):
FN = FM = 0 everywhere including hold-out (S1 holds), but
cert hits = 9 in total, repairs unchanged (1,503,738 both
modes), visits -0.0%, cert store 3.52M words (S2 and S3
FAIL). Diagnosis, measured not inferred: detach events
(ghi_repairs) happen INSIDE a solve, at the moment a shared
node's deps fail the exact path match; the cross-solve
store is consulted only at fresh node creation, which the
bounds intervals already serve. The acceptance condition
of section 4 is therefore also applied AT THE DETACH
POINT, still within the minimal configuration (single Req
set, same checker, no antichain):

- When a shared dn = 0 node's deps fail the exact match,
  compute its Req set (dep gids). If Req is NOT contained
  in the current path's gid set, fall back to the baseline
  detach + re-search.
- If contained, walk-extract the node's derivation, verify
  it with the section-3 checker under (gid, horizon = the
  node's rem, Req), and on success materialize a terminal
  cert node in current path coordinates (counted as a
  conversion, NOT as a repair) and admit the cert to the
  store. On any failure: baseline detach + re-search.
- Stale (depth, gid) coordinates are never propagated:
  the converted node's rep_deps are rebuilt from current
  path positions, and the shared original node is left
  untouched. (Rewriting the shared node's deps in place
  would corrupt the other context and can drop genuinely
  external deps during upward propagation — an unsound
  laundering channel; explicitly not done.)
- Admission becomes demand-driven: harvest admits only
  certs for gids that suffered a detach or a conversion
  during the solve (the store exists to prevent detaches;
  indiscriminate harvest stored 51,160 certs / 3.52M words
  for 9 hits).

The success criteria S1-S3 below are unchanged and are
re-measured on the same workload after this amendment.

## 6c. Success criteria v2 (fixed 2026-12-02, before the split /
cost measurement below was run)

Owner instructions (2026-12-02): (i) measure intra-search reuse
(detach-point conversions and hits on certificates admitted
during the SAME solve) separately from inter-search reuse (hits
on certificates admitted by EARLIER solves); (ii) do not judge
by hit counts — compare the TOTAL certificate cost (generation
walks, verification walks, retained store words, lookup scans)
against the search cost saved, and judge on net balance;
(iii) if criteria are redefined, fix them here before seeing
the new measurement.

Disclosure of prior knowledge at fixation time: the aggregate
configuration-2 totals (repairs +36.8%, visits -0.4%, wall time
regression on dense corpora, FN = FM = 0) were already known.
The intra/inter split and the per-phase cost counters defined
below had NOT been measured. Criteria:

- S4 (net benefit, primary): over the full ladder workload,
  median-of-3 wall time with certificates enabled must be
  <= baseline wall time, AND total visits must not increase.
  Per-corpus results are reported regardless of the total.
- S5 (cost accounting): extraction-walk nodes, checker-walk
  nodes, find_cert calls and scanned entries, and retained
  cert words must all be reported next to visits/repairs
  saved, per corpus. A configuration whose gross savings are
  positive but whose S4 net is negative is judged a LOSS.
- The S1 soundness criterion is unchanged and remains a
  hard gate. S2/S3 are retained as secondary diagnostics.

## 7. Experiment and success criteria (fixed in advance)

Workload (same for baseline and N1): on each corpus graph,
a ladder of bounded queries sharing ONE GraphSharedBounds:
depths {3,5,8,13,21,34,55} capped at 2n+2, roots {0} plus
up to 3 additional roots, budget 50,000 per query — the
minimize/multi-query pattern in which persistence matters.
Metrics per corpus: FalseNoMate / FalseMate against the
independent reference (mate_within / reference_solve),
Unknown count, total visits, ghi_repairs (detach count),
cert hits, wall time, cert store size (certs × (1 + |req|)
words as the memory proxy).

Corpora: GHI counterexample + edge mutations, gen_ghi_biased
(pads 0..=3), random shogi-like n=14, dense n=30 — and a
hold-out band (random n=14/n=20, seeds 700_000+, and dense
n=30 seeds 700_000+) never used during development.

SUCCESS (all required):
  S1. FalseNoMate = 0 and FalseMate = 0 on every corpus
      including hold-out. (One false verdict rejects the
      method outright; cause recorded, no patching around.)
  S2. Detach count (ghi_repairs) OR total visits falls by
      >= 10% vs baseline on the aggregate ladder workload.
  S3. Memory: cert store words <= 10% of the baseline
      bounds-table + arena words on the same workload, or
      the S2 gain is >= 30% (gain must dominate memory).
FAILURE is recorded as failure with numbers; the production
connection experiment (BoundedDfpn / z206) is attempted
ONLY IF S1-S3 all hold.
