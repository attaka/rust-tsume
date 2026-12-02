# Phase T Experiments: Adaptive Estimation & Long-Mate Acceleration

## Stage 1: Focused Screening (`bench/results/phase_t_screen.csv`, `ProofDagOnly`, 30s deadline)

Evaluated across all 8 problems in `bench/problems_phase_t.tsv` (`okamura-2004`, `z027`, `z147`, `z206`, `z010`, `muso_030_shinkyoku`, `toybox_01`, `toybox_03`). Every solved `mate` had `has_exact_dag=1` verified by `check_proof_dag_for_controlled`. No `Unknown` is treated as `NoMate`.

### 1. Summary by Policy & Configuration (including `okamura-2004` Progression Metrics)

| Policy | Config (`d/b/l`) | Solved | Verified Exact DAG | `z027` ms | `z147` ms | `z206` ms | `z010` ms | `muso_030` ms | `toybox_03` ms | `okamura` `visits/s` | `okamura` `est_nodes/s` | `okamura` `est_proofs/s` | `okamura` `est%` | `okamura` `max_depth` | `okamura` `nodes` / RSS / DAG |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `default` | `A` (`3/0/0`) | 6/8 | 6/6 | **1869** | _unknown_ (5849) | **3147** | **28** | **16** | **36** | 281,397 | 864,446 | 0.0 | 1.7% | 54 | 3,000,002 / 696.1 MB / 0.0 KB |
| `default` | `B16` (`1/16/0`) | 6/8 | 6/6 | **14065** | _unknown_ (30000) | **13554** | **158** | **128** | **167** | 13,525 | 343,161 | 891.3 | 94.6% | 53 | 1,144,289 / 336.9 MB / 768.0 KB |
| `default` | `B32` (`1/32/0`) | 6/8 | 6/6 | **11788** | _unknown_ (30000) | **13287** | **155** | **144** | **172** | 13,575 | 293,178 | 658.8 | 94.9% | 53 | 944,167 / 249.7 MB / 768.0 KB |
| `default` | `B64` (`1/64/0`) | 6/8 | 6/6 | **10875** | _unknown_ (30000) | **13437** | **155** | **138** | **151** | 14,109 | 289,974 | 521.8 | 95.3% | 53 | 943,606 / 313.7 MB / 384.0 KB |
| `default` | `B128` (`1/128/0`) | 6/8 | 6/6 | **10460** | _unknown_ (30000) | **13227** | **160** | **140** | **152** | 14,263 | 291,815 | 527.5 | 95.2% | 53 | 951,238 / 325.4 MB / 384.0 KB |
| `default` | `B` (`1/300/0`) | 6/8 | 6/6 | **10501** | _unknown_ (30000) | **13195** | **154** | **137** | **151** | 14,208 | 291,219 | 525.3 | 95.2% | 53 | 948,637 / 294.6 MB / 384.0 KB |
| `default` | `L_1_64` (`1/64/1`) | 6/8 | 6/6 | **11362** | _unknown_ (30000) | **16592** | **159** | **132** | **167** | 40,020 | 263,183 | 430.3 | 86.5% | 54 | 3,000,003 / 669.1 MB / 384.0 KB |
| `default` | `L_1_300` (`1/300/1`) | 6/8 | 6/6 | **11405** | _unknown_ (29999) | **16646** | **164** | **131** | **167** | 39,561 | 260,165 | 425.4 | 86.4% | 54 | 3,000,003 / 684.7 MB / 384.0 KB |
| `default` | `L_3_300` (`3/300/1`) | 4/8 | 4/4 | _unknown_ (30001) | _unknown_ (30000) | _unknown_ (30001) | **1218** | **1102** | **2291** | 1,230 | 268,558 | 14.2 | 99.3% | 38 | 140,223 / 46.8 MB / 56.2 KB |
| `default` | `G` (`3/1200/1`) | 4/8 | 4/4 | _unknown_ (30001) | _unknown_ (30000) | _unknown_ (30000) | **1630** | **1839** | **5052** | 536 | 303,670 | 14.1 | 99.6% | 13 | 66,758 / 25.2 MB / 56.3 KB |
| `default` | `F` (`3/1200/0`) | 4/8 | 4/4 | _unknown_ (30002) | _unknown_ (30001) | _unknown_ (30000) | **498** | **1142** | **62** | 94 | 443,512 | 25.9 | 99.9% | 10 | 13,305 / 8.3 MB / 112.7 KB |
| `frontier-witness` | `B32` (`1/32/0`) | 6/8 | 6/6 | **5295** | _unknown_ (30000) | **9237** | **99** | **64** | **71** | 23,590 | 448,468 | 991.8 | 91.8% | 57 | 1,475,467 / 377.5 MB / 768.0 KB |
| `frontier-witness` | `B64` (`1/64/0`) | 6/8 | 6/6 | **5066** | _unknown_ (30000) | **9305** | **99** | **54** | **52** | 23,532 | 426,481 | 775.4 | 92.6% | 57 | 1,419,083 / 438.1 MB / 768.0 KB |
| `frontier-witness` | `B` (`1/300/0`) | 6/8 | 6/6 | **5010** | _unknown_ (30000) | **9151** | **99** | **53** | **50** | 23,095 | 421,137 | 766.4 | 93.0% | 57 | 1,399,858 / 439.6 MB / 768.0 KB |
| `frontier-witness` | `L_1_64` (`1/64/1`) | 6/8 | 6/6 | **5691** | _unknown_ (16085) | **11610** | **105** | **55** | **61** | 58,387 | 383,967 | 627.8 | 81.6% | 54 | 3,000,003 / 782.7 MB / 384.0 KB |
| `frontier-witness` | `L_1_300` (`1/300/1`) | 6/8 | 6/6 | **5850** | _unknown_ (16304) | **11682** | **108** | **55** | **59** | 57,557 | 378,509 | 618.9 | 81.3% | 54 | 3,000,003 / 701.9 MB / 384.0 KB |
| `frontier-witness` | `L_3_300` (`3/300/1`) | 4/8 | 4/4 | _unknown_ (30000) | _unknown_ (30000) | _unknown_ (30000) | **757** | **487** | **940** | 1,975 | 408,730 | 23.6 | 99.0% | 42 | 212,733 / 69.0 MB / 110.5 KB |
| `frontier-witness` | `G` (`3/1200/1`) | 4/8 | 4/4 | _unknown_ (30000) | _unknown_ (30000) | _unknown_ (30000) | **1055** | **858** | **2251** | 878 | 452,625 | 21.7 | 99.5% | 26 | 103,500 / 33.1 MB / 109.2 KB |
| `frontier-witness` | `F` (`3/1200/0`) | 4/8 | 4/4 | _unknown_ (30000) | _unknown_ (30000) | _unknown_ (30000) | **313** | **486** | **22** | 169 | 699,409 | 38.9 | 99.8% | 10 | 21,033 / 9.4 MB / 217.4 KB |

### 2. Stage 1 Key Findings (Including Failures & Timeouts)

1. **Deep estimation (`F: 3/1200/0`, `G: 3/1200/1`, `L_3_300: 3/300/1`) fails 4/8 problems (50% solve rate)**:
   - Under `F`, `est_time_s / wall_s` reaches **99.8–99.9%** (`29.96s / 30.00s`) on `okamura-2004` (`94 visits/s` default, `169 visits/s` `frontier-witness`), `z027`, `z147`, and `z206`.
   - Enabling `lazy=1` at depth 3 (`G` / `L_3_300`) increases `visits/s` (`536`–`1,975 visits/s`) and `max_depth` (`13`–`42`), yet `est%` stays **98.6–99.6%**, still timing out on `z027`, `z147`, `z206`, and `okamura-2004`.
2. **Shallow depth-1 configs (`B16..B`, `L_1_64`, `L_1_300`) raise solve rate to 6/8 (75%)**:
   - Both `z027` (`10.46s–14.07s` default, **`5.01s–5.85s` `frontier-witness`**) and `z206` (`13.20s–16.65s` default, **`9.15s–11.68s` `frontier-witness`**) solve cleanly with `has_exact_dag=1`.
   - Budgets above `64` at depth 1 (`B64`, `B128`, `B`) produce nearly identical visits (`z027`: `106,875`, `z206`: `368,344`) because depth-1 frontier expansion rarely needs >128 steps, though `B16`/`B32` expand extra nodes when a single check has >16–32 evasions.
   - Even at depth 1, non-lazy `B*` still spends **91.8–95.3%** of time inside `estimate()` (`28.5s / 30s` on `okamura-2004`, yielding only `13.5k–14.3k visits/s` default, `23.1k–23.6k visits/s` `frontier-witness`), while `L_1_*` raises `okamura-2004` speed to `39.6k–58.4k visits/s` (`est% = 81.3–86.5%`), causing `okamura-2004` (`15.95s` `fw` / `23.54s` default) and `z147` (`16.09s` `fw`) to hit the **`3,000,000`-node `arena_cap`** (~685–783 MB RSS).
3. **Disabling recursive `estimate()` (`Config A: 3/0/0`) achieves 6/8 solved at 4x–71x faster speed**:
   - `z027`: **`1,869 ms`** (vs `10,501 ms` in `Config B`, `5.6x` faster), `z206`: **`3,147 ms`** (vs `13,195 ms` in `Config B`, `4.2x` faster), `z010`: **`28 ms`** (`17.8x` vs `F`), `muso_030`: **`16 ms`** (`71.4x` vs `F`), `toybox_03`: **`36 ms`**.
   - `okamura-2004` runs at **`281,397 visits/s`** (`est% = 1.7%`, `max_depth = 54`) until hitting `arena_cap = 3,000,002` in **`3.46s`** (`696.1 MB` RSS).
4. **Shared Failure Mode on `z147` (7 moves!) and `okamura-2004`**:
   - No tested Stage 1 configuration (`A..G`) solved `z147` or `okamura-2004` within 30s (`0/19` solves on both), because without KH/shtsume-style **O(1) static `(pn, dn)` + 1-ply mate detection (T-1)** and **interposition drop collapsing (T-2)**, long-range check drops inflate defender `pn` / consume the `3M`-node heap arena before finding/proving the mate line.

---

## Stage 2: T-1 (`EstMode::Static` / `Adaptive` + `any_evasion`) & T-2 (`delayed_interpositions`) Ablation (`bench/results/phase_t_stage2.csv`, `ProofDagOnly`, 30s deadline)

Tested on commit `e0ac0f3` (`git_dirty=0`, 8 problems × 5 configs = 40 runs). Every solved `mate` (32/32) passed independent `ProofDag` verification (`has_exact_dag=1`).

### 1. Summary Table (`stage2` policy)

| Config | `est_mode` | `delay` | Solved | Verified Exact DAG | `z027` ms | `z147` ms | `z206` ms | `z010` ms | `muso_030` ms | `toybox_01` ms | `toybox_03` ms | `okamura` `visits/s` | `okamura` `est%` | `okamura` `max_depth` | `okamura` `nodes` / RSS / time |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `A` (`3/0/0`) | `legacy` | 0 | 6/8 | 6/6 | **1636** | _unknown_ (5538, cap 3.00M) | 3232 | 26 | 14 | **0** | 34 | 252,573 | 1.6% | 54 | 3,000,002 / 777.2 MB / 3866 ms |
| `B` (`1/300/0`) | `legacy` | 0 | 6/8 | 6/6 | 10694 | _unknown_ (30000, timeout) | 13634 | 165 | 136 | **0** | 154 | 15,855 | 95.0% | **57** | 1,022,354 / 343.5 MB / 30000 ms |
| `T1_static` | `static` | 0 | 6/8 | 6/6 | 3639 | _unknown_ (6760, cap 3.00M) | 1948 | 15 | 11 | **0** | 11 | 334,064 | 0.0% | 55 | 3,000,002 / 833.4 MB / 3404 ms |
| `T1_T2_static_delay` | `static` | 1 | **7/8** | **7/7** | 2612 | **3444** (`pv=29`, `dag=9.14MB`) | **550** | 9 | **6** | **0** | **10** | **347,041** | 0.0% | 55 | 3,000,004 / 876.0 MB / 3426 ms |
| `T1_T2_adaptive_delay` | `adaptive` | 1 | **7/8** | **7/7** | 2860 | **3486** (`pv=29`, `dag=9.14MB`) | **541** | **8** | 7 | **0** | **10** | 329,809 | 0.0% | 55 | 3,000,004 / 875.6 MB / 3605 ms |

### 2. Per-Problem Node & Resource Breakdown (`T1_T2_static_delay` vs `A` and `B`)

- **`z147` (breakthrough: `0/19` solved in Stage 1 -> solved in 3.44s)**:
  - `A`: `unknown` at `5,538 ms`, `3,000,001` nodes (`2,034,529` visits), `658.0 MB` RSS (`arena_cap` hit).
  - `B`: `unknown` at `30,000 ms`, `1,027,094` nodes (`1,152,801` visits), `est%=91.3%` (`est_nodes/s=259,883`, `est_proofs/s=1,653`), `338.8 MB` RSS.
  - `T1_static` (no `T-2` delay): `unknown` at `6,760 ms`, `3,000,002` nodes (`2,672,635` visits), `757.8 MB` RSS — confirms `T-1` static eval alone still blows through the 3M arena on uncollapsed interposition drops.
  - **`T1_T2_static_delay`**: **`mate` in `3,444 ms`**, `738,792` visits (`214,516 visits/s`), `1,602,782` nodes, `max_depth=35`, `pvlen=29`, `proof_dag_bytes=9,141,984`, `682.1 MB` RSS, `has_exact_dag=1`.
- **`z206`**:
  - `B` (`13,634 ms`, `294,735` nodes) -> `A` (`3,232 ms`, `1,349,194` nodes) -> `T1_static` (`1,948 ms`, `652,707` nodes) -> **`T1_T2_static_delay` (`550 ms`, `191,342` nodes, `115,324` visits, `61.4 MB` RSS, `has_exact_dag=1`)** — **24.8x faster than `B` and 5.9x faster than `A`**.
- **`z027`**:
  - `A` (`1,636 ms`, `1,353,760` nodes, `pvlen=17`) vs `T1_static` (`3,639 ms`, `2,472,774` nodes, `pvlen=13`) vs `T1_T2_static_delay` (`2,612 ms`, `1,656,669` nodes, `pvlen=13`, `537.9 MB` RSS). `T-2` saves ~1.0s over `T1_static`, though `static_eval_and` / check ordering expands ~22% more nodes than `A` on `z027`.
- **Quick suite (`z010`, `muso_030_shinkyoku`, `toybox_01`, `toybox_03`)**:
  - `T1_T2_static_delay` solves all four in **`0–10 ms`** (`z010`: `9 ms`, `muso_030`: `6 ms`, `toybox_01`: `0 ms`, `toybox_03`: `10 ms`), `16–25x` faster than `B`.
- **`T1_T2_adaptive_delay`**:
  - Because all 8 benchmark problems start with `total_hand >= 8`, `Adaptive` selects `EstMode::Static` throughout and reproduces the exact visit/node counts of `T1_T2_static_delay`.

### 3. Diagnosis of Remaining Failure: `okamura-2004` (59 moves)

- `T1_T2_static_delay` increases `okamura-2004` speed to **`347,041 visits/s`** (`0.0%` estimate time), reaching `max_depth=55`, **but terminates in `3,426 ms` upon hitting the hardcoded `arena_cap = 3,000,000` (`nodes=3,000,004`, `peak_rss_mb=876.0 MB`)**, wasting ~26.6s of a 30s budget (~292 B/node in memory).
- Even at ~1.5–1.8M nps with 256 MB GC tables, reference C++ solvers (`KomoringHeights`, `FootprintTsume`, `shtsume`) do not solve `okamura-2004` within 30s single-threaded. Overcoming `okamura-2004` requires **Stage 3 (T-3 + T-4)**:
  1. **T-3 In-search Proof/Disproof Hand Dominance + Double-Count Elimination** (prune dominated defender hand states *during* df-pn rather than only re-checking `dom_hits` on exact hits, and fix `min_dag` / confluence `pn` inflation).
  2. **T-4 Memory & Arena Efficiency**: remove the `3.4s / 3M node` heap explosion via compact node representation / stale subtree eviction or garbage collection under a memory/time cap, so the solver can utilize longer runs (`30s–300s+`) cleanly without exhausting RAM.

---

## Stage 3: T-3 (Bi-Directional In-Search Hand Dominance + Mirror Pruning) & T-4 (Fixed-Memory 8-Way Compact TT Engine) (`bench/results/phase_t_stage3.csv`, `ProofDagOnly`, 30s deadline)

Tested on commit `635977f` (`git_dirty=0`, 8 problems × 3 configs = 24 runs). Every solved `mate` (21/21) passed independent `ProofDag` verification (`has_exact_dag=1`). Note that commit `635977f` also added O(1) `Board::king_sq_cache` and dual 128-bit `board_hash` in `src/board.rs`, which also accelerated the baseline `T1_T2_static_delay`.

### 1. Summary Table (`stage3` policy)

| Config | `tt_engine` | `delay` | Solved | Verified Exact DAG | `z027` ms | `z147` ms | `z206` ms | `z010` ms | `muso_030` ms | `toybox_01` ms | `toybox_03` ms | `okamura` `visits/s` | `okamura` `visits` | `okamura` `dom_hits` | `okamura` `max_depth` | `okamura` `nodes` / RSS / time |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `T1_T2_static_delay` | 0 | 1 | 7/8 | 7/7 | 2070 | 2603 | **440** | **6** | **6** | **0** | **9** | **388,550** | 1,188,962 | 3 | 55 | 3,000,004 / 920.7 MB / 3060 ms (cap) |
| `T3_T4_tt` | 1 (`256MB`) | 1 | 7/8 | 7/7 | **1689** | **673** | 991 | 8 | 10 | **0** | 11 | 240,751 | **7,219,648** | **1,874,143** | **59** | **1,911,340 / 163.5 MB / 29,988 ms** |
| `T3_T4_tt_nodelay` | 1 (`256MB`) | 0 | 7/8 | 7/7 | 2168 | 8075 | 3745 | 23 | 24 | **0** | 17 | 230,435 | 6,909,824 | 3,266,404 | **59** | 1,320,709 / 163.3 MB / 29,986 ms |

### 2. Key Findings from Stage 3

1. **T-4 eliminates the `3.4s / 920 MB` `arena_cap` crash cleanly**:
   - `T1_T2_static_delay` still aborts on `okamura-2004` at `3,060 ms` (`920.7 MB` RSS, `3M` nodes), whereas `T3_T4_tt` sustains search for the full **`29,988 ms`** budget at a flat **`163.5 MB` peak RSS** (`40B` per TT slot, `4,194,304` slots = `167.8 MB` table), delivering **`7,219,648` visits** (**6.1x** more visits than `T1_T2_static_delay` and **15.2x** more than `Config B`), reaching `max_depth = 59`.
2. **T-3 bi-directional hand dominance cuts `z147` & `z027` search trees sharply**:
   - **`z147`**: `T3_T4_tt` cuts proof search time from `2,603 ms -> 673 ms` (**3.9x faster**), visits `738,792 -> 169,446` (**4.4x fewer**), stored entries `1,602,782 -> 56,203` (**28.5x fewer**), with **`54,947` dom_hits**. (Post-proof DAG verification on `z147` took ~10.0s because the extracted `ProofDag` had `411,105` nodes / `17.1 MB`.)
   - **`z027`**: `T3_T4_tt` cuts proof search from `2,070 ms -> 1,689 ms`, visits `740,796 -> 318,538` (**2.3x fewer**), stored entries `1,656,669 -> 174,038` (**9.5x fewer**), peak RSS `559.8 MB -> 163.8 MB` (**3.4x less RAM**), with `22,225` dom_hits.
   - **`z206`**: `T3_T4_tt` solves in `991 ms` (`120,574` visits, `57,230` entries vs `191,342` in `T1_T2_static_delay`, `20,245` dom_hits, `pvlen = 49`), slower per-visit than `T1_T2_static_delay` (`440 ms`, `115,324` visits) because `init_child` currently evaluates all eager moves upfront on every expand (`240k` vs `388k` visits/s).
3. **`T3_T4_tt` vs `T3_T4_tt_nodelay` confirms T-2 + T-3 synergy**:
   - Removing `delayed_interpositions` degrades `z147` from `673 ms -> 8,075 ms` (`12.0x` slower, `1.71M` visits) and `z206` from `991 ms -> 3,745 ms` (`3.8x` slower). Both hand dominance (T-3) and interposition collapsing (T-2) are essential.
4. **Remaining gap to solve `okamura-2004` (Stage 4 target)**:
   - On `okamura-2004`, `T3_T4_tt` achieved **`1,874,143` dominance hits**, **`1,911,340` TT entries**, **`max_depth = 59`**, and **`7.22M` visits in 30s (`240.8k visits/s`)**, vs KomoringHeights' `55.5M` nodes in 30s (`1.81M nps`) — meaning **both** per-visit throughput (`~7.5x` behind KH due to cloning `Board` and eager `init_child` over ~40 checks per expand) and longer/deeper proof-power (`okamura-2004` wasn't solved in 30s single-threaded even by KH/FootprintTsume/shtsume!) need addressing to push `okamura-2004` all the way to `Mate`.

---

## Stage 4: Bitboard `occ`, Zero-Clone `make_move`/`unmake_move`, Allocation-Free `movegen`, and `def_cap`/`atk_cap` Generalization (`bench/results/phase_t_stage4.csv`, `ProofDagOnly`, 30s deadline)

Tested on commit `e69a828` (`git_dirty=0`, 8 problems, `T3_T4_tt`). Every solved `mate` (7/7) passed independent `ProofDag` verification (`has_exact_dag=1`).

### 1. Stage 4 30s Results vs Stage 3 & Stage 1 (`Config B` Baseline)

| Problem | Stage 1 `Config B` (`1/300/0`) | Stage 2 `T1_T2_static_delay` | Stage 3 `T3_T4_tt` | **Stage 4 `T3_T4_tt`** | Stage 4 `visits` / `nodes` / `dom_hits` | Stage 4 `pvlen` / `dagB` / `RSS` | Exact DAG |
|---|---|---|---|---|---|---|---:|
| **`okamura-2004`** (59) | _unknown_ (30s, 476k v) | _unknown_ (3.4s cap) | _unknown_ (30s, 7.22M v) | _unknown_ (29,961 ms) | **14,324,160** (`478,094 v/s`) / 3.04M / **5.38M** | `-` / 24 B / **163.0 MB** | - |
| **`z027`** (11) | 10,694 ms | 2,612 ms | 1,689 ms | **886 ms** (`12.1x` vs `B`) | 304,288 (`343,440 v/s`) / 166.6k / 27,978 | **11** / 3.89 KB / 163.5 MB | `1` |
| **`z147`** (7) | _unknown_ (30s timeout) | 3,444 ms | 673 ms | **214 ms** (`total 2,358 ms`) | 122,750 (`573,598 v/s`) / 31.4k / 48,725 | 29 / 8.04 MB / 369.2 MB | `1` |
| **`z206`** (43) | 13,634 ms | 550 ms | 991 ms | **437 ms** (`31.2x` vs `B`) | 85,848 (`196,449 v/s`) / 36.7k / 26,537 | 49 / 63.9 KB / 165.2 MB | `1` |
| **`z010`** (19) | 165 ms | 9 ms | 8 ms | **5 ms** (`33.0x` vs `B`) | 1,711 (`342,200 v/s`) / 1,012 / 83 | 19 / 3.71 KB / 163.0 MB | `1` |
| **`muso_030_shinkyoku`** (29) | 136 ms | 6 ms | 10 ms | **2 ms** (`68.0x` vs `B`) | 934 (`467,000 v/s`) / 464 / 87 | 29 / 7.76 KB / 163.0 MB | `1` |
| **`toybox_01`** (3) | **0 ms** | **0 ms** | **0 ms** | **0 ms** | 150 / 122 / 0 | 3 / 240 B / 162.3 MB | `1` |
| **`toybox_03`** (11) | 154 ms | 10 ms | 11 ms | **6 ms** (`25.7x` vs `B`) | 3,233 (`538,833 v/s`) / 1,892 / 84 | 11 / 960 B / 162.9 MB | `1` |

### 2. Extended 180s Probe on `okamura-2004` (`RT_TT_MB=1024`, `ProofDagOnly`, commit `e69a828`)

- **Command**: `RT_EST_MODE=static RT_DELAYED_INTER=1 RT_TT_ENGINE=1 RT_TT_MB=1024 RT_BENCH_SOLVE_MODE=proof_dag_only RT_BENCH_DEADLINE_MS=180000 RT_BENCH_VISIT_BUDGET=1000000000`
- **Observed Result**:
  - `verdict=unknown`, `proof_ms=179,739 ms`, `total_ms=180,001 ms`
  - `visits=77,094,912` (`428,927 visits/s`), `nodes=13,550,695` TT entries, **`dom_hits=35,240,307`**, `max_depth=76`, `peak_rss_kb=657,744` (`642.3 MB` RSS).

### 3. Stage 4 Analysis & Remaining Obstacles on `okamura-2004`

1. **Throughput & Dominance Impact**:
   - Eliminating `Board::clone` + switching `movegen` to bitboard `occ` loops + static offset slices doubled `okamura-2004` visit throughput (`240.8k -> 478.1k visits/s`, **`14.32M` visits in 30s** vs `7.22M` in Stage 3), and adding KH-grade `def_cap`/`atk_cap` upward generalization boosted `dom_hits` on `okamura-2004` by **2.9x** (`1.87M -> 5.38M` in 30s) and cut `z147` proof time another **3.1x** (`673 ms -> 214 ms`, total post-verified `2.36s`), `z027` **1.9x** (`1,689 -> 886 ms`, exact `11` plies), and `z206` **2.3x** (`991 -> 437 ms`, `85.8k` visits).
2. **Why `okamura-2004` still did not settle in 180s / 77.1M visits (single-threaded)**:
   - **Confluence double-counting (`sum_mask`)**: Without KomoringHeights-style `DoubleCountElimination` (`sum_mask`), open-board transpositions in `okamura-2004` accumulate inflated `(pn, dn)` sums across merged paths and drive `max_depth` out to `76` (beyond the 59-move line).
   - **Lack of partial-board proof/disproof transfer (`FootprintTsume` `LemmaTable`)**: On an empty 9×9 board, every king shift leaves distant empty squares identical locally; whole-board Zobrist keys (`board_hash`) miss shifted king neighborhoods.
   - **Check-generation branching & upfront child init**: Even after `order_checking_moves`, `init_child` evaluates all eager checks upfront (~40 checks on open board) and `checking_moves` still tests every pseudo-legal drop/board check sequentially without bitboard attack tables or lazy MovePicker.
   - **Scale reference (8-thread `KomoringHeights`, `kh-opt`, `Threads=8`, `USI_Hash=1024`, `PostSearchLevel=None`, 30s)**: Reached `191,895,086` nodes (`6,630,785` nps, `seldepth 63`) and still returned `checkmate timeout`, confirming `okamura-2004` exceeds 190M single/multi-threaded nodes without stronger partial-board/structural pruning.

---

## Reproducibility Commands

Build the release runner from a clean checkout:
```bash
cargo build --release --example bench_one
# Optional (Stage 1 frontier-witness comparison):
cargo build --release --example bench_one --features research-frontier-witness
```

Run each stage's reproducible benchmark (streaming CSV + `.env.json` with git SHA and binary hash):
```bash
# Stage 1 (default + optional frontier-witness)
python3 bench/run_phase_t_screen.py --problems bench/problems_phase_t.tsv --configs A,B16,B32,B64,B128,B,L_1_64,L_1_300,L_3_300,G,F --out bench/results/phase_t_screen.csv --runner target/release/examples/bench_one --timeout 32 --policy-label default

# Stage 2 (T-1 + T-2 ablation)
python3 bench/run_phase_t_screen.py --problems bench/problems_phase_t.tsv --configs A,B,T1_static,T1_T2_static_delay,T1_T2_adaptive_delay --out bench/results/phase_t_stage2.csv --runner target/release/examples/bench_one --timeout 32 --policy-label stage2

# Stage 3 (T-3 + T-4 TT engine ablation)
python3 bench/run_phase_t_screen.py --problems bench/problems_phase_t.tsv --configs T1_T2_static_delay,T3_T4_tt,T3_T4_tt_nodelay --out bench/results/phase_t_stage3.csv --runner target/release/examples/bench_one --timeout 32 --policy-label stage3

# Stage 4 (bitboard occ + make/unmake + def_cap/atk_cap generalization)
python3 bench/run_phase_t_screen.py --problems bench/problems_phase_t.tsv --configs T3_T4_tt --out bench/results/phase_t_stage4.csv --runner target/release/examples/bench_one --timeout 32 --policy-label stage4

# Extended 180s okamura-2004 probe
RT_EST_MODE=static RT_EST_DEPTH=0 RT_EST_BUDGET=0 RT_EST_LAZY=0 RT_DELAYED_INTER=1 RT_TT_ENGINE=1 RT_TT_MB=1024 RT_BENCH_SOLVE_MODE=proof_dag_only RT_BENCH_DEADLINE_MS=180000 RT_BENCH_VISIT_BUDGET=1000000000 RT_BENCH_SFEN="4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1" target/release/examples/bench_one
```

---

## Adversarial Self-Review & Default-Behavior Audit

1. **Default-Behavior Invariance**:
   - `DfpnSolver::new` preserves all pre-Phase-T defaults: `EstMode::Legacy`, `delayed_interpositions = false`, `use_tt_engine = false`, `tt_mb = 256`, `SolveMode::Full`, `MinimizationPolicy::ProofDagGuided`, `DisproofSeedPolicy::Off`. All Stage 1–4 features remain strictly opt-in via setters or `RT_*` environment variables (verified by `dfpn_default_configuration_is_unchanged`).
   - Only shared core speedup affecting the default path is O(1) `Board::king_sq_cache` and bitboard `Board::occ` iteration in `movegen.rs`, cross-checked against `Board::apply`, full square scans, `movegen_equiv_tests`, and `fastpath_tests`.
2. **Adversarial Fixes Applied Before PR**:
   - **`reprove_blocked` TT bypass (`src/tt_dfpn.rs`)**: `init_child` previously checked `self.tt.lookup_keys` before testing `reprove_blocked`. During `extract_rec` on-demand re-proving with `Some(on_stack)`, a TT hit on an `on_stack` child could re-enter the blocked cycle. Fixed by rejecting `self.path.contains(&child_hash) || reprove_blocked` *before* TT lookup.
   - **Conservative fallback on `pn_n == 0` aggregation (`src/tt_dfpn.rs`)**: Replaced `c.ph.unwrap_or(([0; 7], cur_def))` on OR nodes with conservative `(cur_atk, cur_def)`, and handled any `None` child proof hand on AND nodes conservatively (`c.ph.unwrap_or((cur_atk, cur_def))`) so an unpopulated leaf can never over-generalize proof bounds.
   - **Engagement assertions (Muse F17 discipline)**: Added assertions that the 128-slot TT eviction test executes `> 128` visits (`stats.visits > 128`) and the `def_cap`/`atk_cap` generalization suite triggers `dominance_hits() > 0`.
3. **Explicit Remaining Limitations**:
   - `okamura-2004` remains `unknown` in 30s (`14.32M` visits) and 180s (`77.09M` visits) single-threaded; solving it will be tackled in Stage 5 (`DoubleCountElimination`, `ProofFootprint`, `LemmaTable`, parallel search, TT capacity tuning).
   - No `Unknown` is ever reported as `NoMate`; every solved `Mate` in `ProofDagOnly` passes independent `check_proof_dag_for_controlled`.




