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
