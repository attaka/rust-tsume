# Stage 6.1: Investigation of KomoringHeights vs `rust-tsume` Verdict Mismatch on `z206`

## 1. Question
In Stage 5.5 (`bench/results/stage5_5_vs_kh.csv`), on `z206`:
```
l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1
```
`rust-tsume` returned `mate` (`pvlen=49` strict / `43` nominal, verified `ProofDag`), whereas KomoringHeights 1.1.0 returned `checkmate nomate` in 2–3 ms (`77` nodes 1T, `182` nodes 8T).

## 2. Root Cause (Proven at Source & USI Binary Level)
- In `z206`, **both kings are on the board** (`K@7g` for Black, `k@3c` for White) and **Black (side to move `b`) is currently in check** from White's Knight `n@6e`.
- The intended solution opens with `7g8g`, evading the check while uncovering a discovered check from `B@9i` against `k@3c`.
- In KomoringHeights (`/Users/ataka/.gemini/antigravity/scratch/KomoringHeights/source/engine/user-engine/user-search.cpp:20-34` and `docs/EngineOptions.txt:41-60`):
  ```cpp
  if (root_pos.in_check() && g_option.root_is_and_node_if_checked) {
    return false; // treats side-to-move as DEFENDER (AND node)
  }
  ```
  With KH's default **`RootIsAndNodeIfChecked=true`**, a double-king position where side-to-move is in check assigns **White as attacker** and **Black as defender**. KH's 77-node `nomate` therefore proved *"White cannot mate Black"*, not *"Black cannot mate White"*.

## 3. Verification Under Matched Role (`RootIsAndNodeIfChecked=false`)
Measured in [`bench/results/stage6_1_z206_check.csv`](../bench/results/stage6_1_z206_check.csv) (`USI_Hash=256`, `deadline=30000 ms`):

| Engine / Setting | Threads | `RootIsAndNodeIfChecked` | `PostSearchLevel` | Verdict | Strict PV | Nominal | Time (ms) | Nodes / Visits |
|---|---:|---|---|---|---|---:|---:|---:|
| `KomoringHeights 1.1.0` | 1 | `true` (default) | `None` / `MinLength` | `nomate` | - | - | 4 / 1 | 77 / 77 |
| `KomoringHeights 1.1.0` | 1 | `false` | `None` | `mate` | 53 | - | 30 | 49,203 |
| `KomoringHeights 1.1.0` | 1 | `false` | `MinLength` | `mate` | **49** | - | 560 | 1,108,160 |
| `KomoringHeights 1.1.0` | 8 | `false` | `None` | `mate` | **49** | - | 16 | 80,020 |
| `KomoringHeights 1.1.0` | 8 | `false` | `MinLength` | `mate` | **49** | - | 140 | 1,267,063 |
| `rust-tsume` (`stage5_5_full_7problems_8T.csv`) | 1 / 8 | (side-to-move OR) | `Full` (Phase S + `mudaai`) | `mate` | **49** | **43** | proof 435 / 191 | 85,848 / 172,404 |

- **Exact PV equivalence**: All first **43 moves** of KH's `MinLength` 49-ply PV (`7g8g ... 6f5d`) are **bit-for-bit identical** to `rust-tsume`'s 43-ply nominal PV (`stage5_5_full_7problems_8T.csv`). KH's final 6 plies (`P*6f 7g6f P*5e 6f5e P*4d 5e4d`) are the exact futile diagonal pawn interpositions collapsed by `rust-tsume`'s `mudaai` filter.
- `rust-tsume`'s strict 49-ply `ProofDag` additionally passes `check_proof_dag_for_controlled`, `verify_proof_dag_covering`, and `mudaai` verification (`dag_ok=1`, `mudaai_ok=1`).
