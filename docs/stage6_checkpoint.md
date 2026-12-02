# Stage 6 Research Checkpoint

- **Base Draft PR (Stage 5)**: https://github.com/attaka/rust-tsume/pull/15 (`phase-t-stage5` @ `588d45e`, stacked on PR #12 `phase-t-adaptive-estimation` @ `0ec5ff7`)
- **Stage 6 Branch**: `phase-t-stage6`

## Sub-stage Progress
- [x] **6.0**: Pushed `phase-t-stage5` (`588d45e`), created Draft PR #15, created `phase-t-stage6`.
- [x] **6.1**: Verified `z206` mismatch (`RootIsAndNodeIfChecked=true` flips root OR->AND in KH; with `false`, KH returns `mate` in 49p matching `rust-tsume`'s first 43 nominal plies verbatim — see `docs/stage6_1_z206_mismatch.md` & `bench/results/stage6_1_z206_check.csv`).
- [x] **6.2**: Fundamental search throughput optimization (`Board::kind_bb` + `peek_move_hashes`/`peek_board_hash`, compile-time `u128` bitboard tables + `BETWEEN_BB` sniper scan + O(1) `is_uchifuzume` fast rejects, stack `MoveList`, zero-alloc `order_checking_moves` / `build_delayed_evasions_into`, reusable `move_arena`/`child_arena` + `Copy` 64B `ChildState`, cache-line-split `Cluster { tags, slots }` + ARM64 `prfm` prefetch, single-pass `search_inner_loop`, `[profile.release]` thin LTO). 1T throughput: `okamura-2004` `455,970 -> 1,092,413 visits/s` (`1,127,801` 5s / `1,092,413` 30s), `floodgate_01` `212,063 -> 1,187,308 visits/s` (solved 1T in `1,905 ms`); all `floodgate_01..10` and `zuko_100_kotobuki` (1T `11.18 s`, 8T `4.77 s`) solved. See `bench/results/stage6_2_speedup_phase_t.csv` & `bench/results/stage6_2_speedup_heldout.csv`.
- [ ] **6.3**: Radical Phase S acceleration (fixed-memory `BoundedTtTable` in `src/shortest.rs`, `ProofDag` bound seeding, target `z206` `post_ms <= 4,000 ms`).
- [ ] **6.4**: `shtsume v1.2.6` source study (`sakui`, minimization, `mudaai`, `yozume`, GC) + 3-way matched benchmark.
- [ ] **6.5**: Adaptive DCE / `LemmaTable` / Muse-safe cycle disproof ablations (default OFF preserved).
- [ ] **6.6**: Long-mate hard problems (`okamura-2004`, `zuko_100_kotobuki` 611p minimization/verification, unsolved `hard_fg*`) & Stage 6 Draft PR.
