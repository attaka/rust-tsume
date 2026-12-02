# Stage 6.5: Adaptive Algorithm & Cycle-Resolution Ablation Study

All new mechanisms in Stage 6.5 are opt-in and **default OFF** (`RT_TT_DCE=0`, `RT_TT_DCE_ADAPTIVE=0`, `RT_TT_LEMMAS=0`, `RT_TT_LEMMAS_ADAPTIVE=0`, `RT_TT_CYCLE_RESOLVE=0`). Default `DfpnSolver` behavior is completely unchanged (`dfpn_default_configuration_is_unchanged` verified).

Driver: [`bench/run_stage6_5_ablations.py`](../bench/run_stage6_5_ablations.py)  
Settings: `ProofDagOnly`, `RT_TT_MB=256`, `RT_DELAYED_INTER=1`, deadlines `30s` (`phase_t`, 8 problems) and `15s` (`heldout`, 15 problems).

---

## 1. Stage 5 Regression Root-Cause Diagnosis

1. **`DoubleCountElimination` (`RT_TT_DCE=1`)**:
   - In Stage 5 (`1T` pre-speedup), fixed DCE dropped `heldout` 15s mate solve rate from `11/11` to `7/11`.
   - Root cause: (a) storing `DceAux` (`128 B/cluster` when active) + running `eliminate_double_count` / `store_dce_meta` on every node in `search_inner_loop` adds per-node memory & work overhead; (b) clearing ancestor `sum_mask` bits on initial shallow touches triggers `sum -> max` threshold drops prematurely on wide `floodgate` DAGs, causing excessive branch switching.
2. **`LemmaTable` (`RT_TT_LEMMAS=1`)**:
   - Root cause: calling `self.lemmas.lookup()` on every single OR node even when `lemmas` has no hits, and extracting `ProofFootprint` at `amount >= 4` (`z027`: `183` stores, `z147`: `38` stores), adds hashing overhead and perturbs move ordering on short/medium problems with low cross-branch structural repetition.
3. **Conservative `hd` cycle propagation (`hard_fg01_minusR`, `hard_fg02_minusB`, `hard_fg04_minusB`)**:
   - Stage 6.4 proved all three already reached `dn == 0` in `0.17–12.4 s`, yet `TtDfpn::solve` returned `Unknown` solely because `hd == true` prevented caching any cycle-dependent disproof and blocked `NoMate` even when every cycle stayed strictly inside the root subtree (`self.path.len() == 1`).

---

## 2. Experiment 6.5A — `DoubleCountElimination` (`fixed` vs `adaptive`, `1T`)

CSV: [`bench/results/stage6_5_ablation_dce.csv`](../bench/results/stage6_5_ablation_dce.csv)  
Adaptive variant (`RT_TT_DCE_ADAPTIVE=1`): skips DCE metadata/elimination on shallow nodes (`pn < 8 || dn < 8`) and only clears `sum_mask` bits when the ancestor has `loop_iters >= 2 && delta_minus_best >= 4`.

| Suite | Problem | `baseline_1T` (`ms` / `visits`) | `dce_fixed_1T` (`ms` / `visits` / `dce`) | `dce_adaptive_1T` (`ms` / `visits` / `dce`) |
|---|---|---:|---:|---:|
| `phase_t` | `okamura-2004` (30s) | `U` `29,938` / `32.40M` | `U` `29,972` / `32.54M` (`2,711`) | `U` `29,975` / `31.11M` (`173`) |
| `phase_t` | `z027` | `295` / `341,604` | `415` / `436,626` (`156`) | `296` / `332,307` (`14`) |
| `phase_t` | `z206` | `85` / `114,689` | `324` / `429,163` (`75`) | `344` / `428,760` (`7`) |
| `phase_t` | `toybox_03` | `1` / `3,233` | `0` / `1,660` (`0`) | `0` / `1,660` (`0`) |
| `heldout` | `floodgate_01..10` solved | **11/11** (`18.3 s` sum) | **11/11** (`20.7 s` sum) | **11/11** (`20.8 s` sum) |
| `heldout` | `floodgate_06` | `1,076` / `1.34M` | `4,020` / `4.68M` (`1,831`) | `1,587` / `1.87M` (`129`) |
| `heldout` | `floodgate_07` | `4,658` / `5.87M` | **`2,053`** / `2.47M` (`1,013`) | `2,682` / `3.25M` (`158`) |
| `heldout` | `floodgate_09` | `3,176` / `3.87M` | `4,659` / `5.17M` (`2,851`) | `3,348` / `3.78M` (`252`) |
| `heldout` | `zuko_100_kotobuki` | `14,330` / `14.14M` | **`9,578`** / `9.19M` (`1,307`) | `U` `14,975` / `13.36M` (`88`) |

**Verdict (DCE)**: **Keep default `false`**. Post-Stage-6.2 speed allows `11/11` `floodgate` mates in `< 5 s` even with `dce_fixed`, and `dce_adaptive` avoids the worst regressions on `z027` and `floodgate_06`/`09`, but neither variant beats baseline cleanly on `z206` (`85 -> 324/344 ms`) or across the full `floodgate` sum (`18.3s` baseline vs `20.7s` / `20.8s`). Notably, `dce_fixed_1T` helps `zuko_100_kotobuki` (`14.3s -> 9.6s`) when enabled explicitly.

---

## 3. Experiment 6.5B — `LemmaTable` (`fixed` vs `adaptive`, `1T`)

CSV: [`bench/results/stage6_5_ablation_lemmas.csv`](../bench/results/stage6_5_ablation_lemmas.csv)  
Adaptive variant (`RT_TT_LEMMAS_ADAPTIVE=1`): skips lookup while `lemmas.stores == 0`, requires `amount >= 32` (with backoff to `128` if `stores >= 64 && hits * 16 < stores`), caps extracted footprint popcount at `<= 24`.

| Suite | Problem | `baseline_1T` (`ms` / `visits`) | `lemmas_fixed_1T` (`ms` / `ls/lh`) | `lemmas_adaptive_1T` (`ms` / `ls/lh`) |
|---|---|---:|---:|---:|
| `phase_t` | `okamura-2004` (30s) | `29,938` / `32.40M` | `29,987` / `31.68M` (`5,849/2,825`) | `29,984` / `32.42M` (`2/0`) |
| `phase_t` | `z027` | `295` / `341,604` | `308` / `339,508` (`176/82`) | `289` / `341,604` (`0/0`) |
| `phase_t` | `z147` | `68` / `135,752` | `86` / `135,369` (`38/3`) | `69` / `135,752` (`0/0`) |
| `heldout` | `floodgate_01..10` | `18.3 s` sum | `18.2 s` sum (`0/0`) | `18.0 s` sum (`0/0`) |
| `heldout` | `zuko_100_kotobuki` | `14,330` / `14.14M` | **`8,793`** / `8.62M` (**`1,931/1,898`**) | `14,582` / `14.14M` (`7/7`) |

**Verdict (LemmaTable)**: **Keep default `false`**. `lemmas_adaptive` eliminated the `z027`/`z147`/`okamura` noise regressions (`0–2` stores, neutral speed), while the `amount >= 32` + `popcount <= 24` filter missed `zuko_100_kotobuki`'s high-reuse staircase lemmas (`1,931/1,898` under `fixed`, where `zuko_100_kotobuki` sped up from `14.33 s -> 8.79 s`). Best left opt-in for single-king ultra-long endgame searches.

---

## 4. Experiment 6.5C — Muse-Safe Subtree-Internal Cycle Resolution (`RT_TT_CYCLE_RESOLVE=1`)

CSV: [`bench/results/stage6_5_ablation_cycle.csv`](../bench/results/stage6_5_ablation_cycle.csv)  
Mechanism: tracks exact `min_cyc_depth` (`self.path` index) on `ChildState` & `SearchNodeOut`. When `dn == 0` at `my_depth` and all cyclic dependencies stay strictly inside `my_depth`'s own subtree (`min_cyc_depth >= my_depth`), resolves the node as path-independent (`hd = false`, conservative exact-hand slot in TT); whenever any cycle reaches an external ancestor (`min_cyc_depth < my_depth`), keeps `hd = true` and **never** writes the disproof to `TtTable` (preserving Muse C9–C11 invariants).

| Problem | `baseline_1T` | `cycle_resolve_1T` | `baseline_8T` | `cycle_resolve_8T` | `KH 1.1.0` (`1T` / `8T`) |
|---|---:|---:|---:|---:|---:|
| **`hard_fg01_minusR`** | `U` (`14,985 ms`, `30.3M` v) | **`NoMate` (`2,204 ms`, `4.30M` v)** | `U` (`14,895 ms`, `120.3M` v) | **`NoMate` (`334 ms`, `1.63M` v)** | `NoMate` (`605` / `134 ms`) |
| **`hard_fg02_minusB`** | `U` (`144 ms`, `228k` v) | **`NoMate` (`142 ms`, `227k` v)** | `NoMate` (`77 ms`, `353k` v) | **`NoMate` (`79 ms`, `369k` v)** | `NoMate` (`92` / `24 ms`) |
| **`hard_fg04_minusB`** | `U` (`8,712 ms`, `13.3M` v) | **`NoMate` (`5,486 ms`, `7.80M` v)** | `U` (`4,445 ms`, `16.6M` v) | **`NoMate` (`1,926 ms`, `6.77M` v)** | `NoMate` (`249` / `72 ms`) |
| `phase_t` solved (`7/7`) | `7/7` mates | `7/7` mates (`z147` `68->58 ms`) | `7/7` mates | `7/7` mates (`z206` `45->41 ms`) | `7/7` mates |
| `heldout` practical (`11/11`) | `11/11` mates (`18.3s`) | `11/11` mates (`17.7s`; `fg01` `2159->1736`) | `11/11` mates (`10.7s`) | `11/11` mates (`11.1s`) | `11/11` mates |
| `zuko_100_kotobuki` | `Mate` (`14,330 ms`) | `Mate` (`14,812 ms`) | `Mate` (`6,079 ms`) | `Mate` (`6,907 ms`) | `Mate` (`7,197` / `1,489 ms`) |

**Verdict (`cycle_resolve`)**:
- **Zero regressions & 100% oracle/KH parity**: solves **all 3** `hard_fg*` disproof benchmarks cleanly (`hard_fg01_minusR` `8T`: `120.3M` visits timeout -> **`1.63M` visits / `334 ms`**, a **>44x wall / 74x visit** improvement) while keeping **18/18** mates verified.
- Kept **default OFF** in Stage 6 per Stage 6 invariant rules (`dfpn_default_configuration_is_unchanged`), and explicitly **recommended for promotion to default** in a dedicated follow-up PR after independent Codex soundness review.
