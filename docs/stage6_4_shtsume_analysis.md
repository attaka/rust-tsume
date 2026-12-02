# Stage 6.4: Source-Level Analysis of `shtsume v1.2.6`

Target: `/Users/ataka/.gemini/antigravity/scratch/shtsume` (`v1.2.6`, C11 + ARM64 NEON, by hkijin)
Compared against: `rust-tsume` (Phase T Stage 6.3) and `KomoringHeights v1.1.0` (`KH`).

---

## 1. Architecture & Search Engine Overview

| Dimension | `shtsume v1.2.6` | `KomoringHeights v1.1.0` | `rust-tsume` (Stage 6.3) |
|---|---|---|---|
| Language / Parallelism | C11, single-threaded (stdin reader thread only) | C++17 (YaneuraOu base), shared-TT lock-free/striped SMP (`Threads`) | Rust, shared cache-line-split TT SMP (`RT_TT_THREADS`) |
| Hash Table Layout | Chained buckets: `zfolder_t` (board hash) -> `mcard_t` (hand key + dominance + `protect`/`hinc`/`nouse`) -> `tlist_t` (`pn`, `dn`, `sh`, `dp`) (`source/ntbase.c`) | Open-addressed 8-way clustered TT with separate exact/dominance tags & generational GC | 8-way `Cluster { tags: [u64; 8], slots: [TtSlot; 8] }` (`src/tt_dfpn.rs`) + `BoundedTt` (`src/shortest_tt.rs`) |
| Primary Search | `bn_search_or` / `bn_search_and` with df-pn+ thresholds and proof/disproof ceilings (`PROOF_MAX`, `DISPROOF_MAX`) (`source/shtsume.c`) | df-pn+ with heuristic PN/DN init and delayed expansion | Lock-free shared `TtTable` df-pn+ (`search_inner_loop`), delayed interpositions |
| Root Symmetry | Checks left-right symmetry on empty-count root (`st_symmetry`, prunes left-side mirror drops/moves to files 6–9) | No special root mirror pruning | No special root mirror pruning |
| Cycle / Perpetual Check | Tracks `current` flag on `mcard_t`; returns perpetual check / non-mate on unresolved root loop (`g_loop`) | Path/ancestor check + repetition tracking | Per-worker `path` + `path_counts[256]`; GHI-safe `hd` flag never writes history-dependent disproofs to shared TT (Muse C9–C11) |

---

## 2. Focus Area Comparison

### 2.1 Initial Mate & Move Generation (`source/nevasion.c`, `source/shtsume.c`)
- `shtsume` tracks check attackers incrementally (`S_ATTACK`, `S_NOUTE`) and splits defender evasions (`generate_evasion`) into king moves, attacker captures, drop interpositions (`drop_list`), and moving interpositions (`move_list`).
- Delayed interposition compression (`bn_search_and`, `ryuma_flag`, `shtsume.c:589-640`): when a slider checks from distance > 2 (`mvlist->length > 2`), `shtsume` coalesces unattacked drop interpositions (`MV_DROP` without defender coverage `SELF_EFFECT`) into a chained `mlist_t` list behind non-interposition defences, expanding individual piece types lazily only when the proof requires testing another piece. `rust-tsume` implements the same principle cleanly in `build_delayed_evasions_into` (`src/dfpn.rs`) and validates equivalence against full legal movegen.

### 2.2 Futile Interposition (`無駄合い` / `mudaai`) Handling
- `shtsume` detects futile interpositions directly during evasion generation (`nevasion.c:49-185`):
  - `invalid_drops`: checks whether drops at the square adjacent to the king are immediately captured / refuted (`tbase` lookup + piece-hand effectiveness `is_hand_effective`), setting `g_invalid_drops`.
  - `g_invalid_moves`: identifies futile moving interpositions (`mlist_to_desta/b/c`).
  - At checkmate (`tsumi_proof`, `shtsume.c:303-319`), instead of zeroing `mkey`, if `g_invalid_drops` (`pflag`) was set, `shtsume` keeps `ENEMY_MKEY(sdata)` and tracks piece surplus via `inc`, `hinc`, `nouse`, `nouse2` inside `mcard_t` (`ntbase.c:1372-1456`). Positions where defender pieces remain unused (`g_redundant`) are reported as *"Checkmate with hand! (駒余り)"* without guaranteeing shortest length.
- **Comparison with `rust-tsume`**: `shtsume` bakes `mudaai` heuristics into movegen and proof-piece accounting, which avoids wasting search on blatant interpositions, whereas `rust-tsume` keeps strict tsume proof trees (`ProofDag`, exact strict ply bound) cleanly separated from post-hoc `mudaai` filtering (`mudaai.rs::verify_line_modulo_controlled`) so soundness verification of the underlying forced-mate certificate never depends on heuristic evasion pruning.

### 2.3 Post-Mate Minimization & `sakui` (`make_tree` + `bns_plus`, `shtsume.c:196-230, 803-1462`)
- Once `bn_search_or` proves `pn == 0`, `shtsume` does **not** discard its TT to run a separate AND/OR solver; instead it runs a two-stage post-search over the **same `tbase_t`**:
  1. **`make_tree` (`g_n_make_tree = 2` passes, `shtsume.c:274-290`)**:
     - Walks proven OR/AND nodes, sets `protect = 1` on `mcard_t` so subsequent GC passes keep the active proof tree, and re-proves any nodes evicted by earlier GC (`bn_search_and` / `bn_search_or`).
     - Crucially, in `make_tree_or` (`shtsume.c:838-842`), any child attacker move that is either unvisited or has `0 < pn < g_mt_min_pn` (`mt_min_pn`, default `4`) is explored up to `max(g_gc_max_level + 1, mt_min_pn)` *before* finalizing the proof tree — labeled explicitly `// 収束余詰探索用` (convergence / surplus-mate exploration). This acts as a lightweight local `yozume` + shorter-line sanity check right inside tree construction.
     - If GC evicted a shorter proof inside the tree (`mvlist->tdata.sh < list->tdata.sh`), `make_tree_or` immediately invokes `bns_plus_and(..., ptsh)` (`shtsume.c:901-932`) to recover a proof within `ptsh`.
  2. **`search_level` / `sakui` Refinement Loop (`bns_plus`, `shtsume.c:201-229, 1136-1462`)**:
     - Enabled when `search_level > 0` (`-l <lv>`, default `0`).
     - In each level (`st_add_thpn++`), clears `protect`, runs `bns_plus_or` / `bns_plus_and`, which:
       - tracks the tightening depth ceiling `tsh = MIN(tsh, tmp->tdata.sh)` across all already-proven OR children (`shtsume.c:1211`), AND
       - spends a bounded allowance `thdata.pn = min(st_add_thpn, max(child.pn, gc_max_level)) + 1` and `thdata.sh = mvlist->sh + ADD_SEARCH_SH` on undecided branches (`shtsume.c:1246-1281`) to uncover hidden shorter mates (`早詰`) or `sakui`-style alternate continuations.
     - Re-runs `make_tree` to consolidate protected proof nodes after each level.
- **Comparison**:
  - `KH v1.1.0`: After initial mate (`len`), iteratively narrows `rem = len - 2` using its unified `MateLen` bounds `[disproven_len, proven_len]` in the shared clustered TT (`PostSearchLevel=MinLength`) until `len - 2` is proven unreachable (`ExactMinimal`).
  - `shtsume`: Protects proof nodes (`make_tree`) and uses explicit incremental `root_pn` budgets (`search_level`) to search alternative branches + propagate minimal `sh` upward (`bns_plus`). Note that `search_level=0` returns a consolidated/checked tree (`make_tree`) but does **not** prove global minimality (refutation at `L - 2`) unless deeper search closes alternatives.
  - `rust-tsume` (Stage 6.3): Combines KH's exact `L - 2` refutation guarantee (`ExactMinimal` + strict `ProofDag` + independent `verify_proof_dag_covering` + `mudaai` filtering + optional `sakui` composition verifier) in a dedicated fixed-memory 8-way clustered `BoundedTtDfpn` seeded from `SharedBounds` & `ProofDag`.

### 2.4 Surplus Mate (`余詰` / `yozume`) Detection
- During `make_tree_or` (`shtsume.c:838`) and `bns_plus_or` (`shtsume.c:1246`), `shtsume` checks non-selected OR moves within threshold (`mt_min_pn` or `st_add_thpn`). If `summary` (`-g`) / `s_allmove` (`-a`) is enabled (`shtsume.h:39-40`), it records alternative mating variations (`tsume_print` / summary log) and warns when piece surpluses (`駒余り`) occur.
- Unlike `rust-tsume`'s standalone `verify_sakui_with_budget` (`src/sakui.rs`), which checks *every* attacker alternative at every ply of the minimal line up to remaining plies (modulo `mudaai`), `shtsume` integrates lightweight `yozume` probing directly into its df-pn table (`make_tree` / `bns_plus`) so already-populated TT entries make alternative checking much cheaper.

### 2.5 Transposition Table Garbage Collection (`tbase_gc`, `source/ntbase.c:205-410`)
- When `tbase->tstack` runs out of nodes, `tbase_gc` runs multi-pass sweep deletion (`gc_target = sz_elm * GC_DELETE_RATE / 100`):
  - **Protected entries (`mc->protect || mc->current`)** are spared during normal GC so active proof trees (`make_tree`) and current search paths (`tbase_set_current`) cannot be swept!
  - **Parity + threshold escalation (`delete_func`, `ntbase.c:205-258`)**:
    - Unknown entries are deleted if attacker-turn (`!(dp % 2)`) has `pn < gc_level || dn < gc_level`, or on all defender-turn (`dp % 2`) unknown entries first.
    - Disproofs (`dn == 0`) delete defender-turn entries first (`!(sh % 2)`), escalating by `sh < gc_level - 2` at higher `gc_level`.
    - Mates (`pn == 0`) delete attacker-turn/shallow entries (`!(sh % 2)` or `sh < 2`) first, and only purge protected proof entries (`st_tsumi_delete_flag`) once live proofs exceed `GC_TSUMI_RATE` AND `gc_level >= g_root_pn / 2`.
- **Contrast with `rust-tsume`**: `rust-tsume` uses fixed-memory open-addressed 8-way associative clusters (`TtTable` & `BoundedTt`) with priority-based local victim selection per cluster (`(has_term << 40) | (same_gen << 39) | amount`), eliminating global GC stop-the-world pauses and pointer allocations (`tlist_t`/`mcard_t`/`zfolder_t`) while retaining terminal & high-work entries automatically.

---

## 3. Concrete Takeaways for `rust-tsume`

1. **Inline TT reuse for `sakui` checks**: `shtsume`'s `bns_plus` reuses the main df-pn transposition table to test alternative attacker lines (`yozume`) and defender variations at very low incremental cost, whereas `rust-tsume`'s `sakui::verify_sakui_with_budget` currently runs separate per-alternative brute-force DFS with a small local `HashMap`. Feeding `sakui` queries through `BoundedTtDfpn` (with `rem = remaining_after` plus a shared `BoundedTt`) would cut `z206` `sakui_ms` (currently `11.3s`) dramatically while proving more `yozume`/`higentei` verdicts decisively instead of hitting `Unknown`. (Candidate follow-up beyond Stage 6.)
2. **GC-free victim weighting vs proof-tree pinning**: While `rust-tsume`'s open-addressed 8-way replacement avoids `shtsume`'s GC sweeps and `make_tree` recovery logic, `shtsume`'s distinction between active-root-proof entries (`protect`) and transient search nodes explains why Stage 5 / 6 benefits from storing `has_term` + `same_gen` priority bits in `TtSlot` / `BTtSlot` and keeping separate `SharedBounds` + `ProofDag` archives.
3. **Mudaai awareness vs strict separation**: `shtsume` gains pruning speed on long interposition compositions by flagging `g_invalid_drops` in `generate_evasion`, whereas `rust-tsume` keeps `ProofDag` certificates 100% independent of `mudaai` heuristics and fast-filters `mudaai` pairs after minimization (`< 5 ms` across all 7 Stage 6.3 problems). Keeping the strict certificate layer pure remains the right trade-off for formal soundness.

---

## 4. Matched 3-Way Same-Machine Benchmark (`rust-tsume` vs `KH 1.1.0` vs `shtsume v1.2.6`)

Driver: [`bench/run_stage6_4_three_way.py`](../bench/run_stage6_4_three_way.py)  
Results CSV: [`bench/results/stage6_4_three_way.csv`](../bench/results/stage6_4_three_way.csv)  
Settings: `USI_Hash = 256 MiB`, macOS arm64, deadlines `30s` (`phase_t`, 8 positions) / `15s` (`heldout`, 15 positions), `KH` configured with `RootIsAndNodeIfChecked=false`, `rust-tsume` `ProofDagOnly` (`rt_init`, includes strict `ProofDag` extraction/check) & `Full` (`rt_full`, adds `BoundedTtDfpn` shortest-mate + `mudaai` filtering). Note `shtsume` is single-threaded (`1T` only).

**Verdict parity**: **0 mate-vs-nomate contradictions** across all 23 positions and all 3 solvers. (`shtsume`'s `Perpetual check!.` + `checkmate nomate` at timeout/cycles is classified accurately per `source/nusi.c:385-395`).

### 4.1 Phase T Suite (`30s` limit, selected solved & hard positions)

| Problem (`stated`) | `rt_init_1T` (`p/tot`, `pv`) | `rt_full_1T` (`p+post=tot`, `pv`) | `rt_full_8T` (`p+post=tot`, `pv`) | `kh_init_1T` / `kh_min_1T` | `kh_min_8T` (`tot`, `pv`) | `shtsume_lv0_1T` / `lv3_1T` |
|---|---:|---:|---:|---:|---:|---:|
| `okamura-2004` (`59`) | `U` (`30000 ms`, `32.87M` visits) | — | — | `U` (`30085 ms`, `50.89M` 1T / `259.47M` 8T) | — | `U` (`30120 ms`, `30.29M`) |
| `z027` (`11`) | `339/351 ms` (`11p`) | `295+92=387 ms` (`11p`) | `89+106=195 ms` (`11p`) | `264 ms` / `586 ms` (`11p`) | `138 ms` (`11p`) | `560 ms` / `4835 ms` (`11p`) |
| `z147` (`7`) | `68/551 ms` (`29p`) | `73+1137=1210 ms` (`7p`) | `47+1113=1160 ms` (`7p`) | `52 ms` / `77 ms` (`29p`) | `23 ms` (`29p`) | `21 ms` / `44 ms` (`7p`) |
| `z206` (`43`) | `77/95 ms` (`49p`) | `78+1645=1723 ms` (`43p`) | `44+1708=1752 ms` (`43p`) | `31 ms` / `560 ms` (`49p`) | `121 ms` (`49p`) | `86 ms` / `184 ms` (`43p`) |
| `z010` (`19`) | `1/16 ms` (`19p`) | `1+28=29 ms` (`19p`) | `1+54=55 ms` (`19p`) | `4 ms` / `21 ms` (`19p`) | `8 ms` (`19p`) | `12 ms` / `30 ms` (`19p`) |
| `muso_030` (`29`) | `0/15 ms` (`29p`) | `0+129=129 ms` (`29p`) | `0+174=174 ms` (`29p`) | `1 ms` / `70 ms` (`29p`) | `21 ms` (`29p`) | `9 ms` (`7p*`) / `22 ms` (`7p*`) |
| `toybox_01` (`3`) | `0/14 ms` (`3p`) | `0+14=14 ms` (`3p`) | `0+56=56 ms` (`3p`) | `2 ms` / `1 ms` (`3p`) | `2 ms` (`3p`) | `12 ms` / `21 ms` (`3p`) |
| `toybox_03` (`11`) | `2/19 ms` (`11p`) | `2+28=30 ms` (`11p`) | `1+60=60 ms` (`11p`) | `3 ms` / `80 ms` (`11p`) | `25 ms` (`11p`) | `10 ms` / `43 ms` (`11p`) |

*\*On `muso_030_shinkyoku`, `shtsume` returned `G*2c 2b3a P*3b 3a2a P*2b 2a1a 2c1b` (7 plies) — a non-minimax shorter losing-defence variation rather than the minimax longest 29-ply `2b2a` defence proved minimal by both `rust-tsume` and `KH`.*

### 4.2 Held-Out Suite (`15s` limit, 15 unseen KH positions)

| Subset | `rust-tsume` (`1T` / `8T`) | `KH 1.1.0` (`1T` / `8T`) | `shtsume v1.2.6` (`1T`) |
|---|---|---|---|
| `toybox_02` + `floodgate_01..10` (`11` mates, init) | **11/11** (`0–4,734 ms`) / **11/11** (`0–5,344 ms`) | **11/11** (`1–1,279 ms`) / **11/11** (`2–400 ms`) | **11/11** (`7–10,639 ms`) |
| `floodgate` full/min (`<= 15s`) | `3/11` exact (`toybox_02` `15 ms`, `fg02` `1,671 ms`, `fg10` `4,729 ms` on `1T`; `fg02` `908 ms` on `8T`) | `6/11` exact (`toybox_02`, `fg02`, `fg04(8T)`, `fg05`, `fg08(8T)`, `fg09`, `fg10`; rest returned incumbent shortened PV at 15s) | `lv3` stayed same `pv` or faster `27/31/23p` (`Checkmate with hand!`) |
| `hard_fg01_minusR` (`nomate`) | `U` (`15,000 ms` 1T / `12,459 ms` 8T stopped `hd=true` at root) | **`nomate` (`605 ms` 1T / `134 ms` 8T)** | `U` (`15,008 ms`, `Perpetual check!.`) |
| `hard_fg02_minusB` (`nomate`) | `U` (`189 ms` 1T stopped `hd=true`) / **`nomate` (`131 ms` 8T)** | **`nomate` (`92 ms` 1T / `24 ms` 8T)** | `U` (`441 ms`, `Perpetual check!.`) |
| `hard_fg04_minusB` (`nomate`) | `U` (`8,762 ms` 1T / `6,509 ms` 8T stopped `hd=true`) | **`nomate` (`249 ms` 1T / `72 ms` 8T)** | `U` (`15,065 ms`, `Perpetual check!.`) |
| `zuko_100_kotobuki` (`611p`) | **`mate` `635p` (`11,397 ms` 1T / `5,387 ms` 8T)**, `Full` `15s` timeout | **`mate` `611p` (`7,197 ms` 1T / `1,489 ms` 8T)**; `kh_min_8T` **`7,124 ms` (`611p`)** | **`mate` `611p` (`404 ms` `lv0`)** / `545p` (`1,121 ms` `lv3`) |

### 4.3 Diagnostic Findings Driving Stage 6.5 & 6.6
1. **Why `hard_fg01_minusR`, `hard_fg02_minusB` (`1T`), and `hard_fg04_minusB` stopped early with `Unknown`**: All three completed `dn == 0` BEFORE the 15s deadline (`189 ms`, `8,762 ms` `1T`; `6,509 ms`, `12,459 ms` `8T`) and only returned `Unknown` because root saw `hd == true` from internal repetition cycles. Directly motivates `RT_TT_CYCLE_RESOLVE` in Stage 6.5.
2. **Initial-mate speed vs `KH` & `shtsume`**: `rust-tsume` solved `18/18` mate positions in both suites (`proof_dag_only`) with verified strict `ProofDag`s, beating `shtsume` cleanly on `z027` (`351 vs 560 ms` 1T / `147 ms` 8T), `z206` (`71 ms` 8T vs `86 ms`), and all wide `floodgate` positions (`fg01`: `674 ms` 8T / `1,985 ms` 1T vs `10,639 ms`; `fg03`: `472 ms` 8T / `1,100 ms` 1T vs `2,523 ms`). On `zuko_100_kotobuki` and deep compositions (`shtsume` `404 ms` on `zuko`), `shtsume`'s `mudaai` move-gen pruning and compact representation remain faster, while `KH` leads on NPS (`~2.0M` nps 1T vs `~1.1M` vps 1T) and SMP scaling on long `floodgate` minimizations.

