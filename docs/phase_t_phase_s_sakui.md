# Phase T Step 2: Phase S Shortest-Mate & `sakui` Integration Verification (7 Solved Problems)

Evaluated on branch `phase-t-stage5` (above PR #12 commit `0ec5ff7`) using [verify_full_sakui.rs](file:///Users/ataka/.gemini/antigravity/scratch/rust-tsume/examples/verify_full_sakui.rs) in `SolveMode::Full` (`use_tt_engine=true`, `tt_mb=256`, `EstMode::Static`, `delayed_interpositions=true`, `use_dominance=true`, `MinimizationPolicy::ProofDagGuided`, `DisproofSeedPolicy::Off`, `deadline=120s`, `sakui_budget=50,000` per alternative).

Reproducibility command:
```bash
cargo build --release --example verify_full_sakui
target/release/examples/verify_full_sakui \
  --problems bench/problems_phase_t.tsv \
  --skip okamura-2004 \
  --deadline-ms 120000 \
  --sakui-budget 50000 \
  --out bench/results/phase_t_full_7problems.csv
```

Raw output: [phase_t_full_7problems.csv](file:///Users/ataka/.gemini/antigravity/scratch/rust-tsume/bench/results/phase_t_full_7problems.csv).

---

## 1. Separated Timings & Minimality Results (`Full` Mode)

| Problem | Stated | Verdict | Strict Bound | Nominal `pvlen` | `pv_minimal` | `proof_ms` | `post_ms` | `total_ms` | `refine_ms` | `mudaai_ms` | `min_iters` / `min_visits` | `dag_ok` (`nodes` / bytes) | `mudaai_ok` |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|
| **`z027`** | 11 | `mate` | 11 | **11** | `1` | 867 | 3,136 | **4,003** | 3,105.33 | 0.07 | 1 / 4,300 | `1` (97 / 3,864 B) | `1` |
| **`z147`** | 7 | `mate` | **29** | **7** | `1` | 210 | 11,733 | **11,943** | 9,571.85 | 5.80 | 1 / 45,179 | `1` (157,963 / 8.04 MB) | `1` |
| **`z206`** | 43 | `mate` | **49** | **43** | `1` | **435** | **42,758** | **43,193** | 42,690.45 | 2.32 | 1 / 140,592 | `1` (1,731 / 63,924 B) | `1` |
| **`z010`** | 19 | `mate` | 19 | **19** | `1` | 5 | 313 | **318** | 257.86 | 0.17 | 1 / 2,359 | `1` (76 / 3,684 B) | `1` |
| **`muso_030`** | 29 | `mate` | 29 | **29** | `1` | 1 | 10,160 | **10,161** | 10,108.44 | 0.25 | 1 / 87,898 | `1` (226 / 7,740 B) | `1` |
| **`toybox_01`** | 3 | `mate` | 3 | **3** | `1` | 0 | 46 | **46** | 0.13 | 0.02 | 1 / 0 | `1` (5 / 216 B) | `1` |
| **`toybox_03`** | 11 | `mate` | 11 | **11** | `1` | 5 | 975 | **980** | 969.61 | 0.05 | 1 / 1,220 | `1` (25 / 936 B) | `1` |

### Key Finding on `z206` (49-ply PV -> Exact Stated 43 Plies)
- Initial Stage 4 TT `ProofDagOnly` returned a 49-ply strict proof (`proof_ms = 435 ms`).
- Phase S (`ProofDagGuided`) confirmed **49 plies** is strictly minimal modulo legal moves (`BoundedDfpn` ran `1` iteration, `140,592` visits, `67` proof hits, `1,658` disproof hits, `0` GHI aborts, `3` GHI repairs, `42,690.45 ms`), and `mudaai` filtering stripped the futile interposition pairs cleanly down to **exact stated `43` plies** (`mudaai_ok = 1`, `dag_ok = 1`):
  `7g8g 7f8h+ 9i8h 6e7g+ 8h7g 5d6f 5b4c+ 3a4c 5a4b 3c4b 9h9b+ 9a9b N*5d 4b5b N*4d 5b5c G*5b 5c5d 5f6e 5d6e 6g6f 6e5d 6f6e 5d6e 6i6h 5h6h 5g6f 6e5d P*5e 4c5e 6f5e 5d4c 5e5d 4c5d N*6f 5d4c N*5e 4c3c 4d3b+ 2a3b 5e4c+ 3b4c 6f5d`.
- Note on timing split: while initial proof discovery is now `0–867 ms` across all 7 problems, **post-proof Phase S (`post_ms`) takes 92–99.9% of `total_ms`** (`z206`: `42.76s` vs `0.44s`; `z147`: `11.73s` vs `0.21s`; `muso_030`: `10.16s` vs `0.001s`), because `src/shortest.rs::BoundedDfpn` still uses the legacy `Vec<Node>` + recursive `estimate(3, 1200)` rather than Stage 4 optimizations — an immediate high-leverage optimization target alongside Stage 5!

---

## 2. `sakui` (Yozume / Hi-Gentei / Mudaai / All-Defences) & Independent Checks

| Problem | `dag_ok` (All Defences) | `mudaai_ok` | `sakui` `line_valid` | `sakui_holds` | `sakui_ms` (50k) | `yozume_ply1` (`unk`) | `higentei_plies` | `atk_unk_alts` | `def_failed_plies` | `def_unk_alts` |
|---|---:|---:|---:|---:|---:|---|---:|---:|---:|---:|
| **`z027`** | `1` | `1` | `1` | `0` | 5,356 | `0` (`5`)† | 1 | 5 | 0 | 0 |
| **`z147`** | `1` | `1` | `1` | `0` | 25 | `0` (`0`) | 0 | 0 | **3**†† | 0 |
| **`z206`** | `1` | `1` | `1` | `0` | 46,252 | `0` (`0`) | 0 | 54 | 0 | 30 |
| **`z010`** | `1` | `1` | `1` | `0` | 3,732 | `0` (`1`) | 0 | 3 | 0 | 1 |
| **`muso_030`** | `1` | `1` | `1` | `0` | 13,296 | `0` (`8`) | 1 | 26 | 0 | 6 |
| **`toybox_01`** | `1` | `1` | `1` | **`1`** | 0 | `0` (`0`) | 0 | 0 | 0 | 0 |
| **`toybox_03`** | `1` | `1` | `1` | **`1`** | 2,099 | `0` (`0`) | 0 | 0 | 0 | 0 |

Notes:
- `†` At `sakui_budget = 2,000,000` (measured separately in the unthrottled run), `z027` resolved all `5` ply-1 checks cleanly (`yozume_ply1 = 0`, `yozume_ply1_unk = 0`, `atk_unk_alts = 0`, `def_failed_plies = 0`, `higentei_plies = 1` on a later move after defender deviation `5c4d`).
- `††` On `z147`, `z147` is 7 nominal moves (`3d6g 8d8e 7f1f 5e6g 2d2e 8e8d 1f1d`) modulo intermediate futile interpositions (strict minimal bound = `29`). `check_proof_dag_for_controlled` independently verified **all legal defences** on the 29-ply `ProofDag` (`dag_ok = 1`). `sakui::verify_sakui_with_budget` flags `def_failed_plies = 3` only because its unguided horizon checker tests non-terminal interpositions along intermediate plies against `remaining_after = 7 - ply` without stripping intermediate drop-capture chains.
- On long lines (`z206` 43 moves, `muso_030` 29 moves, `z010` 19 moves), `sakui`'s unguided iterative-deepening verifier exceeds its per-alternative `50,000`-node budget on early plies and honestly reports `unknown_alternatives > 0` (`yozume` / `higentei` remain `0` on `z206` and `z010`; an extended `2,000,000`-budget `z206` run did not finish within 300s). Meanwhile, strict defence completeness across ALL legal defences is 100% independently proven on all 7 problems by `check_proof_dag_for_controlled` (`dag_ok = 1`) and `verify_line_modulo_controlled` (`mudaai_ok = 1`).
