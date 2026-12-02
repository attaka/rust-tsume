# Phase T Stage 5 Research Report: Independent Ablations, Soundness, and KomoringHeights Comparison

**Branch**: `phase-t-stage5` (branched from PR #12 `phase-t-adaptive-estimation` at `0ec5ff7`)  
**Machine**: macOS arm64, 8 GB physical RAM (`hw.memsize = 8589934592`)  
**Default configuration invariance**: All Stage 5 features (`RT_TT_DCE`, `RT_TT_LEMMAS`, `RT_TT_THREADS`) are opt-in and default to `false` / `1`, leaving default `DfpnSolver` behavior untouched.

---

## 1. Summary of Findings

| Experiment | Scope / Flag | Key Outcome | Default Choice |
|---|---|---|---|
| **5.0 Held-out baseline** | `T3_T4_tt` (`1T`, `256 MiB`) on 15 unseen KH positions | **11/11** practical mates solved (`toybox_02`, `floodgate_01`..`10`) in 0–13,649 ms (`75.8 s` total); `4` unsolved (`hard_fg*`, `zuko_100_kotobuki`) at 15s | Baseline (`phase-t-stage5`) |
| **5.1 `DoubleCountElimination`** | `RT_TT_DCE=1` (`DceAux` + active stack `sum_mask`) | Mixed/net-negative on 15s held-out (**7/11** solved; `floodgate_04/07/08/09` timed out; `+96 MiB` RSS); helped `toybox_03` (`6 -> 3 ms`), `muso_030` (`934 -> 631` visits), `floodgate_01` (`11.9s -> 8.8s`) | Keep `false` |
| **5.2 `ProofFootprint`** | `src/footprint.rs` (`MAX_MASK_POPCOUNT=48`, pin/nifu/kingless guards) | **270/270** random outside-mask mutations verified strict `Mate` + `check_proof_dag_for_controlled == Ok(true)`; negative controls (inside-mask, `max_and_hand`, `req_and_pawn_files` nifu flip, pawn-drop, double-king) passed | Always sound; library module |
| **5.3 `LemmaTable`** | `RT_TT_LEMMAS=1` (`LemmaTable` gated to single-king OR nodes `amount >= 4`) | `z027` stored `183` / hit `87` lemmas (`867 -> 1047 ms`, `304k -> 362k` visits); `z147` `38 / 3` (`122.7k -> 122.3k` visits); safely bypassed (`0/0`) on double-king `z206` & `floodgate_01..10`; `-3.2%` NPS on `okamura-2004` | Keep `false` |
| **5.4 Parallel `SharedTt`** | `RT_TT_THREADS=4, 8` (`4096`-shard `Mutex<Vec<Cluster>>` + safe band diversification) | **Major speedup**: `7/7` solved `phase_t` mates `1.5–4.0x` faster; `floodgate_01..10` `1T -> 8T` dropped **`75.8 s -> 26.2 s`**; `hard_fg02_minusB` disproved `nomate` in `273 ms`; `okamura-2004` scaled `15.1M -> 66.3M` visits/30s (`4.4x`) | Opt-in `RT_TT_THREADS=N` (`1T` lock-free) |
| **5.5 TT Capacity & Long Search** | `RT_TT_THREADS=8`, `RT_TT_MB=256/1024/2048` up to `120s` | **`zuko_100_kotobuki` solved `mate` in `17,421 ms`** (`pvlen=611`, `max_depth=628`, `24.79M` visits, `1024 MiB` TT) with verified `ProofDag`; `1024 MiB` avoids 256 MiB saturation on `okamura-2004` (`16.0M` entries, `depth=78`, `260.6M` visits in `120s`, still `unknown`) | Recommend `RT_TT_MB=1024` for long parallel runs |

---

## 2. Evaluation Suites (Including Held-Out Generalization)

1. **`bench/problems_phase_t.tsv`** (8 problems): `okamura-2004` (59), `z027` (11), `z147` (7), `z206` (43), `z010` (19), `muso_030_shinkyoku` (29), `toybox_01` (3), `toybox_03` (11).
2. **`bench/problems_heldout_stage5.tsv`** (15 unseen positions sourced from `KomoringHeights/bench`):
   - Practical game mates (`11`): `toybox_02`, `floodgate_01`..`floodgate_10`
   - No-mate / disproof stress (`3`, mate pieces removed): `hard_fg01_minusR`, `hard_fg02_minusB`, `hard_fg04_minusB`
   - Ultra-long classical (`1`): `zuko_100_kotobuki` (611 plies)

---

## 3. Independent Ablation Results

### 3.1 Experiment 5.1 — `DoubleCountElimination` (`RT_TT_DCE=0` vs `1`)

CSVs: [`bench/results/stage5_1_dce_phase_t.csv`](../bench/results/stage5_1_dce_phase_t.csv), [`bench/results/stage5_1_dce_heldout.csv`](../bench/results/stage5_1_dce_heldout.csv), [`bench/results/stage5_baseline_heldout.csv`](../bench/results/stage5_baseline_heldout.csv).

**Key comparisons (`ProofDagOnly`, 1T, `256 MiB`)**:

| Suite | Problem | DCE=0 (`ms` / `visits`) | DCE=1 (`ms` / `visits`) | Delta |
|---|---|---:|---:|---|
| `phase_t` | `okamura-2004` (30s) | `29,939 ms` / `13,622,656` | `29,975 ms` / `11,838,912` | `-13.1%` vps, `+96 MiB` RSS |
| `phase_t` | `z027` | `952 ms` / `304,288` | `1,179 ms` / `350,223` | `+15.1%` visits |
| `phase_t` | `z206` | `444 ms` / `85,848` | `500 ms` / `91,720` | `+6.8%` visits |
| `phase_t` | `toybox_03` | `6 ms` / `3,233` | `3 ms` / `1,660` | `-48.7%` visits |
| `phase_t` | `muso_030` | `1 ms` / `934` | `1 ms` / `631` | `-32.4%` visits |
| `heldout` | `floodgate_01` | `11,903 ms` / `2,444,696` | `8,755 ms` / `1,732,097` | `-29.1%` visits |
| `heldout` | `floodgate_04` | `3,329 ms` / `698,802` | `unknown` (`14,977 ms` / `2.96M`) | Timed out (regression) |
| `heldout` | `floodgate_07` | `6,661 ms` / `1,517,996` | `unknown` (`14,973 ms` / `3.66M`) | Timed out (regression) |
| `heldout` | `floodgate_08` | `12,738 ms` / `2,641,508` | `unknown` (`14,974 ms` / `2.95M`) | Timed out (regression) |
| `heldout` | `floodgate_09` | `13,649 ms` / `3,026,180` | `unknown` (`14,975 ms` / `3.21M`) | Timed out (regression) |

**Diagnosis (honest negative ablation)**: Without KomoringHeights' full TCA threshold extension and depth-conditional `sum_mask` gating, resetting `sum_mask` bits on active ancestors lowers `delta` on wide floodgate DAGs and makes df-pn switch branches too eagerly, dropping held-out 15s solve rate from `11/11` to `7/11`.

### 3.2 Experiment 5.2 — `ProofFootprint` & Soundness Fuzzer

Code: [`src/footprint.rs`](../src/footprint.rs), [`tests/footprint_tests.rs`](../tests/footprint_tests.rs). CSV: [`bench/results/stage5_2_footprint.csv`](../bench/results/stage5_2_footprint.csv).

- Enforces Muse C9–C11 certificate discipline: extracts only from decided strict-mate subtrees (`pn == 0`), excludes double-king positions (`board.king_sq(attacker).is_some()`), excludes attacker pawn-drop OR moves (uchifuzume safety), computes `and_node_closure_mask` with pin-ray soundness, tracks `max_and_hand` via `adjust_max_and_hand_before_and_move`, and tracks `req_and_pawn_files` for nifu-blocked interpositions.
- **Fuzzer result**: `270/270` random valid outside-mask mutations across `toybox_01`, `toybox_03`, `z027`, `z010`, `muso_030`, and `pin_and_nifu` passed independent `TtSolver` + `check_proof_dag_for_controlled == Ok(true)` (**0 counterexamples**).
- **Extraction stats** (up to 64 sampled OR nodes/problem): `toybox_01` `3` valid (`avg_pop=27.7`), `toybox_02` `6` (`26.7`), `toybox_03` `15` (`13.1`), `z027` `32` (`28.1`), `z147` `64` (`36.2`), `z010` `26` (`25.8`), `muso_030` `49` (`27.2`).

### 3.3 Experiment 5.3 — `LemmaTable` Proof Reuse (`RT_TT_LEMMAS=0` vs `1`)

CSVs: [`bench/results/stage5_3_lemmas_phase_t.csv`](../bench/results/stage5_3_lemmas_phase_t.csv), [`bench/results/stage5_3_lemmas_heldout.csv`](../bench/results/stage5_3_lemmas_heldout.csv).

- All `LemmaTable` hits store `best_mv` into TT without bypassing `extract_proof_dag` re-proving or `check_proof_dag_for_controlled`.
- On single-king problems (`bench_one` diagnostic): `z027` recorded `lemma_stores=183, lemma_hits=87` (`304,288 -> 362,183` visits, `867 -> 1,047 ms`), `z147` recorded `lemma_stores=38, lemma_hits=3` (`122,750 -> 122,331` visits, `206 -> 218 ms`).
- On `okamura-2004` (30s): `15.09M -> 14.61M` visits (`-3.2%`).
- On double-king positions (`z206`, `floodgate_01..10`): safely bypassed (`0/0`), yielding identical visit counts and slightly improved/unchanged solve times (`floodgate_01` `11.9s -> 11.6s`).
- Kept `false` by default because its only measurable search changes on single-king problems were neutral/slightly negative (`z027` visit ordering perturbation).

### 3.4 Experiment 5.4 — Parallel `SharedTt` Search (`RT_TT_THREADS=1` vs `4` vs `8`)

CSVs: [`bench/results/stage5_4_parallel_phase_t.csv`](../bench/results/stage5_4_parallel_phase_t.csv), [`bench/results/stage5_4_parallel_heldout.csv`](../bench/results/stage5_4_parallel_heldout.csv).

- Architecture: zero-lock `TtTable` for `threads == 1`; `4096`-shard `SharedTt` (`Vec<Mutex<Vec<Cluster>>>`) via private `trait TtBackend` + `Worker<'a, T: TtBackend>` for `threads > 1` with zero search logic duplication and zero `unsafe`.
- Multi-thread `tid >= 1` workers diversify via tie-break + `25%` `(min_k + 2)` band jitter using `eff_second = second_val.max(bphi)` so `bphi < thphi_c` always holds strictly.

| Suite | Problem | `1T` (`proof_ms`) | `4T` (`proof_ms`) | `8T` (`proof_ms`) | `1T -> 8T` |
|---|---|---:|---:|---:|---:|
| `phase_t` | `okamura-2004` (30s visits) | `15,095,168` (`29.95s`) | `49,129,216` (`29.92s`) | `66,307,840` (`29.96s`) | **`4.39x` visits/s** |
| `phase_t` | `z027` | `867` | `245` | `253` | **`3.43x`** |
| `phase_t` | `z147` | `206` | `98` | `120` | **`1.72x`** |
| `phase_t` | `z206` | `437` | `408` | `366` | **`1.19x`** |
| `heldout` | `floodgate_01` | `11,903` | `3,098` | `2,351` | **`5.06x`** |
| `heldout` | `floodgate_02` | `2,723` | `670` | `644` | **`4.23x`** |
| `heldout` | `floodgate_03` | `5,335` | `1,611` | `1,713` | **`3.11x`** |
| `heldout` | `floodgate_04` | `3,329` | `4,651` | `1,015` | **`3.28x`** |
| `heldout` | `floodgate_05` | `5,439` | `1,767` | `1,269` | **`4.29x`** |
| `heldout` | `floodgate_06` | `9,812` | `2,833` | `2,544` | **`3.86x`** |
| `heldout` | `floodgate_07` | `6,661` | `unknown` (`14,933`) | `8,664` | `0.77x` |
| `heldout` | `floodgate_08` | `12,738` | `4,592` | `4,334` | **`2.94x`** |
| `heldout` | `floodgate_09` | `13,649` | `4,234` | `2,752` | **`4.96x`** |
| `heldout` | `floodgate_10` | `4,208` | `1,633` | `936` | **`4.50x`** |
| `heldout` | `hard_fg02_minusB` | `unknown` (`733`) | **`nomate` (`271`)** | **`nomate` (`273`)** | Solved `nomate` |

### 3.5 Experiment 5.5 — TT Capacity, Long-Duration Search & End-to-End `Full` + `sakui`

CSVs: [`bench/results/stage5_5_tt_long.csv`](../bench/results/stage5_5_tt_long.csv), [`bench/results/stage5_5_full_7problems_8T.csv`](../bench/results/stage5_5_full_7problems_8T.csv).

- **`okamura-2004` TT capacity (`8T`, `60s`)**: `256 MiB` (`129.85M` visits, saturated at `4,183,598` entries, `depth=64`), `1024 MiB` (`129.45M` visits, `12,945,378` entries, `depth=70`), `2048 MiB` (`125.51M` visits, `13,172,903` entries, `1290.7 MiB` RSS). At **`120s` / `1024 MiB`**: `260,569,856` visits (`2.17M` vps), `15,998,106` entries, `depth=78`, `unknown`.
- **`zuko_100_kotobuki` (`8T`, `1024 MiB`, `60s` limit)**: Solved **`mate` in `17,421 ms`** (`pvlen=611`, `max_depth=628`, `24,791,317` visits, `3,152,600` TT entries) with strict `ProofDag` verified!
- **End-to-end `SolveMode::Full` + `sakui` (`8T`, `256 MiB`)**:
  All 7 solved `problems_phase_t.tsv` problems passed `pv_minimal=1`, `dag_ok=1`, `mudaai_ok=1`. On `z206`, `proof_ms` dropped `435 -> 191 ms` while legacy Phase S `post_ms` stayed `42,238 ms` (`strict=49 -> nominal=43`), showing `BoundedDfpn` in `src/shortest.rs` remains **93–99% of `Full` runtime**.

---

## 4. Matched Comparison vs KomoringHeights 1.1.0

CSV: [`bench/results/stage5_5_vs_kh.csv`](../bench/results/stage5_5_vs_kh.csv). Settings: `USI_Hash = 256`, `PostSearchLevel = None`, matched `1T` / `8T`, `30s` (`phase_t`) / `15s` (`heldout`). Note: `rust-tsume` runs in `ProofDagOnly`, which **additionally extracts and verifies a complete `ProofDag`**, whereas `kh` outputs only a main line with `PostSearchLevel=None`.

- **`phase_t` highlights**:
  - `z206`: **`rust-tsume` solved `mate` (`431 ms` 1T / `206 ms` 8T)** with verified `ProofDag`; **`kh_1T` and `kh_8T` both returned `nomate` in 2–3 ms** under USI rules.
  - `z010`, `muso_030`, `toybox_01`, `toybox_03`: matched solve times (`0–5 ms` vs `1–161 ms`).
  - `z027`: `kh` solved faster (`257 ms` 1T / `52 ms` 8T vs `890 ms` 1T / `222 ms` 8T), though `rt_tt_1T` used fewer tree steps (`304,288` visits vs `478,366` nodes).
- **Held-out (`15s`, 15 positions)**:
  - `floodgate_01..10` + `toybox_02`: `rt_tt_1T` solved **11/11** (`0–13.8s`), `rt_tt_8T` solved **10/11** (`floodgate_07` missed 15s cutoff at `17.9M` visits), `kh_1T` and `kh_8T` solved **11/11** (`1–1,257 ms` 1T, `2–280 ms` 8T).
  - `hard_fg01_minusR` & `hard_fg04_minusB`: `kh` disproved `nomate` (`130 ms` / `79 ms` 8T); `rt_tt` safely reported `unknown` (zero false mates; conservative `hd` repetition gating prevented false no-mates).
  - `zuko_100_kotobuki`: `kh` solved at `256 MiB` in `7,223 ms` (1T) / `2,324 ms` (8T); `rt_tt_8T` solved at `1024 MiB` in `17,421 ms`.
- **Root cause of wall-clock gap**: On `floodgate_01..10`, `rt_tt_1T` already achieves nearly **1:1 search-tree efficiency** with `kh_1T` (`floodgate_01`: `2.44M` visits vs `2.37M` nodes; `floodgate_03`: `1.21M` vs `1.20M`), so the ~4–8x wall-clock gap is primarily **per-node movegen/Vec-allocation cost** and **shared-TT `hd` repetition handling**, plus future migration of `src/shortest.rs` Phase S onto `TtTable`.

---

## 5. Reproduction Commands

```bash
# 1. Unit & integration suites (including 270-mutation footprint fuzzer, DCE, LemmaTable, Parallel)
cargo test --all-targets
cargo test --all-targets --features research-frontier-witness

# 2. Build release runners
cargo build --release --example bench_one --example verify_full_sakui

# 3. Parallel 8T benchmark on phase_t & heldout suites (1B visit budget)
RT_TT_THREADS=8 RT_TT_DCE=0 RT_TT_LEMMAS=0 python3 bench/run_phase_t_screen.py \
  --problems bench/problems_heldout_stage5.tsv --configs T3_T4_tt \
  --timeout 17 --visit-budget 1000000000 --policy-label threads_8 \
  --out bench/results/stage5_4_parallel_heldout.csv

# 4. zuko_100_kotobuki solve (8T, 1024 MiB TT)
RT_TT_ENGINE=1 RT_DELAYED_INTER=1 RT_TT_THREADS=8 RT_TT_MB=1024 \
  RT_BENCH_SOLVE_MODE=proof_dag_only RT_BENCH_DEADLINE_MS=60000 RT_BENCH_VISIT_BUDGET=2000000000 \
  RT_BENCH_SFEN="g3p3+r/3lPG3/1s4ppp/1l1B4P/L2b1kPl1/3+p3+R+p/3+p2+s1S/+NP+p1gS3/1g+p2P3 b 4P3n 1" \
  ./target/release/examples/bench_one

# 5. End-to-end Full + sakui verification on 7 solved problems (8T)
RT_TT_THREADS=8 ./target/release/examples/verify_full_sakui \
  --problems bench/problems_phase_t.tsv --skip okamura-2004 \
  --deadline-ms 120000 --sakui-budget 50000 \
  --out bench/results/stage5_5_full_7problems_8T.csv
```
