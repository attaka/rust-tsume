# Cycle 10 design — production df-pn integration study (2026-12-02)

## What transfers from the graph model, and what does not

Transfers (principles, all experimentally supported in Cycles 3-9):
- Selective reuse gated by a certificate beats both blanket
  sharing (unsound under GHI) and blanket refusal (the stopgap's
  completeness cost).
- The certificate that works is a *required-ancestor set*: a
  disproof may be reused at a new occurrence iff every
  history-dependent leaf of its derivation is justified by the
  new occurrence's own history.
- Bottom-up (DAG) evaluation of certificates is asymptotically
  cheaper than re-walking derivations, and a genuineness
  invariant (every recorded set corresponds to a real finite
  derivation) makes partial evaluation sound.

Does NOT transfer directly:
- The graph model has no transposition-table eviction; entries
  live forever and `discovered` is monotone. Production has
  eviction, so "the support node still exists" must be part of
  every certificate check: an evicted support node makes the
  certificate unverifiable, hence unusable (never unsound).
- Production nodes are positions (exact board keys), not graph
  ids; the production solver does not currently retain
  disproof derivations at all.

## Candidate integration (flag-gated, default off)

"Certified disproof sharing" in src/dfpn.rs:
1. When a history-dependent node's disproof (dn = 0) is derived,
   extract its support: the set of exact position keys of the
   path-dependent leaves used by the derivation (the production
   analog of a Req set; extraction mirrors how agy's ProofDag
   extracts mate proofs, on the disproof side — the side agy's
   roadmap also lists as open, DisproofPieces E-3; coordinate
   via Issue #7 before building to avoid duplicate work).
2. Store the support alongside the TT entry. On a later hit at
   a different occurrence, share the disproof only if every
   support key is an ancestor of the current occurrence (or
   equals the node itself) — the production form of
   S subset of sig(target) ∪ {gid(target)}.
3. Eviction or absence of any support key => treat as
   uncertified => fall back to today's stopgap behaviour.

## Staging (each stage independently reviewable)

- Stage 1: derivation extraction + verification-only mode
  (compute and check certificates, never act on them) +
  prod_audit corpus must show zero disagreements with the
  stopgap solver's verdicts.
- Stage 2: act on certificates behind the flag; adversarial
  review by a separate agent (attack: eviction races, support
  computed from a derivation that itself used shared entries,
  hash collisions — position keys are exact, digests are not
  identity).
- Stage 3: independent PR for the owner's decision. No change
  to production defaults in Cycle 10.

## Fair-comparison protocol

Corpora: prod_audit generated positions; z206; a fixed set of
published tsume (incl. one long composition). Metrics, flag
off (stopgap baseline) vs on: wall-clock (median/p95/max),
solved rate at fixed node budget, peak memory, and the only
hard gate — zero false verdicts against exact oracles
wherever an oracle can decide.

## Cost/risk notes

- Derivation retention is the main implementation cost and a
  memory risk on long problems; support sets should be stored
  interned (integer ids), as in the graph model's Req sets.
- If Stage 1 shows support sets are usually empty (most
  disproofs are not actually history-dependent in practice),
  the integration is cheap and the win is mostly recovering
  the stopgap's Unknown cost; prod_audit's hd_unshared counts
  are the first signal.
