# Cycle 9-1: Antigravity ProofDag vs Muse certificate scheme (2026-12-02)

Sources read: src/proof.rs (ProofDag, checkers), src/proofpieces.rs
(ProofPieces), src/dfpn.rs integration notes in AGENTS.md section 5.3,
src/soundness.rs (this branch's graph model).

## The two objects

- agy ProofDag: an EXTRACTED, immutable certificate for strict mate.
  Nodes are `Mated | Attack{mv, child} | Defend{replies}` in an arena
  addressed by `ProofId(u32)`. A node stores NO position; positions are
  reconstructed by replaying moves from the root board at check time.
- Claude Certified: a LIVE search cache. The "certificate" is implicit:
  decided (pn=0 / dn=0) arena entries whose derivations are re-walked
  after every SCC merge. Nothing is extracted; validity is a property
  of the cache state, re-established repeatedly.

## Axis-by-axis

Node identity and sharing conditions.
- ProofDag: check state = (ProofId, ExactBoardKey) where ExactBoardKey
  is the full position (81 squares, both hands, turn). A shared ProofId
  reached by different move sequences is re-checked per distinct exact
  position; the checker memoizes on that pair.
- Certified: cache identity = (gid, signature), signature = search path
  intersected with the node's SCC. Identity is history-relative: the
  same graph node under different histories is a different entry.

History-dependence representation.
- ProofDag: NONE inside the certificate. Every leaf is a real mated
  position verified by move generation; the DAG is finite and acyclic,
  so (per proofpieces.rs) "reuse has no GHI exposure". History
  dependence exists only in the search that PRODUCED the DAG; the
  dfpn extractor does not skip history_dependent roots because the
  extracted object is independently validated.
- Certified: history dependence is the central object. Repetition
  leaves ASSERT an ancestor claim ("this graph node occurred on the
  path"), and certification checks the assertion against the walk and
  the entry's signature. This construct has no analogue in ProofDag.

Transitive dependencies.
- ProofDag: Defend nodes must enumerate ALL legal replies (the checker
  compares against legal_moves exactly, duplicates rejected), so
  completeness is local and exact at every node.
- Certified: completeness of a derivation is structural (all deciding
  children present in the discovered graph); undiscovered children
  fail certification.

Invalidation conditions.
- ProofDag: none. Certificates are immutable; reuse (ProofPieces)
  re-verifies on the CURRENT board via verify_proof_dag_covering and
  additionally requires hand dominance (attacker covers atk_used,
  defender at most def_hand) under an exact BoardRoleKey.
- Certified: SCC merges invalidate; entries are revalidated or masked.
  Invalidation exists because the certified object is a mutable cache,
  not an extracted certificate.

Cycle exclusion.
- Both: a `visiting` set during checking; extract_subgraph returns
  None on cycles. A cyclic object is never a valid proof in either.

Hash-collision safety.
- ProofDag: ExactBoardKey/BoardRoleKey hash ONLY a digest (board
  Zobrist / role digest) but Eq compares every field exactly, so a
  collision costs bucket time, never correctness. The strict checker
  never treats hash equality as position identity: it applies moves
  to real boards.
- Certified: the shared-cache key is (gid, Vec<usize>) compared
  exactly; no fixed-size signature hash exists in adopted code.
  (The reverted Cycle 8 memo initially keyed by Vec, then by interned
  id — interning is exact too.) Same safety posture.

## The sharpest contrast (why agy's memo works and Cycle 8's did not)

Agy's checker memoizes (ProofId, ExactBoardKey) -> bool SOUNDLY
because the checked property — "this sub-DAG proves mate from this
exact position" — is a pure function of the key. The Cycle 8 memo
failed (F16) because the graph model's checked property is NOT a pure
function of (entry, signature): repetition leaves make it depend on
the walk (the derivation path above the subtree). The Req-set DAG
design (NEXT.md) is exactly the transformation that pushes the
context INTO the value — required-ancestor sets instead of a walk —
which would make the graph model's certificates context-free in the
same sense, and is the precondition for bottom-up evaluation and
sound memoization.

## Non-duplication / non-integration notes (per owner directive)

- Do NOT re-implement ProofDag for mate: it exists, is verified, and
  is integrated with the production solver.
- The open space is the DISPROOF side: ProofDag certifies mate only;
  disproof certificates / DisproofPieces are listed as future work
  (Phase C-2 / E-3) on agy's side too. The graph model's dn=0
  certification with history conditions is the complementary piece,
  and the Req-set formulation is a candidate design for it — to be
  proposed, not unilaterally merged.
- Structural similarity alone is not a reason to unify the code: the
  objects differ (extracted immutable proof vs live cache validity),
  and the graph model has no positions or move generation.

## What Cycle 9 borrows, concretely

1. Bottom-up, context-free evaluation as the design target (Req sets).
2. Exact keys with digest-only hashing as the collision posture.
3. The extraction lesson for Cycle 10: certify an EXTRACTED object
   once, instead of re-validating a live cache after every merge.
