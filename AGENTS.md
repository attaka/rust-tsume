# AGENTS.md — rust-tsume Research & Engineering Knowledge Base

This file preserves architectural invariants, mathematical proofs, known pitfalls, and roadmap state across sessions.

---

## 1. Non-Negotiable Invariants

1. **Three-Valued Soundness (`Mate` / `NoMate` / `Unknown`)**
   - `Unknown` means *unproven* (node budget, memory budget, deadline, external cancellation, or GHI uncertainty). It must **never** be returned as `NoMate` (`checkmate nomate`).
   - `NoMate` is only valid as an unbounded refutation proof. Depth-bounded searches (`Solver::solve`, `build_proof_for_*`) can only return `NoMateWithinDepth` / `None`, never `NoMate`.
2. **Five Distinct Plies / PV Concepts (`SEMANTICS.md` + Phase A-1)**
   1. **Single witness PV**: one concrete legal mating line (`pv`). Can follow a shorter defence than the full proof.
   2. **Longest defence line in a proof**: longest root-to-leaf path in a proof tree (`extract_pv` / `verify_proof_covering`).
   3. **Proven forced-mate upper bound**: maximum plies across *all* defences in the proven tree/DAG (`ProvenLeaf.upper_bound`, `DfpnSolver::proven_upper_bound`, `VerifiedProof.upper_bound`, wrapped in explicit `ProvenBound::{Known(usize), Unknown}`). Bounded re-searches (`refine_mate`, `build_proof_for_*`) **must** only use `ProvenBound::Known(ub)` and **never** fall back to `pv.len()` when `Unknown`.
   4. **Strict shortest mate length**: minimum forced plies under mudaai-allowing rules (matches `oracle_solve`).
   5. **Nominal mate length**: minimum plies modulo futile interpositions (`MateModulo` / `filter_pv`).
3. **Terminal Side Check in All Line Verifiers (Phase A-3)**
   - Every line verifier (`verify_pv`, `verify_pv_for`, `verify_line_modulo`, `verify_line_modulo_for`, `verify_pv_excl`, `verify_sakui`) must verify both move legality and `cur.turn == attacker.opp()` at the final position. A reverse check that mates (or mate-modulos) the *attacker* is never a valid mate line.
   - `mudaai::pair_starts` only treats defender moves (`cur.turn != attacker`) as interposition candidates.
4. **No Hash-Only Identity in Proofs or Dominance**
   - `Proof` certificates and `verify_proof_covering` replay actual `Board` + `Move` transitions (no Zobrist hash equality).
   - `DomEntry` in `src/dfpn.rs` stores exact `squares: [Option<Piece>; 81]`, `turn`, and `attacker` alongside hands (Phase A-5).
5. **Prohibitions & Delivery Workflow**
   - No SFEN-specific hardcoding or test-only shortcuts.
   - Never treat an unproven dominance relation as sound for `Mate`/`NoMate` determination.
   - Never mass-reformat untouched files inside functional commits.
   - Deliver all changes via feature branches and GitHub Pull Requests into `main` (no direct pushes to `main`).

---

## 2. Proven Mathematical Results (Phase A)

### Theorem 1: Uchifuzume Hand-Independence (Single-King & Double-King)
Let `P` be a position and `mv = P*sq` be a pawn drop by the side to move (`mover`).
- A pawn drop only gives check from an adjacent square to the opponent's king. Consequently, **no interposition square exists** between `sq` and the opponent king.
- Whether `mv` is uchifuzume (`in_check(&next, opp) && is_mated(&next)`) depends solely on whether `opp` has any legal evasion after `mv`.
- `legal_moves(&next)` depends only on the board squares after `mv` (because `opp` is in check with zero interposition squares, so no drops by `opp` are legal evasions).
- Moreover, `mover`'s remaining pieces in hand do not affect `opp`'s evasions at `next`, and in double-king positions `mv` is a drop and therefore never exposes `mover`'s own king by discovering a line check.
- Therefore, for fixed board squares and turn, uchifuzume legality of a pawn drop is **invariant** under adding pieces to `atk` (besides the dropped pawn itself) or adding/removing pieces in `def`.

### Theorem 2: Disproof-Direction Hand Dominance (`dom_disproven`)
Suppose position `P_old` and `P_new` have identical `squares`, `turn`, and `attacker` role, and `P_old` has a path-independent disproof (`dn = 0`, `!history_dependent`) under the engine's model (`repetition = attacker failure`).
If component-wise `atk(P_new) <= atk(P_old)` and `def(P_new) >= def(P_old)`:
1. Every legal checking move available to the attacker in `P_new` is also legal in `P_old` (fewer attacker pieces in hand yield a subset of drops; identical board squares + Theorem 1 preserve board checks and uchifuzume).
2. Every legal evasion available to the defender in `P_old` is also legal in `P_new` (more defender pieces in hand yield a superset of interposition drops; identical board squares + Theorem 1 preserve king moves, captures, and reverse-check pawn drops).
3. Captures transfer identical pieces, so the component-wise hand inequalities `atk <= atk_old` and `def >= def_old` are preserved step-by-step along any play.
4. Hence the defender's infinite-horizon avoidance strategy at `P_old` (escaping or forcing repetition) transfers move-by-move to `P_new`, establishing `NoMate` at `P_new`.

**Conditional Soundness Caveat (GHI Stopgap)**: Under the current GHI stopgap (`GHI.md` §3), `!history_dependent` does **not** fully guarantee true path-independence: a shared child that becomes `history_dependent` later through another parent is not re-aggregated into already-finished ancestors (`dfpn` does not re-propagate retroactively). Therefore `dom_disproven` remains conditionally sound pending Phase E-3 (full GHI separation of path-dependent vs path-independent disproofs).

*Note*: The symmetric proof-direction hand dominance (without a concrete witness/proof tree) is **not** used directly in `dom` because `df-pn` requires a verifiable mating line / proof tree (`ProofPieces` handles proof-direction transfer safely with `verify_proof_covering`).

---

## 3. Phase A Fixes Completed (2026-12-01)

| Item | Commit | Summary | Regression Tests |
|---|---|---|---|
| **A-3** | `e9cab75` | Added `verify_line_modulo_for` enforcing `cur.turn == attacker.opp()`; guarded `pair_starts` to defender turns (`cur.turn != attacker`). | `tests/mudaai_tests.rs`: reverse-check strict mate & reverse-check mate-modulo on attacker. |
| **A-2 / A-4** | `c75f1c6` | Created `src/control.rs` (`Control`, `StopReason`); integrated single-pass `verify_proof_covering -> VerifiedProof` in `src/proof.rs` and `src/proofpieces.rs`; wired `Control` through `build_proof_for_with_control`, `check_proof_for_controlled`, `clone_proof_controlled`, `proof_plies_controlled`, `attacker_hand_requirement_controlled`, `lookup_controlled`, `insert_controlled`, and `dfpn.rs`. | `tests/proof_tests.rs`, `tests/proofpieces_tests.rs` (including shrunken-hand bound update `4 -> 2` and longest-line flip), `tests/dfpn_tests.rs` (mid-run cancellation yields `Unknown`). |
| **A-1** | `c4d502f` | Replaced `proof_pv` tuple with `ProvenLeaf { pv, upper_bound }`; replaced `pv_len` with `pv_selection_bound` (reading `upper_bound` and fixing `visiting` cleanup); added `proven_upper_bound()` and wired it into `solve()` and `populate_proof_pieces()` root fallback. | `src/dfpn.rs` unit tests (`proven_upper_bound_uses_leaf_bound_not_pv_len`, `proven_upper_bound_rejects_partial_defender_expansion`). |
| **A-5** | `67e44e5` | Hardened `DomEntry` with exact `squares`, `turn`, `attacker`; restricted `dom` inserts to `dn == 0`; added `DfpnSolver::set_use_dominance`; fixed `pn_n`/`dn_n` unused-assignment warnings. | `tests/dominance_tests.rs`: differential tests vs `oracle_solve` across single-king, nifu, uchifuzume, double-king + reverse check, captures, white-attacker, cycles, and hand-lattice monotonicity. |

### PR #1 Review Follow-ups (`4eeb4cf`..`c9fb63b`) & Open Residuals

- Merged `origin/main` (`010ccde`) (`c5ebfc0`), replaced `pv.len()` bound fallbacks with explicit `ProvenBound::{Known, Unknown}` (`4eeb4cf`), wired `Control` through `mudaai`, `estimate`, `extract_pv`, and `proven_upper_bound` (`cb47b40`), and added `dominance_hits()`, non-vacuous oracle checks, and the Theorem 2 GHI caveat (`c9fb63b`).
- **Open Residuals tracked across Phase B–F**:
  1. **Same-position oracle check for dominance pruning (`tests/dominance_tests.rs`)**: `dominance_actually_prunes_during_search` triggers `dominance_hits >= 2` on `8k/7P1/7L1/9/9/9/9/9/9 b GP 1` while verifying bounded oracle agreement on separate corner positions; verify `oracle_solve` agreement on the *exact* pruning position once Oracle v2 (`O(V+E)`, Phase E-1) is available.
  2. **`ProofOnly` proven upper bound**: On fresh `ProofOnly` mates in `src/dfpn.rs`, populate `last_proven_bound` alongside `SolveTimings` (addressed in Phase B).
  3. **Single-PV vs Full Forced-Mate Verification**: Continue separating single-line verification (`verify_pv`) from complete proof verification (`check_proof_for` / `proven_upper_bound`).
  4. **GHI & Real Memory Enforcement**: Keep GHI (`Phase E-3`) and actual `StopReason::MemoryBudget` arena/RSS enforcement (`Phase F-2`) tracked as open soundness/resource items.

---

## 4. Baseline Notes (from `46ff34d`)

- `cargo fmt --all -- --check` has pre-existing formatting diffs in untouched files (`examples/bench_dfpn.rs`, `examples/bench_nominal.rs`, etc.). Do not touch unrelated files when making functional changes.
- `cargo clippy --all-targets --all-features -- -D warnings` has pre-existing lints in untouched files (`src/usi.rs`, `src/board.rs`, `src/solver.rs`, `tests/proofpieces_tests.rs`, `tests/usi_tests.rs`); `src/dfpn.rs`, `src/proof.rs`, `src/control.rs`, `src/mudaai.rs`, and `examples/bench_one.rs` have 0 warnings. Ensure zero new warnings in newly added/edited code.
- `StopReason::MemoryBudget` / `Control::check_memory` in `src/control.rs` is scaffolding only until Phase F-2 enforces real arena/RSS memory caps in `DfpnSolver`.
- Ignored slow test: `solver_tests::z010_excl_mate_in_19_with_chugai` (~1 min in release).

---

## 5. Active Research Priorities (Next Phases)

1. **Phase B / B-2 (Completed — see `bench/README.md`, `bench/results/phase_b2_*.csv`, `bench/summarize.py`)**:
   - Hardened `run_matrix.py` / `examples/bench_one.rs` with `git_sha`/`git_dirty`/`runner_sha256` provenance, full-config resume keys, streaming row-by-row `flush`+`os.fsync()`, and `BuildStats` rebuild internal instrumentation.
   - Identified that `z010`'s 29.46s `root_rebuild_ms` (`legacy_2m`) was dominated by `rebuild_movegen_ms = 27,232 ms` (92.4%) and `rebuild_sfen_ms = 1,818 ms` (6.2%, 317.3 MB RSS), while `rebuild_clone_ms` was `5.02 ms` (<0.02%).
   - Decoupled `RootRebuildBudget` and set deterministic default `{ max_nodes: 50_000, max_ms: None }` (retains `z076` warm reuse even in debug builds & across CPU speeds, cutting `z010` from **31,804 ms -> 2,912 ms (`~10.9x` speedup)** and RSS from **317.3 MB -> 17.3 MB (`94.5%` reduction)**; `z206` under 60s proves in df-pn at 48.15s with capped `564.61 ms` rebuild before timing out inside `refine_andor_ms`).
2. **Phase E-1**: `oracle.rs` v2 backward-propagation (`O(V + E)`) verified against existing `solve_graph` on random cyclic/confluent AND/OR graphs, plus same-position oracle verification for `dominance_actually_prunes_during_search`.
3. **Phase C-1**: Arena-based `ProofDag` (`ProofId = u32`, `ProofNode`) eliminating exponential `Proof` tree representation/key overhead in `Builder` and `ProofPieces`, with cycle-rejecting & shared-memoized verifier.
4. **Phase C-2 / C-3 / C-4**: Direct arena-to-DAG proof extraction (replacing `build_proof_for` fallback), in-search `ProofPieces` registration, Pareto frontier management per board, and safe USI solver reuse across `go` calls.
5. **Phase D**: Adaptive estimation strategies benchmarked against fixed depth-3 (`est_matrix.csv` showed depth-3 estimation slashes arena nodes/RSS on `z177` but triples wall time).
6. **Phase E-2..E-6**: Abstract AND/OR graph testbed for `df-pn`, full GHI solution (Kishimoto-Müller 2004 vs KHO `RepetitionTable`), confluence double-counting elimination, TCA, sound disproof pieces.
7. **Phase F & G**: Fixed-capacity TT, Arena GC under 256MB–2GB RSS caps, unified `MateStrict`/`MateModulo` semantics, and Lean 4 proof export.
