# TT Soundness Fix — Design (Phase T PR #12 TT engine)

Date: 2026-12-02. Branch: `fix/tt-soundness` (base `0ec5ff7`, Phase T).
Scope: soundness only. No performance work is mixed into this branch.

## 0. Problems being fixed (from PHASE_T_EVAL.md §3, read-only review)

- P-A: `DfpnSolver::solve_inner_tt` returns `TtVerdict::NoMate` directly as a
  user-facing `DfpnResult::NoMate` with no verification safety net, while the
  Mate side is gated by ProofDag extraction + independent DAG verification.
  The disproof direction additionally rides on hand-dominance transfers whose
  soundness is conditional (AGENTS.md Theorem 2 GHI caveat).
- P-B: `TtSolver::solve` (standalone public API) returns `TtVerdict::Mate`
  derived from TT `pn == 0` entries, including proof-direction dominance
  transfers with no proof tree. A direct consumer receives an unverified
  definite verdict.
- P-C: History dependence (`hd`) is not recorded on non-terminal (`Exact`)
  TT entries. An `Exact` entry aggregates child values that may include
  repetition leaves (`dn = 0, hd = true`); on a later hit from a different
  path the aggregate is reused with `hd = false`. Terminal entries are only
  stored from hd-free aggregations, but that is a store-time invariant, not
  a record, and the `Exact` channel bypasses it entirely.
- P-D: `TtTable` is a public type. Nothing prevents a future bounded search
  (`BoundedDfpn`, which has a completely different node semantics: remaining
  plies) from sharing a table with the unbounded TT engine, which would be
  structurally unsound (no depth/bound dimension in TT keys).

## 1. Invariants the fix establishes

- INV-1 (verified boundary): A definite verdict (`Mate` / `NoMate`) may only
  cross the `TtSolver` / `DfpnSolver` public boundary together with a
  certificate that an independent verifier has accepted:
  - Mate: a `ProofDag` accepted by `check_proof_dag_for_controlled` and
    `verify_proof_dag_covering` (existing verifiers, replay-based).
  - NoMate: a `DisproofCertificate` (defender strategy) accepted by
    `verify_disproof_certificate` (new, replay-based, TT-independent).
  Anything that cannot be certified is downgraded to `Unknown`.
- INV-2 (disproof certificate semantics): A `DisproofCertificate` is a
  positional defender strategy: a set of positions closed under
  (a) every legal checking move at attacker (OR) nodes, and
  (b) one chosen legal evasion at defender (AND) nodes.
  Verification replays real `Board` transitions only; it uses no TT content,
  no hash equality as identity (keys are `ExactBoardKey`, boards are
  reconstructed by replay and re-keyed), and no hand dominance. Cycles are
  permitted (coinductive): under the engine model (repetition = attacker
  failure) an infinite avoidance line is a valid disproof. A checkmated AND
  position can never appear in a valid certificate (it has no legal evasion
  to record), and an OR position with no checking moves is a valid leaf.
  Soundness argument: following the recorded choices, every attacker check
  stays inside the certificate forever or reaches a checkless OR leaf, so
  the defender is never mated. This is the standard memoryless safety
  strategy argument; memoryless strategies suffice for safety games on
  finite graphs.
- INV-3 (hd downgrade): A disproof whose history dependence cannot be
  excluded is `Unknown`, never `NoMate`. Two layers:
  (a) internal: root verdict already requires `dn == 0 && !hd`; `Exact`
  entries now record hd taint (INV-4) so path-tainted aggregates cannot
  silently clear the root's `hd` flag.
  (b) boundary: certificate extraction re-derives the strategy from the
  root along actual play. A disproof that only holds because an ancestor
  on the search path was treated as a repetition leaf cannot be extracted
  as a root-relative positional strategy and fails certification, hence
  downgrades to `Unknown`.
- INV-4 (Exact hd taint): `TtEntry` meta gains an `META_HD` bit. It is set
  only on non-terminal entries whose aggregated `(pn, dn)` involved an
  `hd = true` child. A hit on a tainted `Exact` entry initialises the child
  with `hd = true` (conservative direction). Terminal entries are always
  stored with the bit clear; that they are only produced by hd-free
  aggregations remains a store-time invariant of `search_inner`
  (see §3, unproven items).
- INV-5 (TT isolation): `TtTable` becomes a private type of
  `crate::tt_dfpn`. No other module can name it, so `BoundedDfpn`
  (`src/shortest.rs`) cannot hold or share one; `TtSolver` is the sole
  owner. This is a type-level (visibility) prohibition, not a convention.
- INV-6 (typed verdicts): Raw search outcome is `TtRawVerdict` (returned by
  `TtSolver::solve`, documented as unverified research output). Verified
  outcome is `TtVerifiedVerdict` (returned by `TtSolver::solve_verified`),
  whose `Mate` / `NoMate` variants carry the accepted certificate.
  `DfpnSolver::solve_inner_tt` uses only the verified path and re-runs the
  independent verifiers itself before producing `DfpnResult`.

## 2. Changes

### `src/tt_dfpn.rs`
1. Rename `TtVerdict` → `TtRawVerdict`; `TtSearchStats.verdict` follows.
   Doc: raw verdicts are unverified and must not be presented as definite.
2. `META_HD` bit in `TtEntry` meta; `store()` takes an `hd: bool`
   parameter (private method; all internal call sites updated: terminal
   stores pass `false`, the threshold store passes the aggregation's
   `loop_hd || any_child_hd`). `LookupHit::Exact` gains `hd: bool`;
   `init_child` propagates it into `ChildState.hd`.
3. `DisproofCertificate` + `TtSolver::extract_disproof_certificate`
   (TT-guided strategy extraction; TT used only for move ordering) +
   free function `verify_disproof_certificate(board, cert, attacker, ctl)`
   (TT-independent replay verification).
4. `TtSolver::solve_verified(board, ctl) -> Result<TtVerifiedStats, StopReason>`:
   runs the raw search, then
   - Mate → `extract_proof_dag` + `check_proof_dag_for_controlled` +
     `verify_proof_dag_covering`; success carries the DAG.
   - NoMate → `extract_disproof_certificate` +
     `verify_disproof_certificate`; success carries the certificate.
   - Any failure / abort → `Unknown` (no certificate).
5. `TtTable` loses `pub` (type and inherent impl become module-private).

### `src/dfpn.rs`
6. `solve_inner_tt` uses `solve_verified`. Mate arm consumes the carried
   DAG (existing covering/PV checks and ProofPieces registration kept).
   NoMate arm re-verifies the certificate with
   `verify_disproof_certificate` before returning `DfpnResult::NoMate`;
   failure → `Unknown`.

### Tests
7. `tests/tt_dfpn_tests.rs`: rename to `TtRawVerdict`.
8. New `tests/tt_soundness_fix_tests.rs`: adversarial oracle-parity suite
   over the verified API (tiny TT / forced eviction, dominance on/off,
   delayed interpositions on/off, cycles and repetition-prone positions,
   captures, double king, hand-lattice positions), plus in-module unit
   tests for the `META_HD` record/propagation.

## 3. What is NOT proven (must not be overstated)

- The fix proves nothing about the TT search internally. The internal claim
  "terminal entries are only stored from hd-free aggregations" and the
  correctness of the hand-dominance generalisations (`atk_cap` / `def_need`
  upward generalisation, `def_cap` at mated leaves) remain engineering
  invariants backed by differential tests, not by proof. The boundary
  certificates are the soundness guarantee offered to consumers: a wrong
  internal verdict can cause a downgrade to `Unknown` or wasted work, but
  cannot cross the boundary as a definite verdict unless the independent
  replay verifier is itself wrong.
- `verify_disproof_certificate` is new code; its soundness rests on the
  safety-strategy argument in INV-2 plus differential testing against
  `oracle_solve`. It is not formally verified.
- Extraction completeness is not guaranteed: a genuinely `NoMate` position
  may fail extraction (guidance limits, budget) and downgrade to
  `Unknown`. That is the intended conservative direction.
- The reprove path in `extract_proof_dag` suppresses disproof stores but
  not proof stores while `reprove_avoid` is active. Analysis: the avoid set
  only ever injects `(pn = INF, dn = 0, hd = true)` children, which cannot
  fabricate `pn == 0` at an OR node (min) nor complete an AND node
  (pn sum), so proof stores during reprove are not tainted by the avoid
  set. This is an argument, not a proof; it is flagged for the adversarial
  review and for an instrumentation test.

## 4. Backward compatibility

- `TtVerdict` renamed: in-repo callers (`dfpn.rs`, tests) updated. The TT
  engine is behind `set_use_tt_engine` (default off); default solver
  behaviour is unchanged.
- `TtSolver::solve` keeps its signature shape (stats struct) but the
  verdict type changes; `solve_verified` is additive.
