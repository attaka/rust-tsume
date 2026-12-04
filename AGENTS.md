# AGENTS.md — rust-tsume Research & Engineering Knowledge Base

> The canonical research mission is [`MISSION.md`](MISSION.md). The invariants and
> prohibitions below are non-negotiable constraints on that mission.

This file preserves architectural invariants, mathematical proofs, known pitfalls, and roadmap state across sessions.

---

## 0. Research Mission, Solve Levels, Organization & Priorities

- **Canonical Mission**: The research mission is defined by [`MISSION.md`](MISSION.md) (mirrored in GitHub Issue #7) and supersedes the goal statements formerly kept in this section. rust-tsume's purpose is to discover the correct solution of a tsume problem, prove why it holds, and explain it: merely finding a mating line does **not** count as a completed solve. The final goal is a world-class solver that surpasses existing solvers (KHO / shtsume) in search speed, soundness, memory efficiency, and solving ability — compared under equal conditions and at equal solve levels — and that explains why a solution is correct in a form an independent verifier can check. Where the composer's intended solution (sakui) can be uniquely determined, it is to be reconstructed without referring to the composer's answer in advance; where it cannot be uniquely determined, that ambiguity must be stated explicitly.
- **Solve Levels L1–L7 (求解水準)**: Every reported solve must state the level(s) reached; never report a mate find alone as a complete solve.
  - **L1**: 詰みの存在を証明した (proved that a mate exists)
  - **L2**: 最短詰手数を証明した (proved the shortest mate length)
  - **L3**: 無駄合を根拠付きで判定・除外した (judged and excluded futile interpositions — mudaai — with stated grounds)
  - **L4**: 規約に沿った正解手順を導出した (derived the correct solution line under the conventions of tsume shogi)
  - **L5**: 余詰・非限定・変化・駒余りを検証した (verified side solutions, non-limited moves, variations, and pieces left over in hand)
  - **L6**: 作意の成立理由を説明した (explained why each move of the composer's solution — sakui — holds)
  - **L7**: 以上の結果を独立検証器で検証した (verified the above results with an independent verifier)
  - These levels are research attainment levels; the internal implementation need not follow this order. The completion criteria for each level must be specified (that specification is an open task). Distinguish move-limited disproofs from unbounded disproofs. For futile interpositions, distinguish proven / valid / undetermined, and never exclude an undetermined interposition from the search without grounds. Nominal length (作品評価手数) and the composer's sakui may be used for scoring, but never as input to blind solving.
  - **Relation to the former six-level definition** (now replaced): former (1) forced mate found corresponds to L1; former (2) complete proof covering all legal defences is not a separate level — it is the completeness expected of the proof at L1; former (4) strict shortest plies corresponds to L2; former (5) nominal plies modulo futile interpositions spans L3 and L4; former (6) sakui match is one attainment point within L4; former (3) independent checker verification corresponds to L7 (moved to the end). L5 and L6 are new levels with no counterpart in the former definition.
  - The five distinct plies / PV concepts of §1 (item 2) remain in force: never conflate single-PV legality checks (`verify_pv`) with complete forced-mate certification (`check_proof_for` / `ProofDag` checker).
- **Research Organization** (per the user's organization directive of 2026-12-03):
  - **User**: 研究所長・最終意思決定者 (research director; final decision-maker).
  - **Codex**: 主任研究員 (lead researcher — advanced search theory, hard-problem solving, important implementation). Within the rust-tsume scope, this organization takes precedence and implementation work may be assigned to Codex for this project; the standing prohibition on delegating implementation to Codex remains in force outside rust-tsume.
  - **AGY (Gemini Neon)**: 第二研究員 (second researcher — design, mathematical soundness, independent technical audit).
  - **Muse (AI)**: 常駐研究責任者 (resident research lead — experiment coordination, autonomous research, development management).
  - **DeepSeek**: 実装・技術調査・性能最適化・テスト (implementation, technical research, performance optimization, testing). Direct-API use of DeepSeek is currently **suspended** (user instruction, 2026-12-02) and its resumption is **pending the user's decision**; it must not be treated as resumed. Until a decision is made, the resident research lead covers DeepSeek's routine execution duties (measurement runs, monitoring, re-runs, log organization) itself.
  - **CI / independent verifiers**: 客観的な品質評価 (objective quality evaluation).
  - **Escalation**: on finding a misjudgment (mate / no-mate / shortest length), when the soundness of a search algorithm cannot be guaranteed, on a major problem in the semantics of GHI / TT / hand dominance / futile interpositions, after several independent improvement hypotheses have failed, when a performance bottleneck remains unidentified after profiling, on a large integration conflict or design contradiction, or when a new algorithm requires mathematical study — do not continue unlimited trial-and-error. Prepare a handover document for Codex or AGY containing (1) the problem to solve, (2) confirmed facts, (3) a minimal reproduction case, (4) related commits / files / functions, (5) measurements and counterexamples, (6) methods tried and why they failed, (7) the current hypothesis, and (8) the specific questions to be decided; keep advancing independent tasks while waiting.
- **Current Priorities (P0–P3)** (per the same directive; priorities may be adjusted as research completes, with the reason recorded):
  - **P0 — Soundness & integration (健全性・統合)**: confirm the soundness and performance of the integrated `main`; consistency of the TT / GHI / minimization / ProofDag / certificate mechanisms; organize existing PRs and integrate them safely; strengthen the independent verifier; establish the fair comparison and evaluation basis against existing solvers.
  - **P1 — Performance (性能改善)**: Bounded TT df-pn; the post-proof minimization bottleneck; memory reduction for Arena / Board / TT; reducing the memory consumption of the unexpanded frontier; faster estimation search and legal-move generation; more solves under time and memory limits.
  - **P2 — Sakui reconstruction & explanation (作意復元・解説)**: explain the difference between z206's nominal 43 moves and the proof length of ordinary search; verify why moves are limited or non-limited (e.g. promotion vs. non-promotion); improve the futile-interposition judgment algorithm; build an evaluation corpus for sakui reconstruction; specify an explanation feature based on proofs and disproofs.
  - **P3 — Long & hard problems (長編・超難問攻略)**: 「驚愕の曠野」 (59 moves); problems over 100 and over 200 moves; シンメトリー (501 moves); ミクロコスモス (1525 moves). Details remain in [`LONG_MATE_ROADMAP.md`](LONG_MATE_ROADMAP.md).
- **Experiment & Efficiency Discipline**: Before each experiment, state hypothesis, expected effect, success criteria, and early-stopping criteria (~3 failed attempts on the same approach -> reassess). Avoid large aimless parameter sweeps and stale/dirty benchmarks. Always distinguish estimates from measured data.
- **10-Point PR Report Checklist**: (1) Problem solved, (2) Algorithm & design rationale, (3) Soundness basis, (4) Before/after benchmarks, (5) Newly solved problems, (6) Nominal length & sakui match status, (7) Test/Clippy results, (8) Open residuals, (9) Commit SHAs & PR URL, (10) Next research task.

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
  1. **Same-position oracle check for dominance pruning (`tests/dominance_tests.rs`)**: Tested open (`8k/7P1/7L1/9/9/9/9/9/9 b GP 1`, `hits=2`, `oracle=Unknown` at `200k`) and sealed (`5lg1k/5l1P1/5l1L1/5lppp/9/9/9/9/9 b GP 1`, `hits=4`, `oracle=Unknown` at `50k`) pruning positions with Oracle v2: positions rich enough to trigger `dom_disproven` expand full reachable game graphs beyond practical BFS enumeration caps due to captures/drops, so `NoMate` dominance pruning will be directly certified once path-independent `DisproofPieces` / disproof certificates (`Phase C-2` / `E-3`) are built. Meanwhile `dominance_tests.rs` continues checking both pruning hits (`hits >= 2`) and bounded `oracle_solve` differential agreement across all closed sub-families.
  2. **`ProofOnly` proven upper bound**: On fresh `ProofOnly` mates in `src/dfpn.rs`, populate `last_proven_bound` alongside `SolveTimings` (addressed in Phase B).
  3. **Single-PV vs Full Forced-Mate Verification**: Continue separating single-line verification (`verify_pv`) from complete proof verification (`check_proof_for` / `proven_upper_bound`).
  4. **GHI & Real Memory Enforcement**: Keep GHI (`Phase E-3`) and actual `StopReason::MemoryBudget` arena/RSS enforcement (`Phase F-2`) tracked as open soundness/resource items.

---

## 4. Baseline Notes (from `46ff34d`)

- `cargo fmt --all -- --check` has pre-existing formatting diffs in untouched files (`examples/bench_dfpn.rs`, `examples/bench_nominal.rs`, etc.). Do not touch unrelated files when making functional changes.
- `cargo clippy --all-targets --all-features -- -D warnings` has pre-existing lints in untouched files (`src/usi.rs`, `src/board.rs`, `src/solver.rs`, `tests/proofpieces_tests.rs`, `tests/usi_tests.rs`); `src/dfpn.rs`, `src/proof.rs`, `src/shortest.rs`, `src/control.rs`, `src/mudaai.rs`, `tests/shortest_tests.rs`, and `examples/bench_one.rs` have 0 warnings. Ensure zero new warnings in newly added/edited code.
- `StopReason::MemoryBudget` / `Control::check_memory` in `src/control.rs` is scaffolding only until Phase F-2 enforces real arena/RSS memory caps in `DfpnSolver`.
- Ignored slow test: `solver_tests::z010_excl_mate_in_19_with_chugai` (~1 min in release).

---

## 5. Active Research Priorities (Next Phases)

1. **Phase B / B-2 (Completed — see `bench/README.md`, `bench/results/phase_b2_*.csv`, `bench/summarize.py`)**:
   - Hardened `run_matrix.py` / `examples/bench_one.rs` with `git_sha`/`git_dirty`/`runner_sha256` provenance, full-config resume keys, streaming row-by-row `flush`+`os.fsync()`, and `BuildStats` rebuild internal instrumentation.
   - Identified that `z010`'s 29.46s `root_rebuild_ms` (`legacy_2m`) was dominated by `rebuild_movegen_ms = 27,232 ms` (92.4%) and `rebuild_sfen_ms = 1,818 ms` (6.2%, 317.3 MB RSS), while `rebuild_clone_ms` was `5.02 ms` (<0.02%).
   - Decoupled `RootRebuildBudget` and set deterministic default `{ max_nodes: 50_000, max_ms: None }` (retains `z076` warm reuse even in debug builds & across CPU speeds, cutting `z010` from **31,804 ms -> 2,912 ms (`~10.9x` speedup)** and RSS from **317.3 MB -> 17.3 MB (`94.5%` reduction)**; `z206` under 60s proves in df-pn at 48.15s with capped `564.61 ms` rebuild before timing out inside `refine_andor_ms`).
   - **Minor Phase B-2 Follow-ups** (fix when next modifying benchmark tooling; do not run standalone re-sweeps): (a) `phase_b2_core.csv` recorded `git_dirty=1` due to an earlier CSV update in the working tree, (b) distinguish warm cache hits from cold root-rebuild success in reporting/summaries, (c) prevent `summarize.py` from merging rows with different conditions (`timeout_s`, `visit_budget`, `root_rebuild_*`, `git_sha`).
2. **Phase E-1 (Completed — PR #4 `7a6f5be` / `656de12`)**: `oracle.rs` v2 reverse-edge `O(V + E)` backward-propagation + incremental `ExactBoardKey` enumeration, differential-tested against `solve_graph_reference` on SplitMix64 random cyclic/confluent AND/OR graphs. Same-position oracle verification for `dominance_actually_prunes_during_search` remains deferred to Phase C-2 / E-3 as agreed in PR #4 review.
3. **Phase C-1 (Completed — `phase-c1-proof-dag`)**:
   - Arena-allocated `ProofDag` (`ProofId`, `ProofDagNode`, `ExactBoardKey`, `SharedProofDag = Arc<ProofDag>`) plus independent cycle/bounds/coverage DAG verification (`check_proof_dag_for_controlled`, `verify_proof_dag_covering`, `dag_attacker_hand_requirement_controlled`) and clone-free fallback (`build_proof_dag_for_with_control`) in `src/proof.rs`.
   - Zero-allocation `BoardRoleKey` and shared `Arc<ProofDag>` entries in `src/proofpieces.rs` (`insert_dag_controlled`, `lookup_dag_controlled`).
   - Proof-preserving `DfpnSolver` (`src/dfpn.rs`): retains `estimate()` subproofs in `proof_dag` when `keep_proofs = true` (default) and extracts the root `ProofDag` directly (`extract_arena_proof_dag(0)` + `specialize_proof_dag_for_controlled` for hand-subset `LeafProof::Cached`, without skipping `history_dependent` roots because independent DAG validation enforces soundness). Distinguishes strict `last_proof_dag()` (exact for the last board, specialized on shrunken-defender-hand cache hits) from `last_covering_proof_dag()` (original covering DAG), and provides `SolveMode::ProofDagOnly` (full verified `ProofDag` without `refine_mate`) alongside fast `SolveMode::ProofOnly`.
   - Measured smoke comparison (`bench/results/phase_c1_smoke.csv`, Config F, `--repeat --reps 3`, release, `git_dirty=0`): `z076` cold `476 ms -> 286 ms` (`rebuild_ms` `194.57 -> 0.00 ms`, RSS `9.8 -> 3.9 MB`), warm `68 ms`; **`z010`** cold `2,928 ms -> 2,316 ms` (`rebuild_ms` `616.72 -> 0.00 ms`, `direct_rate = 3/3`, RSS `29.7 -> 12.1 MB`, `proof_dag_nodes = 192`, `7.2 KB`) and **warm `2,932 ms -> 1,819 ms` (`proof_ms = 0`, `warm_hit_rate = 3/3`)**; `ProofOnly` (`keep_proofs=1` vs `0`) shows negligible overhead (`z010` `498 ms / 3.2 MB` vs `500 ms / 2.9 MB`; `114` DAG nodes / `3.6 KB`).
   - Merged `origin/main` PR #5 (`research-frontier-witness`) and verified both default features and `--features research-frontier-witness` pass full tests (`z076` `199 ms` / `proof_ms=129`, `frontier_hits=31767`; `z010` `2127 ms` / `proof_ms=306`, `frontier_hits=41887`, `root_extracted_direct=1`, `warm_pp_hit=1`).
   - **PR #6 Review Follow-ups Tracked**:
     1. `ProofId` DAG cycle detection checks proof-graph acyclicity, which is separate from actual-position path dependence and sennichite verification (Phase E-3).
     2. Arena DAG extraction depth limit (`400`), proof-retention memory management, and long-mate proof storage cost (Phase F-2).
     3. Handling/guarding of unverified proofs passed to legacy `ProofPieces::insert*` APIs (Phase C-2).
     4. Strict forced-mate ply upper bound derived from a `ProofDag` vs nominal shortest length modulo mudaai (Phase S).
4. **Research Division & Integration Boundary (Codex vs agy)**:
   - **Codex**: independent research on adaptive estimation, cost-guided df-pn, estimation reuse (e.g. `research-frontier-witness`), and search-space reduction.
   - **agy**: `ProofDag`, in-search proof preservation, `ProofPieces`/`DisproofPieces`, sakui derivation & proof-guided minimization, and independent soundness verification.
   - Do not duplicate Codex's estimation-reuse work in agy branches; keep `DfpnSolver::estimate()` signatures and `FrontierHints` integration intact (only unproven `depth == 0` `(1, 1, None, false)` shortcuts when legal moves exist, preserving `ProofDag` soundness). Use GitHub auto-numbered PRs (never pre-assign PR numbers).
5. **Phase S & Next Research Priority Order (`z206` 43 moves Solved -> `okamura-2004` / Modern Long-Mate Solving)**:
   1. **Phase S (Completed — `phase-s-shortest-mate`, `docs/phase_s_spec.md`, `src/shortest.rs`, `tests/shortest_tests.rs`)**:
      - Analyzed KomoringHeights v1.1.0+ (`SearchMainLoop`, `SearchEntry`, `SearchImpl`, `MateLen`, `FinalRange`, `(disproven_len, proven_len)` range TT, `GetMatePath`, hand-dominance bounded disproofs) and replaced legacy `Solver::solve` (`refine_andor_ms`) inside `DfpnSolver::refine_mate` with KH-style depth-bounded df-pn+ (`rem = best_plies - 2`) plus `ProofDag`-guided interior seeding & move ordering (`MinimizationPolicy::{ProofDagGuided (default), KhBoundedDfpn, LegacyAndOr}`).
      - Key invariants enforced: (a) never prune shorter mates outside `initial_proof`; (b) distinguish finite bounded disproof (`disproven_len < UNBOUNDED`) from unconditional `NoMate` (`UNBOUNDED`); (c) track per-node `rep_deps: Vec<(usize, ExactBoardKey)>` and re-verify/unshare cross-path dependencies before reusing `dn == 0` nodes; (d) guard `EST_BUDGET` aborts in `bounded_estimate` so incomplete `estimate()` loops never fabricate `dn == 0`; (e) keep `last_proof_dag` vs `last_covering_proof_dag` and `last_proven_upper_bound` contracts intact on warm PPT cache hits.
      - Verified against `oracle_solve` across single-king, double-king, reverse-check, uchifuzume, and cyclic boards (`tests/shortest_tests.rs`, debug & release, default & `research-frontier-witness`).
      - Controlled release ablation (`bench/results/phase_s_ablation.csv`, Config F, 120s timeout, `git_dirty=0`):
        - `z010` (19 moves, 3 reps): `refine_andor_ms` cut **`1,828.53 ms` -> `759.48 ms`** (`guided`, **`2.41x`** speedup vs `legacy`; `kh` `844.73 ms`), total cold **`2,335 ms -> 1,262 ms`**, warm **`1,832 ms -> 770 ms`**, RSS `12.1 -> 8.2 MB`.
        - `z206` (43 nominal / 49 strict, pre-Phase-S `Full` timed out at 90s / 300s): under default features, `kh` timed out (`118,003 ms`, `unknown`), whereas **`guided` solved full minimal mate (`116,667 ms`, `pvlen=43`, `proven_bound=49`, `pv_minimal=1`)**; with `--features research-frontier-witness`, **`guided` solved in `80,638 ms`** (`proof_ms=29,798`, `refine_andor_ms=50,731.31 ms`, `min_visits=120,126`, `min_proof_hits=177`, `frontier_hits=2,388,277`), **33.2% faster minimization and 31.4% fewer visits** than `kh` (`105,934 ms`, `refine_andor_ms=75,900.10 ms`, `min_visits=175,083`, `min_proof_hits=79`).
        - Derived `z206` 43-move `FILTERED_PV` (`verified=1, removed=0`) matches `tests/mudaai_tests.rs:40` on 42/43 moves, differing only at ply 11 (`9h9b` vs `9h9b+` non-unique rook-sacrifice promotion immediately recaptured by `9a9b`).
      - **PR #10 Adversarial Review Follow-ups (Items 1–6)**:
        - **C5 Disproof Seeding Audit & ON/OFF Ablation (Item 1 + Re-review Item 3 + Step 1 Final Fixes, `bench/results/phase_s_seed_ablation.csv`)**: Removed unsafe initial-df-pn `(!history_dependent && dn == 0)` and `self.dom` seeding into `SharedBounds` (reproduced `GraphDfpn(GMode::StaleStopgap)` `FalseNoMate` collapse on `GHI_COUNTEREXAMPLE`). Added `DisproofSeedPolicy::{Off (default), CertifiedAcyclic}` where `CertifiedAcyclic` uses a `Control`-checked (`step`, `check_now`, `check_memory`) checkless-terminal LFP certifier (`certify_acyclic_unbounded_disproofs`) with role consistency, lazy exact `evasion_moves` / `checking_moves` + `parent.board.apply(mv) == child.board` transition verification, a dedicated `seed_ctl` (`disproof_seed_budget`, default `(visit_budget / 4).min(50_000)`) isolated from minimization's fresh `min_ctl` (preventing sticky-stop leakage), and Zobrist exact board/role checks in `make_child`. Production arena/RSS `StopReason::MemoryBudget` enforcement in `DfpnSolver`/`BoundedDfpn` remains unimplemented until Phase F-2 (`Control::check_memory` scaffolding + certifier auxiliary-buffer checks only). Verified on positive/negative Shogi transitions (unexpanded branches, omitted moves, wrong-child/AND collisions, cycle-only), `Control` stops (`Cancelled`/`Deadline`/`NodeBudget`/`MemoryBudget`), canonical `Config A (3/0/0)` positive Shogi seeding, and seed-budget exhaustion (`set_disproof_seed_budget(Some(1))`) still completing minimization. Measured `off` vs `certified`: `z076` (`345 ms` / `344 ms` cold, `131 ms` warm), `z010` (`1,273 ms` / `1,274 ms` cold, `773–775 ms` warm), `z206` default `off` (`116,966 ms`, `mate 43/49`, `min_visits=120,740`, `min_disproof_hits=3,033`) and `frontier-witness` `off` vs `certified` (`81,570 ms` vs `81,779 ms`, `seeded_disproofs=0`).
        - **Single-Attacker Binding & Verified Disproof Injection Guard (Items 2–3)**: Bound `SharedBounds::new(attacker: Color, use_dominance)` to a single attacker color (rejects mismatched colors); closed unverified public disproof setters and added `SharedBounds::record_verified_disproof` (isolated verification + regression tests rejecting fake finite/unbounded disproofs on mate positions).
        - **Root GHI, Graph Identity & Validation (`rep_deps` / `graph_model`, Item 4 + Re-review Items 1–2)**: Audited `my_depth == 0` structural invariant (`root_reps.is_empty()`), instrumented live cross-path `ghi_repairs`, bound `graph_model::GraphSharedBounds::for_graph(graph)` to exact graph structure (with cross-graph contamination regression tests), validated `soundness::graph_shape_ok` & `root < graph.kinds.len()` on all `graph_model` public APIs, and ran differential tests against `soundness::{reference_solve, mate_within}` across **3,847 graphs / 19,235 queries** (`GHI_COUNTEREXAMPLE` + mutations, `gen_ghi_biased`, cyclic/confluent/duplicate-edge random corpora, `total_ghi_repairs = 16,850`) with **0 FalseMate and 0 FalseNoMate**.
        - **`z076` Small-Problem Regression Explicitly Noted (Item 5)**: On `z076` (3 nominal / 9 strict), `guided` (`off`) takes `345 ms` cold (`refine_andor_ms = 125.60 ms`) and `131 ms` warm vs `legacy` `281 ms` cold (`64.51 ms`) and `70 ms` warm (`+61–64 ms`, `1.87x` warm), caused by `SharedBounds` / `ProofDag` indexing + `BoundedDfpn` startup/estimation overhead at `rem = 7` on a trivial 72-visit problem where `Solver::solve` finishes one IDDFS pass in `~64 ms`.
        - **`okamura-2004` Controlled Estimation Comparison (Item 6, `bench/results/okamura_est_compare.csv`, 30s `ProofDagOnly`)**: Measured actual search progression (`visits/s`, `nodes/s`, `max_depth`) and proof acquisition (`est_proofs_stored/s`, `/1k visits`) without using `frontier_hits` as speedup proof. Under default features, `F (d=3, b=1200, lazy=0)` stalls at **`94.9 visits/s`** (`max_depth=10`, `26.1 proofs/s`), whereas `lazy=1` (`G`) increases progression **5.65x** (`536.0 visits/s`, `max_depth=13`), and `B (d=1, b=300)` reaches **`14,118 visits/s`** (`max_depth=53`, **`522.3 proofs/s`**; `A d=3, b=0` hits `3M arena_cap` in `2.941s` at `893.1 MB` RSS with `0` proofs). Under `research-frontier-witness`, `F` remains stuck at `max_depth=10` (`182.6 visits/s` despite `12.56M` `frontier_hits`) while `G` reaches `891.9 visits/s` and `max_depth=26`.
   2. **Frontier / Estimation Cost Scaling (`okamura-2004`, `z027`, `z147`)**: >99% of search time in open-hand positions sits in deep/wide `estimate()` calls; track Codex adaptive estimation + cost-guided df-pn and add lazy estimation / `ProofDag` interior dominance in `BoundedDfpn` where helpful.
   3. **In-search `ProofPieces` registration (Phase C-2)**: incremental proof registration, hand-requirement calculation, safe USI solver reuse, and hardening `ProofPieces::insert*` against unverified proofs.
   4. **`DisproofPieces` & Pareto candidate management**: persistent path-independent disproof caching + multi-criteria candidate management per board.
   5. **Strict GHI & path-dependence verification (Phase E-3)**: integrate Muse's GHI testbed / SCC analysis (PR #8), confluence double-counting avoidance, full GHI separation.
   6. **`ProofDag` GC & memory cap enforcement (Phase F-2)**: fixed-capacity TT, `ProofDag` garbage collection, real `StopReason::MemoryBudget` enforcement, parallel portfolio with shared verified proofs, and long-mate shuko techniques.

## マージ統制（Merge Governance, 2026-12-03）

PR #83・#108 で独立レビュー完了前のマージが発生した。本節は再発防止のための必須手続きであり、自律ループ（autoloop）・OCG・Codex・AGY・Claude の全エージェントに例外なく適用される。

- **承認必須カテゴリ**: 意味論、合法手生成、詰み・不詰判定、最短性、一意性、履歴の扱い、証明書検証に関わる変更は、実装者と異なる主体による独立レビューの明示的承認がなければマージしてはならない。承認記録は PR 上に残し、対象コミット SHA を明示すること。
- **SHA 照合**: マージ直前に PR の head SHA を再取得し、承認記録の SHA と一致することを確認する。レビュー後にコミットが追加された場合、その承認は失効する。最新 HEAD を再検証し、新しい承認記録を得るまではマージしない。
- **マージ禁止条件**: 未承認、レビュー進行中、仕様未確定（未決定の P0／P1 を含む）、停止指示あり、明示的にマージ禁止とされた PR。これらに該当する場合は、いかなる自動化経路でもマージしてはならない。Unknown を不詰や検証成功として扱わない。
- **ゲート確認**: マージ前に承認記録・SHA・禁止条件を照合し、判定根拠を PR と Issue #36 に記録する。
- **マージ後**: main を再検証する。問題が発生した場合は後続統合を停止し、報告する。
