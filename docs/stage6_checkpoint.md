# Stage 6 Research Checkpoint

- **Base Draft PR (Stage 5)**: https://github.com/attaka/rust-tsume/pull/15 (`phase-t-stage5` @ `588d45e`, stacked on PR #12 `phase-t-adaptive-estimation` @ `0ec5ff7`)
- **Stage 6 Branch**: `phase-t-stage6`

## Sub-stage Progress
- [x] **6.0**: Pushed `phase-t-stage5` (`588d45e`), created Draft PR #15, created `phase-t-stage6`.
- [x] **6.1**: Verified `z206` mismatch (`RootIsAndNodeIfChecked=true` flips root OR->AND in KH; with `false`, KH returns `mate` in 49p matching `rust-tsume`'s first 43 nominal plies verbatim — see `docs/stage6_1_z206_mismatch.md` & `bench/results/stage6_1_z206_check.csv`).
- [ ] **6.2**: Fundamental search throughput optimization (`MoveList` stack allocation, bitboard piece-kind + precomputed attack tables, zero-malloc `TtSolver`, target `>= 1,000,000` visits/s 1T).
- [ ] **6.3**: Radical Phase S acceleration (fixed-memory `BoundedTtTable` in `src/shortest.rs`, `ProofDag` bound seeding, target `z206` `post_ms <= 4,000 ms`).
- [ ] **6.4**: `shtsume v1.2.6` source study (`sakui`, minimization, `mudaai`, `yozume`, GC) + 3-way matched benchmark.
- [ ] **6.5**: Adaptive DCE / `LemmaTable` / Muse-safe cycle disproof ablations (default OFF preserved).
- [ ] **6.6**: Long-mate hard problems (`okamura-2004`, `zuko_100_kotobuki` 611p minimization/verification, unsolved `hard_fg*`) & Stage 6 Draft PR.
