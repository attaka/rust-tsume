# Phase T Stage 6 Research Report: Throughput, Phase S Acceleration, `shtsume` Study, Adaptive Ablations, and Long-Mate Stress Tests

**Branch**: `phase-t-stage6` (stacked on Draft PR #15 `phase-t-stage5` @ `588d45e` -> PR #12 `phase-t-adaptive-estimation` @ `0ec5ff7`)  
**Machine**: macOS arm64, 8 GB RAM (`hw.memsize = 8589934592`)  
**Default configuration invariance**: Legacy `DfpnSolver` defaults (`use_tt_engine=false`, `RT_TT_DCE=0`, `RT_TT_DCE_ADAPTIVE=0`, `RT_TT_LEMMAS=0`, `RT_TT_LEMMAS_ADAPTIVE=0`, `RT_TT_CYCLE_RESOLVE=0`, `RT_TT_THREADS=1`) remain completely unchanged (`dfpn_default_configuration_is_unchanged` passes).

---

## 1. Executive Summary

| Sub-stage | Target | Outcome | Reference |
|---|---|---|---|
| **6.1** | KH vs `rust-tsume` `z206` mismatch | Root cause isolated: KH `RootIsAndNodeIfChecked=true` rejects already-checked tsume starts; setting `false` matches `rust-tsume`'s 49p strict / 43p nominal mate verbatim | [`docs/stage6_1_z206_mismatch.md`](stage6_1_z206_mismatch.md), [`stage6_1_z206_check.csv`](../bench/results/stage6_1_z206_check.csv) |
| **6.2** | `>= 1,000,000` visits/s `1T` search | **`1,092,413` vps (30s) / `1,127,801` vps (5s)** on `okamura-2004` (`2.4x` over 456k baseline), **`1,187,308` vps** on `floodgate_01` (`11.9 s -> 1.91 s` `1T`), **`3.53M–5.80M` vps** on `8T`; `11/11` `floodgate` + `zuko_100_kotobuki` solved on both `1T` (`11.18 s`) and `8T` (`4.77 s`) | [`stage6_2_speedup_phase_t.csv`](../bench/results/stage6_2_speedup_phase_t.csv), [`stage6_2_speedup_heldout.csv`](../bench/results/stage6_2_speedup_heldout.csv) |
| **6.3** | Phase S `z206` `post_ms <= 4,000 ms` | **`z206` `post_ms` dropped from `42,238 ms` (Stage 5 8T) -> `1,673 ms` (`1T`, `25.2x` speedup)**; all 7 solved `phase_t` problems verified (`pv_minimal=1`, `dag_ok=1`, `mudaai_ok=1`) on `1T` and `8T` (`sakui_ms` also `3.2–7.1x` faster via `make_move`/`MoveList`) | [`stage6_3_phase_s_1T.csv`](../bench/results/stage6_3_phase_s_1T.csv), [`stage6_3_phase_s_8T.csv`](../bench/results/stage6_3_phase_s_8T.csv) |
| **6.4** | `shtsume v1.2.6` study & 3-way match | Cloned/built/analyzed `shtsume v1.2.6`; **0 mate-vs-nomate contradictions** across all 23 positions (210 runs vs `KH 1.1.0` and `shtsume v1.2.6`); diagnosed `hard_fg*` `unknown` root cause (`hd==true` at root) | [`docs/stage6_4_shtsume_analysis.md`](stage6_4_shtsume_analysis.md), [`stage6_4_three_way.csv`](../bench/results/stage6_4_three_way.csv) |
| **6.5** | Adaptive DCE, Lemmas & cycle resolve | **All flags kept default OFF**. `RT_TT_CYCLE_RESOLVE=1` resolved **3/3** `hard_fg*` disproofs (`hard_fg01_minusR` `14.9s timeout -> 334 ms` on 8T / `2.20s` 1T, `hard_fg04_minusB` `1.93s` 8T, `hard_fg02_minusB` `142 ms` 1T) with zero contradictions; adaptive DCE/Lemmas remained neutral vs fast baseline | [`docs/stage6_5_algo_ablations.md`](stage6_5_algo_ablations.md), [`stage6_5_ablation_cycle.csv`](../bench/results/stage6_5_ablation_cycle.csv) |
| **6.6** | `zuko_100` & long-mate stress | `zuko_100_kotobuki` `ProofDagOnly` in **`6,299 ms` + `286 ms` post** (`24.07M` v, `8,687`-node strict `ProofDag`, `678 MiB` RSS); `okamura-2004` sustained **`976.22M` visits (`3.26M` vps)** over `300s` at `1.11 GiB` RSS (`1024 MiB` TT) | [`stage6_6_long_mates.csv`](../bench/results/stage6_6_long_mates.csv) |

---

## 2. Sub-Stage Details

### 2.1 Stage 6.1 — KH `z206` Discrepancy
- KH's `RootIsAndNodeIfChecked` defaults to `true`, which in USI mode treats a checked starting position as an opponent defense (`AND`) node (`nomate` in 2–3 ms).
- Re-running KH on `z206` with `setoption name RootIsAndNodeIfChecked value false` returns a 49-ply mate matching the first 43 nominal plies of `rust-tsume` verbatim (`docs/stage6_1_z206_mismatch.md`).

### 2.2 Stage 6.2 — Core Search & Movegen Throughput (`a00090b`)
Implemented in [`src/board.rs`](../src/board.rs), [`src/movegen.rs`](../src/movegen.rs), [`src/dfpn.rs`](../src/dfpn.rs), [`src/tt_dfpn.rs`](../src/tt_dfpn.rs), and `[profile.release]` (`lto = "thin"`, `codegen-units = 1`):
- Piece-kind bitboards (`Board::kind_bb`), incremental `peek_board_hash` / `peek_move_hashes`, compile-time `u128` ray/between/step LUTs, sniper pin detection (`slider_blockers_bb`), O(1) `is_uchifuzume` fast rejects, and stack-allocated `MoveList` replacing heap `Vec<Move>` on hot paths.
- 64-byte `Copy` `ChildState` in reusable arenas, cache-line-split `Cluster { tags: [u64; 8], slots: [TtSlot; 8] }`, ARM64 `prfm pldl1keep` prefetching, zero-`make_move` TT-hit probing, and single-pass fused `search_inner_loop`.
- **Result (`1T` `256 MiB`)**:
  - `okamura-2004`: `455,970 -> 1,092,413 visits/s` (30s) / `1,127,801 visits/s` (5s).
  - `floodgate_01..10` (`11/11` solved): total time `75.8 s -> 18.3 s` (`1T`), `26.2 s -> 10.7 s` (`8T`).
  - `zuko_100_kotobuki` (`256 MiB`): solved in **`11,182 ms` (`1T`) / `4,773 ms` (`8T`)**.

### 2.3 Stage 6.3 — Phase S (`BoundedTtDfpn`) & Verifier Fastpaths (`a798a9b`)
Post-Stage-6.2 profiling showed legacy Phase S (`BoundedDfpn` cloning 408B `Board`s into `Vec<BNode>`, running recursive `bounded_estimate(3, 1200)`, plus `legal_moves` in `proof.rs` and `sakui.rs`) took `5,580 ms` on `z206` and `6,879 ms` on `z147`.
- Created [`src/shortest_tt.rs`](../src/shortest_tt.rs) (`BoundedTt` 8-way cache-line-split TT + stack/arena `BoundedTtDfpn` with `make_move`/`unmake_move`, `!hd`-only disproof caching, and root cycle disproof soundness), replacing legacy `BoundedDfpn` in [`src/shortest.rs`](../src/shortest.rs).
- Converted strict DAG checkers/indexers ([`src/proof.rs`](../src/proof.rs)) and composed-line verification ([`src/sakui.rs`](../src/sakui.rs)) to `make_move`/`unmake_move` and stack `MoveList`.
- **Full + `sakui` (`verify_full_sakui`, `--deadline-ms 120000 --sakui-budget 50000`)**:

| Problem (`stated`) | Stage 5 (`8T` `post_ms` / `sakui_ms`) | Stage 6.3 (`1T` `post_ms` / `sakui_ms`) | Stage 6.3 (`8T` `post_ms` / `sakui_ms`) | Nominal (`pv_min`, `dag`, `mudaai`) |
|---|---:|---:|---:|---|
| `z027` (`11`) | `3,223` / `5,324 ms` | **`136`** / `1,432 ms` | `150` / `1,444 ms` | `11p` (`1, 1, 1`) |
| `z147` (`7`) | `11,778` / `26 ms` | **`1,115`** / `23 ms` | `1,151` / `22 ms` | `7p` (`1, 1, 1`) |
| **`z206` (`43`)** | `42,238` / `45,852 ms` | **`1,673`** / `11,290 ms` | **`1,677`** / `11,459 ms` | **`43p`** (`1, 1, 1`) |
| `z010` (`19`) | `351` / `3,684 ms` | **`53`** / `522 ms` | `86` / `518 ms` | `19p` (`1, 1, 1`) |
| `muso_030` (`29`) | `10,018` / `13,868 ms` | **`117`** / `2,864 ms` | `127` / `2,943 ms` | `29p` (`1, 1, 1`) |
| `toybox_01` (`3`) | `61` / `0 ms` | **`19`** / `0 ms` | `46` / `0 ms` | `3p` (`1, 1, 1`) |
| `toybox_03` (`11`) | `990` / `2,105 ms` | **`20`** / `656 ms` | `28` / `667 ms` | `11p` (`1, 1, 1`) |

### 2.4 Stage 6.4 — `shtsume v1.2.6` Study & 3-Way Comparison (`41ee7a2`)
- Full source analysis in [`docs/stage6_4_shtsume_analysis.md`](stage6_4_shtsume_analysis.md) covering `nevasion.c` `mudaai` classification, `make_tree` + `bns_plus` post-search / `yozume` probing, `ntbase.c` parity/protect-aware `tbase_gc`, and `nusi.c` timeout behavior.
- Across all 23 positions (`stage6_4_three_way.csv`), `rust-tsume`, `KH 1.1.0` (`RootIsAndNodeIfChecked=false`), and `shtsume v1.2.6` showed **0 verdict contradictions**. `rust-tsume` outperformed single-threaded `shtsume` across `z027` (`351 vs 560 ms` `1T`), `z206` (`71 vs 86 ms` `8T`), and wide `floodgate` positions (`fg01` `674 ms` `8T` vs `10,639 ms`). `shtsume` excelled on `zuko_100_kotobuki` (`404 ms` `lv0`) via baked-in `mudaai` evasion pruning, though its `tsearchpv_update_and` emitted a non-minimax shorter defence line (`7p` vs `29p`) on `muso_030_shinkyoku`.

### 2.5 Stage 6.5 — Adaptive & Cycle-Resolution Ablations (`b19efec`)
Full details in [`docs/stage6_5_algo_ablations.md`](stage6_5_algo_ablations.md):
- **`RT_TT_DCE_ADAPTIVE=1` & `RT_TT_LEMMAS_ADAPTIVE=1`**: Keep `false` by default. Adaptive gating eliminated shallow regressions (`okamura` `32.42M` vs `32.40M`, `z027` `289 vs 295 ms`) while losing fixed DCE/Lemma wins on `zuko_100_kotobuki` (`9.58s` fixed DCE / `8.79s` fixed Lemmas vs `14.33s` baseline).
- **`RT_TT_CYCLE_RESOLVE=1`**: **Major win** resolving subtree-internal `dn == 0` cycle dependencies safely without storing external-ancestor `hd=true` cycles in TT. Turned all 3 `hard_fg*` positions into `nomate` (`hard_fg01_minusR`: `14.9s` timeout -> `334 ms` `8T` / `2,204 ms` `1T`; `hard_fg04_minusB`: `8.71s -> 5.49s` `1T`, `4.45s -> 1.93s` `8T`; `hard_fg02_minusB`: `144 ms -> 142 ms` `1T`, `79 ms` `8T`) with `18/18` mates intact. Proposed for default promotion in a follow-up PR after independent review.

### 2.6 Stage 6.6 — Long-Mate & Hard-Problem Stress Runs (`1024 MiB`, `8T`)
CSV: [`bench/results/stage6_6_long_mates.csv`](../bench/results/stage6_6_long_mates.csv)

| Problem | Mode / Config | Deadline | Outcome (`verdict`, `pvlen`, `bound`) | Timing & Throughput | Memory / DAG |
|---|---|---:|---|---|---|
| `zuko_100_kotobuki` | `proof_dag_only` | `60s` | **`mate` (`635p`, strict `635`)** | `proof=6,299 ms`, `post=286 ms`, `3.82M vps` (`24.07M` v) | `ProofDag`: `8,687` nodes (`460,896 B`), `678 MiB` RSS |
| `zuko_100_kotobuki` | `full` (minimization + `mudaai`) | `240s` | Initial `635p` (`6,361 ms`) -> reached 240s deadline (`min_iters=3`, `290.48M` bounded visits, `bound=635`, `has_exact_dag=1`) | `3.87M vps` initial, `233.7 s` narrowing | `ProofDag`: `9,379` nodes (`466,332 B`), `863 MiB` RSS |
| `hard_fg01_minusR` | `default` vs **`cycle_resolve`** | `120s` | `unknown` (`5,375 ms`, `37.6M` v) -> **`nomate` (`1,371 ms`, `6.03M` v)** | `7.00M` / `4.40M vps` | `661` / `910 MiB` RSS |
| `hard_fg02_minusB` | `default` vs **`cycle_resolve`** | `120s` | **`nomate` (`78 ms`)** / **`nomate` (`80 ms`)** | `4.41M` / `4.43M vps` | `1,039` / `1,085 MiB` RSS |
| `hard_fg04_minusB` | `default` vs **`cycle_resolve`** | `120s` | `unknown` (`4,257 ms`, `16.2M` v) -> **`nomate` (`1,051 ms`, `3.98M` v)** | `3.80M` / `3.79M vps` | `1,145` / `1,156 MiB` RSS |
| `okamura-2004` | `proof_dag_only` | `300s` | `unknown` (`depth=96`, `16,623,627` TT entries) | **`976,220,928` visits (`3.26M vps`)** | `1,159 MiB` RSS (within 8 GB host) |

---

## 3. Verification Gates & Reproduction

```bash
# Unit & integration test gates (both feature matrices)
cargo test --all-targets
cargo test --all-targets --features research-frontier-witness

# Format & lint on all Stage 6 modified files
rustfmt --check src/board.rs src/movegen.rs src/dfpn.rs src/tt_dfpn.rs \
  src/proof.rs src/sakui.rs src/shortest.rs src/shortest_tt.rs \
  tests/fastpath_tests.rs tests/tt_dfpn_tests.rs examples/bench_one.rs

# Release binaries & benchmarks
cargo build --release --example bench_one --example verify_full_sakui
python3 bench/run_stage6_2_speedup.py
RT_TT_THREADS=1 ./target/release/examples/verify_full_sakui \
  --problems bench/problems_phase_t.tsv --skip okamura-2004 \
  --deadline-ms 120000 --sakui-budget 50000 --out bench/results/stage6_3_phase_s_1T.csv
python3 bench/run_stage6_4_three_way.py
python3 bench/run_stage6_5_ablations.py
python3 bench/run_stage6_6_long_mates.py
```

### Open Next Steps Beyond Stage 6
1. Promote `RT_TT_CYCLE_RESOLVE=1` to default after independent Codex review.
2. Parallelize `BoundedTtDfpn` / route `sakui::verify_sakui_with_budget` through `BoundedTt` to tackle `zuko_100_kotobuki` `<= 609p` minimization and cut `z206` `sakui_ms` (`11.3 s` -> sub-second).
3. Continue investigating `okamura-2004` (59 plies in `976M` visits / 300s; needs stronger proof-hand generalization or parallel `LemmaTable` sharing on open-board positions).
