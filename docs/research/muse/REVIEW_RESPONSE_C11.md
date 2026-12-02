# Response to the independent review of 9b1a3c9f (Cycle 11)

Reviewer findings P1–P5, dispositions, and the agreed
formalization sequence. Experimental results, code changes,
and open items are kept separate, per the standing rule
that "zero false verdicts in experiments" is not a
soundness proof.

## P1 — refresh_req_store stored Req on non-convergence (CONFIRMED, FIXED)

The reviewer is right: the sweep loop ran at most 100
iterations and the store was written unconditionally,
contradicting the function's own comment. Fixed:
a `converged` flag is now tracked; on non-convergence
the whole store is cleared, `req_certs_stored` /
`req_sets_stored` are zeroed, and the event is counted
in `req_store_nonconverged`. A test-only sweep-cap
override (`set_req_sweep_cap_override`, `Some(0)` =
zero sweeps) forces the path deterministically.
Regression: `p1_forced_nonconvergence_stores_nothing_and_stays_sound`
and `p1_normal_refresh_converges_and_stays_sound` in
`tests/cycle11_review_regression.rs`.

Note on the invariant: intermediate antichains during
the sweep are always genuine derivations (the same
genuineness invariant as dag_certify), so the old
behaviour was acceptance-safe in the direction that
matters; the fix restores the documented conservative
contract rather than patching an observed false
verdict. No false verdict was observed from this bug.

## P2 — Req store staleness (AUDITED, GUARDED)

Invalidation conditions for a persisted Req entry,
enumerated against the code:

1. Child-link rewrite of the entry itself or of any
   entry in its derivation cone (re-materialization in
   `search`): bumps `struct_version`.
2. SCC merge (`on_merge`): bumps `struct_version`.
3. Masking / decertification changes
   (`validate_decided` failures): bump `invalidations`.
4. Direction flip of the entry (pn-decided becomes
   dn-decided or undecided): guarded by construction —
   lookups re-check the candidate's CURRENT decidedness
   and read only the CURRENT direction's set list; a
   direction that was undecided at refresh time has an
   empty stored list (non-terminal case).
5. Expansion of a previously unexpanded cone entry:
   contributes nothing to stored sets (undecided
   entries have empty antichains), so stored sets stay
   genuine; the effect is missed hits only.
6. Value changes without structural change: Req sets
   depend on links and decidedness patterns, not on
   numeric pn/dn, so they are unaffected.

Guards implemented:
- The store records the `(struct_version,
  invalidations)` snapshot at refresh; the Req arm of
  `incl_lookup` skips the store entirely when the
  snapshot is stale (counted in `req_stale_skips`)
  until the next refresh (which happens at the end of
  every `validate_decided`).
- Composition guard: Req-arm hits are NEVER
  trust-marked (`incl_via_req`). Before this fix, the
  combination req-reuse + trust + naive produced zero
  false verdicts on GHI/mutations/random corpora while
  firing the trust shortcut thousands of times
  (2000 / 650 / 4654) — heavily exercised, unrefuted,
  but unsafe by construction: it removes both
  independent checks (walk certification and epoch
  freshness) from a value whose justification lives in
  a mutable store. Regression:
  `p2_req_hits_are_never_trust_marked` asserts
  trust_fires == 0 while req_checks > 0 over the GHI
  family.

Residual honesty: verdict soundness never depended on
the store — every verdict is certified against current
links at verdict time. Staleness of the store can cost
completeness/performance, and (without the composition
guard) could have fed the trust shortcut. Both
channels are now closed or counted.

## P3 — intentionally unsound arms in the public API (FIXED)

`set_cert_incl_trust`, `set_cert_incl_trust_naive`,
`set_cert_incl_blind`, `set_cert_incl_blind_always`,
and `set_cert_incl_reuse_rev` are now behind the
`research-unsound` Cargo feature. The harnesses that
use them (`trust_eval`, `blind_eval`, `incl_eval`,
`rev11_hunt`) carry `required-features` in Cargo.toml.
Default builds cannot reach these modes through the
public API. The sound arms (subset inclusion,
decided-only, Req reuse) remain available, default off.

## P4 — is_subset precondition vs share_key (CONFIRMED, FIXED)

Confirmed and slightly broader than reported: besides
FullHistory's raw path key, the bounded-signature
fallback (C8-H2) also returns the raw unsorted path
inside the incremental modes. Analysis: with unsorted
input `is_subset` yields false negatives only (every
element it matches is genuinely present), so verdicts
stayed sound; reuse detection silently degraded.
Fixed by separation of concerns: the exact sharing key
keeps its raw form; the inclusion machinery and the
keyed index now use `norm_sig` (sorted, deduplicated).
Regression: `p4_full_history_inclusion_stays_sound`,
`p4_bounded_signature_fallback_stays_sound`.

## P5 — measurement improvements (IN PROGRESS)

- Certificate counts in `antichain_eval` are now
  SUMMED over graphs (each graph contributes its final
  store size); the previous max hid aggregate load.
- The Req arm has its own timer (`req_us`), reported
  alongside `incl_us`; stale-store skips and
  non-converged refreshes are reported per corpus.
- Clone load: `incl_lookup` clones the per-gid keyed
  list on every call and the Req arm clones the stored
  antichains per candidate — this is the C12 target,
  now measurable via req_checks / req_us.
- seed17 per-scheme RSS (process-isolated VmHWM):
  TBD — filled by the E18 re-run.

## Formalization sequence (agreed order)

1. Antichain minimization preserves acceptance.
2. Discharge soundness.
3. Proof/Disproof separation by types.
4. Capped fixpoint soundness.
5. Fixed-derivation vs mutable-arena correspondence
   (the bridge the reviewer identifies as the crux).
6. Soundness against the game-graph semantics.

Layer 1 (C11Monotonicity.lean) covers the abstract
monotone reuse step for FIXED derivations only.
Nothing in this response upgrades that to a solver
soundness claim.

## Branch state

The reviewer noted the branch is ahead/behind main.
Verified 2026-12-02: main head is now 2db02d77
(PR #10, Phase S shortest-mate, merged on top of the
PR #8 merge 5cb8e4e). This branch diverged at
442c46e and touches src/soundness.rs, Cargo.toml,
examples/, tests/, and docs/research/muse/ — the
Phase S line worked mainly in dfpn/proof code, so
conflict risk at integration looks confined to
Cargo.toml. Integration is a separate, later step:
rebase/merge onto the then-current main, full
regression, hold-out validation, and adversarial
review before any PR — main is never merged
directly.

---

## Closure addendum (2026-12-02, branch research/c11-closure-e18-c115)

Independent re-review of P1–P5 by a fresh-context
reviewer (full record:
`~/workspace/shogi/c11-closure-data/P1P5_REVIEW.md`).
Verdicts: P1 CONFORMING, P2 PARTIAL, P3 PARTIAL,
P4 CONFORMING, P5 PARTIAL. Corrections to the text
above:

- P1: the regression test is named
  `p1_normal_refresh_converges_and_stores` (not
  `..._and_stays_sound`), and the sweep-cap override
  API is `set_req_sweep_cap_override(0)` (the `Some(0)`
  phrasing describes the internal field). Behaviour
  itself conforms.
- P2: "Both channels are now closed or counted" is
  retracted as overstated. The snapshot guard covers
  SCC merges, search-phase re-materialization, and
  decertification. Four arena-writing paths inside the
  search phase between refresh and the next validation
  bump neither counter and are NOT captured:
  (a) expand's child-link creation and terminal
  conversion when no SCC merge follows, (b) aggregate
  decidedness flips, (c) search's direct repetition
  writes (undecided → dn-decided), (d) materialize's
  masked-entry replacement via expand (the search path
  bumps struct_version; this one does not). Conditions
  5 and 6 above do not cover (a)–(c). No false verdict
  through these windows was found — final certification
  against current links remains the backstop — so the
  exposure is completeness/performance and trust
  composition, not observed unsoundness. Additionally:
  the stale guard has no regression test
  (`req_stale_skips` is asserted nowhere), and the
  trust guard prevents NEW marks on Req hits only —
  a pre-existing mark on the same entry is not cleared,
  and the `blind_always` positive-control path ignores
  `incl_via_req` (both inside `research-unsound` scope).
- P3: `examples/rev11_hunt.rs` was missing from the
  branch (f67d190 added only its Cargo.toml entry), so
  a clean checkout of HEAD did not build. The file is
  committed on this closure branch; P3 is complete
  only with that commit.
- P4: conforming in code. Caveat: the two regression
  tests assert soundness only and would pass even with
  the `norm_sig` separation removed (the failure mode
  is false negatives only); firing-count assertions
  are added on this closure branch to pin the fix.
- P5: seed17 per-scheme RSS — see the E18 completion
  note in `C11_CLOSURE.md` (integration-research
  folder). D completed (VmHWM 683,304 kB, budget
  exhausted, Unknown); B and E did not finish within
  their caps (walk-certifier cliff / Req growth) and
  are recorded as timeouts, not numbers.
