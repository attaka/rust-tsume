# C11-5 design: certification-failure-driven adaptive sharing

Status: design (2026-12-02, owner-directed after the
C11-1 adversarial review was accepted). Implementation
starts after E18 is recorded. This document states the
hypothesis, success criteria, and early-stop conditions
up front, per the repository's experiment discipline.

## Problem

E19 (independent adversarial review) refuted the
completeness claim for signature-inclusion reuse
(`incl_dec`): three shrunk graphs (13/10/8 nodes,
encodings pinned in
`tests/cycle11_review_regression.rs`) are decided
NoMate by exact-match sharing but return Unknown under
`incl_dec` at budget 50,000. The loss is
disproof-direction only; no false verdict was ever
observed. Soundness is not the issue — the mechanism
below wastes the budget re-deriving the same failure.

## Causal chain (to be traced step-by-step per case)

1. A decided entry E is materialized under a new path
   π whose signature strictly contains sig(E)
   (inclusion hit, T1-licensed).
2. E's derivation contains repetition leaves whose
   targets lie in sig(E). Those targets are ancestors
   of E's original path, not necessarily ancestors of
   the current walk, nor members of the signature of
   the ancestor X now being certified.
3. Certification of X descends into E's subtree; a
   leaf target t ∉ sig(X) ∪ walk ∪ derivation-internal
   ancestors makes X's certification fail.
4. X is masked (invalidated). Search continues; X is
   later re-materialized as a fresh entry (existing
   masked-entry replacement) and re-expands.
5. Re-expansion materializes E again (same inclusion
   hit — nothing remembers the failure), and the same
   certification failure repeats until the budget is
   exhausted. Root never decides → Unknown.

Step 5 is the crux: the existing machinery has no
failure memory, so a deterministic failure is paid for
repeatedly. The trace work item records this chain
concretely for the three reproducers (which entry
failed, which leaf target, which child link, at which
validation round), using a trace flag in the certifier.

## Why existing mechanisms do not solve it

- Masking alone: handles staleness, not repetition —
  the re-derivation re-links the same entry (step 5).
- Exact-match-only sharing: avoids the failure but
  loses the seed17 class entirely (Unknown at 50k,
  arena 1,012,355 vs incl_dec's decision in 6,758
  visits / arena 48,175).
- hd_gate / differential check / sig_bound / local_scc:
  the reviewer verified the loss reproduces under all
  of them; none records failure conditions.
- Exact-solve backstop: never fires here — the root
  stays undecided because an internal ancestor keeps
  failing; the reviewer's no_exact arm produced an
  identical Unknown signature.

## Variants to compare (owner directive, 2026-12-02)

The ban mechanism is NOT assumed superior. Four
treatments of a certification failure are compared
head-to-head, plus the two existing schemes:

- V0 exact-match (baseline A) and V1 incl_dec
  (existing B): reference points.
- V2 permanent bans: a recorded ban never expires.
- V3 expiring bans: a ban is invalidated when the
  banned entry's derivation is updated (child-link
  rewrite or re-expansion of the entry), tracked with
  the same struct_version discipline as the Req
  store.
- V4 minimal bans: the ban records only the single
  missing ancestor target t and the failing ancestor
  context signature, the narrowest condition that
  reproduces the failure.
- V5 simple fallback: on the FIRST certification
  failure attributable to an inclusion-linked entry,
  disable inclusion reuse for the rest of the solve
  (exact-match only thereafter). No ban table at all.

Decision question, stated in advance: if V5 matches
V2–V4 on the reproducers, seed17, and the corpora,
the ban machinery is unjustified and V5 (or plain
incl_dec with its documented caveat) is the answer.
Complexity must earn its place.

## Development / evaluation split (owner directive)

The three known reproducers are the DEVELOPMENT set:
design and debugging may use them freely. Evaluation
uses a separately generated set of UNKNOWN
counterexamples: fresh random graphs (seeds disjoint
from all development corpora) on which exact-match
decides and incl_dec returns Unknown, mined by a
dedicated hunt and frozen before the comparison
runs. No tuning on the evaluation set; results on it
are reported separately from the development set.

## Integration awareness (owner directive)

Results are shared with the integrated research
branch. Design choices should keep the connection
points in view: agy's ProofDag / SharedBounds
(certificate-carrying entries are the natural home
for ban conditions), Codex's Adaptive Estimation /
Frontier Witness (failure-driven adaptation is the
same pattern in the estimation layer). No cross-line
code changes in this cycle; the deliverable is the
measured comparison plus a short note on how the
winning treatment would map onto those structures.

## After C11-5 (owner directive)

Before extending the abstract-graph research
further, examine a MINIMAL configuration that
applies the results to z206's depth-limited search.
The final evaluation criterion is not cycle count:
it is real-shogi solving ability with soundness
maintained.

## Proposed mechanism (adaptive sharing)

Keep inclusion reuse. Add failure memory to the
certification loop:

1. **Blame assignment.** When certification of X fails,
   the certifier identifies the failing leaf target t
   and the direct child link X→E through which the
   failing leaf is reachable. (Walk certifier: the
   recursion path gives this directly. DAG certifier:
   the failing Req computation identifies the child
   whose antichain cannot satisfy the discharge.)
2. **Ban record.** Record a ban: entry key (gid,
   sig(E)) requires ancestor t. Stored as
   `bans[(gid, sig)] ∋ t`, meaning: do not link this
   entry into a context whose ancestor set does not
   contain t (unless the link's own certification
   context supplies t, which the materialize-time
   check approximates by the new path's gid set).
3. **Ban-checked materialize.** On an exact or
   inclusion hit for entry E under path π: if any
   banned t for E's key is missing from set(π),
   reject the hit and materialize a fresh,
   history-specific entry instead (counted as an
   adaptive reject). The fresh entry expands in the
   current context, so its repetition leaves are
   faithful to π.
4. **Unlinking, realized.** The masked ancestor X is
   re-materialized through the existing replacement
   path; its re-expansion now hits the ban and links
   the fresh copy instead of E. The "unlink" is
   therefore ban + re-materialization, not a new
   pointer-surgery path — the difference from the
   existing re-materialize is exactly the failure
   memory in step 2–3, which the current code lacks.

Soundness posture: bans only ever REMOVE sharing
(fall back to fresh entries, the baseline behaviour).
They cannot create a verdict; certification still
gates every verdict. The risk is completeness-neutral
or positive by construction of the fallback, but that
is a claim to be tested, not assumed: an over-broad
ban could in principle reject useful links and cost
decisions elsewhere (measured on the corpora).

## Hypotheses

- C11-5-H1: with bans enabled, all three reproducers
  decide NoMate at budget 50,000 (baseline parity),
  while seed17 still decides within ~2× incl_dec's
  6,758 visits.
- C11-5-H2: on GHI/mutations/random/dense corpora,
  adaptive sharing has FN=FM=0 and Unknown counts no
  worse than exact-match baseline A on any corpus
  (incl_dec's two-sided Unknown movement is absorbed).
- C11-5-H3: bans stay small (records per graph in the
  tens, not thousands) — the failure is specific, not
  diffuse.

## Success criteria

H1 and H2 hold under the same conditions as E18
(budget 50k; dense at 20k), with metrics: FN, FM,
Unknown, visits, re-search count (re-materializations
after masking + adaptive rejects), wall time, and
process-isolated RSS on seed17 for the three schemes
A (exact), B (incl_dec), C (adaptive).

## Early-stop conditions

- If blame assignment cannot be made precise in the
  DAG certifier after two attempts, ship the
  walk-certifier version only and record the gap.
- If H3 fails (ban explosion), stop and reconsider
  the ban key granularity before tuning caps.
- If H1 fails on any reproducer, trace that case
  again before adding mechanism — no stacking of
  heuristics on an unexplained failure.

## Explicitly not claimed

Recovering decisions inside a finite budget is an
experimental property. It is not a completeness proof:
the mathematical question (does adaptive sharing
decide every graph the exact-match solver decides,
given unbounded budget?) stays open and is recorded
as such. The Lean track extends separately, from
fixed-derivation monotonicity toward certified search
with unlink/re-search; the discharge step (reqAt) is
the next formal item.
