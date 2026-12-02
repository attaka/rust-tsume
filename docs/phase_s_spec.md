# Phase S Specification: KH v1.1.0-Inspired Depth-Bounded df-pn+ Shortest-Mate Search & `ProofDag` Guidance

## 1. Background & Problem Statement

Measured 4-stage profiling of Kanju No. 206 (`z206`, nominal 43 moves) at `main` (`85bed7c`) established that:
1. Initial df-pn mate discovery succeeds in ~47.5 s (`visits=75,682`, `nodes=50,527`, `proven_bound=53`, RSS `21.5 MB`; ~29.9 s with `--features research-frontier-witness`).
2. Direct `ProofDag` extraction and independent verification complete in `< 0.10 s` (`harvest_extract_ms=0.77 ms`, `root_verify_ms=52.38 ms`, root `ProofDag` `2,445` nodes / `121 KB`, total RSS `23.0 MB`).
3. Post-proof shortest-mate confirmation via unguided iterative-deepening `Solver::solve(board, 53)` (`MinimizationPolicy::LegacyAndOr`) blows up inside `refine_andor_ms` (`> 42 s` under a 90 s cap, `> 190 s` under Muse's 300 s run in PR #9; RSS spikes to `189–283 MB`) and times out to `Unknown`.
4. The first-found `ProofDag` yields a valid 53-ply (filtered 51-ply) mate, proving only an **upper bound** `L* <= 53`, while diverging from the 49-ply / 43-move sakui line as early as ply 11 (`9h9b` vs `9h9b+`).

Thus Phase S replaces unguided AND/OR re-search with a depth-bounded df-pn+ engine modelled on **KomoringHeights v1.1.0+**, integrated cleanly with `rust-tsume`'s `ProofDag` verification, Codex's `research-frontier-witness`, and Muse's PR #8 GHI soundness discipline.

---

## 2. KomoringHeights v1.1.0 Architecture Summary & Mathematical Foundations

From studying `komori-n/KomoringHeights` (`mate_len.hpp`, `search_result.hpp`, `ttentry.hpp`, `ttquery.hpp`, `komoring_heights.hpp/.cpp`, `local_expansion.hpp`, `repetition_table.hpp`):

1. **`MateLen` Representation (`mate_len.hpp`)**:
   - Internally stores `len_plus_1_ = len + 1` in an unsigned integer so `-1` (`kMinus1MateLen`) is representable alongside `0..=kDepthMax` (`kDepthMaxMateLen`) and `kDepthMax + 1` (`kDepthMaxPlus1MateLen`).
   - Preserves the infinity subtraction invariant: `kDepthMaxMateLen - k == kDepthMaxMateLen` (`len_plus_1 >= kDepthMax + 1` saturates at `kDepthMax + 1`), enabling identical code to handle both unbounded search (`kDepthMaxMateLen`) and depth-bounded search (`rem < UNBOUNDED`).
2. **Range-Based TT Entries (`ttentry.hpp`, `ttquery.hpp`)**:
   - Each position entry stores an interval `[disproven_len_, proven_len_]` maintaining the strict invariant `disproven_len_ < proven_len_`:
     - `len >= proven_len_` => **Proven** (`pn = 0, dn = INF`, proof length `proven_len_`).
     - `len <= disproven_len_` => **Disproven within `len`** (`pn = INF, dn = 0`, disproof length `disproven_len_`).
     - `disproven_len_ < len < proven_len_` => **Unknown** at bound `len` (`(pn, dn)` searched afresh or loaded when valid).
   - **Hand-Dominance Monotonicity under Mate Length**:
     - If an inferior attacker position (equal or fewer attacker hand pieces, hence equal or more defender hand pieces) is proven within `<= proven_len_`, the current superior position is also proven within `<= proven_len_` (`LookUpSuperior` / `UpdateFinalRange`).
     - If a superior attacker position (equal or more attacker hand pieces, hence equal or fewer defender hand pieces) is disproven within `<= disproven_len_`, the current inferior position is also disproven within `<= disproven_len_` (`LookUpInferior` / `UpdateFinalRange`). This is a direct finite-horizon extension of Theorem 2 (`AGENTS.md` §2).
3. **Top-Down Iterative Shortening (`SearchMainLoop`, `SearchEntry`, `SearchImpl`)**:
   - Start at `len = UNBOUNDED` (or known verified upper bound `ub`) via `SearchEntry(n, len)`.
   - Whenever `result.Pn() == 0`, update `best_moves_` / `best_len = result.Len()`, and **tighten strictly by 2 plies**: `len = result.Len() - 2` (since attacker-to-move forced-mate lengths preserve odd parity; `<= 1` terminates immediately).
   - Because `SharedBounds` accumulates **both** proven subtrees (`proven_len`) and path-independent disproof lower bounds (`disproven_len`) across iterations, each subsequent `rem = best_len - 2` query prunes hopeless lines immediately and confirms `best_len` is exact minimal `L*` as soon as `rem = best_len - 2` returns `Dn() == 0` (path-independently disproven).
4. **Difference Between KH Baseline and `rust-tsume` Phase S**:
   - **Disproof Soundness & Finite vs Unbounded Separation**: Finite `disproven_len = k < UNBOUNDED` ONLY means "no forced mate in `<= k` plies", NEVER "no forced mate at any depth" (`UNBOUNDED`). `SharedBounds` strictly distinguishes finite `MateLen` bounds from `MateLen::UNBOUNDED`, and never exports finite-bound disproofs into unbounded `DfpnSolver` state.
   - **Cross-Path GHI Guard & Root Invariant (Muse PR #8 + C5 Adversarial Review)**:
     - Following Muse's PR #8 Cycle 2–7 analysis (especially C5 stale `history_dependent` flag collapse), `DfpnSolver::refine_mate` **never** transfers `(!history_dependent && dn == 0)` or `self.dom` entries from initial df-pn into `SharedBounds`. Under `DisproofSeedPolicy::Off` (default), minimization starts with an empty disproof table; under `DisproofSeedPolicy::CertifiedAcyclic`, only an independent `Control`-checked (`step` + `check_now` + `check_memory`) least-fixed-point acyclic fixpoint rooted strictly at role-consistent checkless attacker-to-move terminals (`checking_moves(&b).is_empty()`) with lazy exact legal-move (`evasion_moves` / `checking_moves`) and `parent.board.apply(mv) == child.board` transition verification is seeded (using a dedicated `seed_ctl` bounded by `disproof_seed_budget` / `(visit_budget / 4).min(50_000)` so a `NodeBudget`/`MemoryBudget` sticky stop on `seed_ctl` never aborts Phase S's fresh `min_ctl`, while `Cancelled | Deadline` aborts `refine_mate` to `Unknown`).
   - **Zobrist Collision Guard on Graph Sharing**: `DfpnSolver::make_child` verifies exact `board == child_board && node.attacker == attacker` before reusing an `index` entry, allocating an unshared node on collision.
   - **`MemoryBudget` Status**: Production arena/RSS `StopReason::MemoryBudget` enforcement inside `DfpnSolver` / `BoundedDfpn` is **not yet implemented** (deferred to Phase F-2); currently only `Control::check_memory` scaffolding and auxiliary-buffer checks in `certify_acyclic_unbounded_disproofs` exist.
     - `BoundedDfpn` explicitly tracks `rep_deps: Vec<(usize, ExactBoardKey)>` (all path-repetition ancestor dependencies `(rd, rkey)` with `rd < node_depth`):
       - Cross-path sharing verifies `path_keys.get(rd) == Some(&rkey)` upon reuse; mismatches unlink cleanly into a fresh unshared node (`ghi_repairs += 1`) rather than propagating a false disproof.
       - Only disproofs with `rep_deps.is_empty()` are persisted to `SharedBounds` / `dom` and allowed to certify `ExactMinimal`.
       - At the root (`my_depth == 0`), `d.0 < 0` is structurally empty (`debug_assert!(root_reps.is_empty())`); any internal cycles back to root genuinely belong to the root subproblem, while cross-path sibling cycles are defended dynamically via `rep_deps_match_path` unsharing/repair (`ghi_repairs`).
     - **Single-Attacker Binding, Graph Identity Binding, Validation & Verified Disproof API**:
       - `SharedBounds::new(attacker: Color, use_dominance: bool)` binds a `SharedBounds` instance to a single attacker color and refuses cross-color queries/updates.
       - `graph_model::GraphSharedBounds::for_graph(graph)` binds abstract-graph cached bounds to exact graph structure (`kinds`, `children`, `mate_leaf`), and `solve_graph_within` / `minimize_graph_mate` validate `crate::soundness::graph_shape_ok(graph)` and `root < graph.kinds.len()`, degrading cleanly to `Unknown` / `(None, 0, true)` without panicking or mutating mismatched tables.
       - Unverified public disproof injection APIs (`record_disproof`, `record_unbounded_disproof`, `seed_dom_unbounded`) are private; external callers must go through `SharedBounds::record_verified_disproof(&mut self, board, dlen, ctl)`, which verifies finite disproofs using an isolated path-independent `BoundedDfpn` and accepts `MateLen::UNBOUNDED` only on checkless attacker-to-move boards.
   - **Do Not Exclude Shorter Lines Outside Initial `ProofDag`**: `ProofDag` interior entries in `ProofDagGuided` ONLY:
     1. Instant-prove a node (`pn = 0`) when its stored `exact_plies <= rem`, returning its verified `SubDag` without search; and
     2. Put the `ProofDag`'s `attack_move` hint **first** in attacker move ordering — all other legal checking moves remain unpruned so shorter lines outside `initial_proof` are never missed!

---

## 3. Formal API Contracts (`src/shortest.rs` & `src/dfpn.rs`)

### Types
- `pub struct MateLen(u16)` (`len + 1` encoding):
  - `MateLen::MINUS_1` (`0`, representing `-1`)
  - `MateLen::ZERO` (`1`, representing `0`)
  - `MateLen::UNBOUNDED` (`60_000 + 1`)
  - `MateLen::UNBOUNDED_PLUS_1` (`60_001 + 1`)
  - Arithmetic preserves `UNBOUNDED.sub_plies(k) == UNBOUNDED` while clamping finite subtractions at `MINUS_1`.
- `pub enum MinimizationPolicy`:
  - `ProofDagGuided` (default): `initial_proof` interior indexing (`exact_plies` instant proof + `attack_move` move-ordering hint, zero move pruning) + learned disproof/proof bounds.
  - `KhBoundedDfpn`: KH baseline reusing initial unbounded disproofs and cross-iteration `SharedBounds` / `dom`, **without** `initial_proof` interior seeding or `attack_move` hints.
  - `LegacyAndOr`: existing `Solver::solve(board, ub)` iterative deepening (`exclude_mudaai = false`) retained solely for controlled ablation.
- `pub enum DisproofSeedPolicy`: `Off` (default) vs `CertifiedAcyclic`.
- `pub struct SharedBounds`: single-attacker (`attacker: Color`) persistent `(proven_len, disproven_len)` table + bounded hand-dominance `dom` table with `record_verified_disproof`.
- `pub struct ShortestStats`: `iterations`, `bounded_visits`, `bounded_nodes`, `est_nodes`, `proof_reuse_hits`, `disproof_reuse_hits`, `disproof_entries`, `proof_entries`, `ghi_aborts`, `ghi_repairs`, `seeded_disproofs`.
- `pub enum ShortestOutcome`:
  - `ExactMinimal { strict_plies: usize, pv: Vec<Move>, proof_dag: Arc<ProofDag>, stats: ShortestStats }`
  - `Incomplete { best_plies: usize, best_pv: Option<Vec<Move>>, best_proof: Option<Arc<ProofDag>>, stop_reason: Option<StopReason>, stats: ShortestStats }`

### Functions
- `pub fn minimize_strict_mate_controlled(board: &Board, attacker: Color, initial_upper_bound: usize, initial_proof: Option<&Arc<ProofDag>>, policy: MinimizationPolicy, ctl: &mut Control) -> ShortestOutcome`
- `pub fn minimize_strict_mate_with_bounds(board: &Board, attacker: Color, initial_upper_bound: usize, initial_proof: Option<&Arc<ProofDag>>, bounds: &mut SharedBounds, policy: MinimizationPolicy, ctl: &mut Control) -> ShortestOutcome`

---

## 4. Non-Negotiable Invariants & Boundary / Mode / Error Semantics

1. **Exact Minimality Soundness Invariant**:
   - `ExactMinimal { strict_plies: L*, pv, proof_dag, .. }` is returned **only if**:
     1. `check_proof_dag_for_controlled(board, &proof_dag, attacker, ..) == Ok(true)`,
     2. `verify_proof_dag_covering(board, &proof_dag, attacker, ..)` confirms max plies == `L*`,
     3. `verify_pv_for(board, &pv, attacker)` holds with `pv.len() <= L*`, and
     4. Either `L* == 1` OR `BoundedDfpn(board, rem = L* - 2)` proved `dn == 0` with **`rep_ancestor == None`**.
2. **Even Upper-Bound Normalization & Invalid Bounds**:
   - Attacker forced mates always end on a defender turn (odd ply count). If `board.turn != attacker` or `initial_upper_bound == 0`, return `Incomplete { best_plies: initial_upper_bound, best_pv: None, best_proof: None, stop_reason: None, .. }`.
   - If `initial_upper_bound` is even (`2k`), normalize initial query bound down to `2k - 1` (since no forced mate has even ply count).
3. **Invalid / Tampered / Covering-Only `initial_proof`**:
   - Caller-supplied `initial_proof` is never trusted blindly: if `check_proof_dag_for_controlled` or `verify_proof_dag_covering` rejects it or its actual max plies exceed `initial_upper_bound`, `initial_proof` is discarded (`best_proof = None`) and `rem = normalized_ub` is searched cleanly to obtain a verified proof before shortening.
4. **Budget / Cancellation / Deadline / GHI Abort Semantics**:
   - Any `StopReason::{Cancelled, Deadline, NodeBudget, MemoryBudget}` or `rep_ancestor.is_some()` disproof at `rem` returns `ShortestOutcome::Incomplete` (preserving any verified `best_proof` / `best_pv` found so far, never claiming `ExactMinimal`).
   - Inside `DfpnSolver::refine_mate()`:
     - `StopReason::Cancelled | StopReason::Deadline` always yields `DfpnResult::Unknown` (Phase A invariant).
     - `NodeBudget | MemoryBudget` or GHI incomplete returns `DfpnResult::Mate { pv_minimal: false, .. }` (updating `last_proof_dag` / `last_proven_bound` if a tighter verified `ProofDag` was found) without false claims.
5. **Solver Mode Compatibility (`SolveMode`)**:
   - `SolveMode::ProofOnly` and `SolveMode::ProofDagOnly` bypass `refine_mate()` completely (`refine_andor_us == 0`).
   - `SolveMode::Full` delegates `refine_mate()` according to `DfpnSolver::minimization_policy()`.
6. **Codex `research-frontier-witness` Compatibility**:
   - `BoundedDfpn` threads `FrontierHints` through `bounded_estimate` under `cfg!(feature = "research-frontier-witness")` ONLY at `est_depth == 0 && rem > 0`, returning unproven `(1, 1, None, None)` when a legal move exists (and never skips `rem == 0` exact terminal checks).

---

## 5. Controlled Ablation Plan

1. **Differential & Counterexample Verification**: verify both `KhBoundedDfpn` and `ProofDagGuided` against `oracle::oracle_solve` across single-king, double-king, reverse-check, uchifuzume, cyclic/perpetual-check, and confluent graphs, plus negative tests for tampered `initial_proof`, cross-path GHI, budgets, and mode transitions.
2. **Smoke & Long-Mate Benchmarks** (same Config F, clean `git_dirty=0`, comparing feature OFF and ON):
   - `z076` (strict 9 -> nominal 3) & `z010` (19): `LegacyAndOr` vs `KhBoundedDfpn` vs `ProofDagGuided`.
   - `z206` (strict <= 53 -> target 49 / nominal 43): `KhBoundedDfpn` vs `ProofDagGuided` (already measured `LegacyAndOr` > 42s–190s timeout), recording `verdict`, `pvlen`, `proven_bound`, `pv_minimal`, `refine_andor_ms`, `total_ms`, `min_iters`, `min_visits`, `min_proof_hits`, `min_disproof_hits`, `peak_rss_mb`, and comparing against the 43-move sakui line.
   - `okamura-2004` (59 moves): bounded 120s release probe to record current frontier metrics.
