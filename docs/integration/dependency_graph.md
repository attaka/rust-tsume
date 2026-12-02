# PR 依存関係・領域別重複/競合・健全性上書き監査

## 1. 全PR・主要研究ライン依存関係 DAG

> 記法: 実線 (`-->`) は git 上の直接祖先・ベース依存、太破線 (`-.->`) は **必須のマージ順・健全性ゲート（Soundness Gate）**、細点線 (`..>`) は知識・知見の参照関係を示す。

```mermaid
flowchart TD
    MAIN["origin/main (2db02d7: Merge PR #10)"]

    %% Independent docs / corpus PRs
    PR13["PR #13: codex-probe-findings (0edba49) [A]"]
    PR22["PR #22: muse/issue-18-corpus (0219311) [A]"]

    %% Reject / Archive Codex PRs
    PR11["PR #11: codex-adaptive-probes (7d79d39, base 5cb8e4e) [F]"]
    PR14["PR #14: codex-stagnation (c727308) [E]"]

    %% Phase T & Soundness stack
    PR12["PR #12: phase-t-adaptive-estimation (0ec5ff7) [B]"]
    PR16["PR #16: fix/tt-soundness (25db16b, 2-layer vs main) [C]"]
    PR16L2["PR #16 Layer2: Soundness Fix 0ec5ff7..25db16b"]
    PR15["PR #15: phase-t-stage5 (588d45e) [C]"]
    PR24["PR #24: phase-t-stage6 (b9afe67) [D]"]
    PR24A["PR #24a: 6.1/6.2/6.3-proof&sakui/6.4"]
    PR24B["PR #24b: BoundedTtDfpn + BMETA_HD"]
    PR24C["PR #24c: RT_TT_CYCLE_RESOLVE + Verified Gate"]

    %% Un-PR'd lines
    L1L2["research/l1 + muse/issue-19-l2 (0193d74)"]
    I23["Issue #23: mudaai research"]
    C11["Issue #20 [CLOSED]: C11-5 & N1 (1eaf58c / 84c85bc)"]

    MAIN --> PR13
    MAIN --> PR22
    MAIN --> PR14
    MAIN --> PR12
    MAIN --> PR16
    MAIN -. "8 commits behind (pre-PR#10 5cb8e4e)" .-> PR11

    PR12 --> PR15
    PR15 --> PR24
    PR12 -. "Logical base of Layer2 diff" .-> PR16L2
    PR16 -. "Contains Layer1 (PR#12) + Layer2" .-> PR16L2

    %% Mandatory Soundness Gates
    PR16L2 -. "GATE: Issue #17 (solve_verified + META_HD)" .-> PR15
    PR16L2 -. "GATE: SharedTt & Cycle Verification" .-> PR24
    PR24 --> PR24A
    PR24 --> PR24B
    PR24 --> PR24C
    PR16L2 -. "Require BMETA_HD parity" .-> PR24B
    PR16L2 -. "Require META_HD + DisproofCertificate" .-> PR24C

    %% Knowledge links
    C11 ..-> PR15
    PR12 --> L1L2
    PR22 ..-> I23
```

---

## 2. ファイル重複・実機マージ競合マトリクス

### 2.1 `git merge-tree` / 隔離ワークツリー模擬マージ結果

| 対象組合せ | 状態 | 競合・重複ファイル実測 | 意味的評価 |
|---|---|---|---|
| `main + PR #13` | CLEAN | 0件 | 即時統合可 |
| `main + PR #22` | CLEAN | 0件 | 即時統合可（GitHub `UNKNOWN` は未再計算のみ） |
| `main + PR #12` | CLEAN | 0件 | 無競合で統合可（直後に #16 健全性層必須） |
| `main + PR #14` | CLEAN | 0件 | `main` 単体とは無競合だが #12/#24 と `src/dfpn.rs` で競合 |
| `main + PR #16` | CLEAN | 0件 | ただし PR #12 分を二重に含む |
| `main + PR #11` | **CONFLICT** (3件) | `bench/run_matrix.py`, `examples/bench_one.rs`, `src/dfpn.rs` | PR #10 前のため競合 |
| `(#13+#22+#12) + PR #16 Layer2 (git apply)` | **CLEAN** | **0件**（全12ファイル自動適用、51テスト+1チェック全合格） | **最良の基盤統合手順を実機確認済み** |
| `(#13+#22+#12+#16 Layer2) + PR #15` | CONFLICT (2件) | `src/dfpn.rs`, `src/tt_dfpn.rs`（＋ `tests/tt_dfpn_tests.rs` 意味調整） | `solve_verified` と `SharedTt` 統合が必要 |
| `(#13+#22+#12+#16 Layer2) + PR #24` | CONFLICT (2件) | `src/dfpn.rs`, `src/tt_dfpn.rs`（＋ `tests/tt_dfpn_tests.rs` 等） | 分割適用 + `BMETA_HD` / `solve_verified` 統合必須 |

### 2.2 高頻度競合ファイル一覧（2本以上の Open PR/差分で変更）

- `src/dfpn.rs`: **#11**, **#12**, **#14**, **#15**, **#16**, **#24**（最多衝突点）
- `src/tt_dfpn.rs`: **#12**, **#15**, **#16**, **#24**（健全性境界の核心）
- `examples/bench_one.rs`: **#11**, **#12**, **#14**, **#15**, **#16**, **#24**
- `Cargo.toml`: **#11**, **#14**, **#16**, **#24**
- `tests/tt_dfpn_tests.rs`: **#12**, **#15**, **#16**, **#24**
- `src/board.rs` / `src/movegen.rs` / `tests/fastpath_tests.rs`: **#12**, **#16**（Layer1経由）, **#24**
- `src/lib.rs`: **#12**, **#15**, **#16**（Layer1経由）
- `tests/dfpn_tests.rs`: **#12**, **#16**

---

## 3. 13領域別の実装重複・競合・補完・上書きリスク分析

| 領域 | 関与PR / 状態 | 重複・競合・補完関係とリスク |
|---|---|---|
| **1. `dfpn` 探索 (`src/dfpn.rs`)** | `main`, #11, #12, #14, #15, #16, #24 | **競合**: #11(プローブキャッシュ)・#14(テレメトリ)・#12(`EstMode` + `solve_inner_tt`)・#16(`solve_inner_tt`認証境界)が同じ `DfpnSolver` を編集。<br>**上書きリスク**: #15 / #24 の `solve_inner_tt` は古い `TtVerdict::NoMate -> DfpnResult::NoMate` を保持しており、#16 の検証境界を消去する危険がある。 |
| **2. 固定メモリ TT (`src/tt_dfpn.rs`)** | #12, #15, #16, #24 | **補完**: #12 が 8-way `TtTable` を導入、#16 が `struct TtTable` 非公開化・`META_HD`・`solve_verified` を追加、#24 がキャッシュライン分割 `Cluster`（`tags` と `slots` 分離＋`prfm`）で NPS を大幅向上。<br>**注意**: #24 では `pub struct TtTable` に戻っており、#16 統合時の再非公開化が必須。 |
| **3. 証明駒・反証駒優越** | #12, #15, #16, #24 | **補完**: #12 で `HandBits` 双方向優越と Stage 4 `def_cap`/`atk_cap` 拡張を導入。ただし GHI 下の `dom_disproven` は条件付き健全性（`AGENTS.md` Theorem 2）。<br>**必須制約**: #16 の独立検証器は優越を一切使わずに再生検証するため、理論境界との整合は「出力境界」で担保される。 |
| **4. `ProofDag` (`src/proof.rs` / 抽出)** | #6, #10, #12, #16, #24 | **補完**: #16 は `extract_rec` に `MAX_EXTRACT_DEPTH=2048` (F1) を追加し、`reprove_avoid` 中の誤クラッシュを抑止。#24 は `src/proof.rs` に `make_move`/`unmake_move` 高速化を導入。<br>**残課題**: #16 と #24 の統合時、F1 再帰上限を `tt_dfpn.rs` と `shortest_tt.rs` 双方へ維持すること。 |
| **5. 経路依存性・循環処理** | #8, #10, #12, #16, #24, C11/N1 | **最重要健全性論点**: #16 は `META_HD` (`1 << 10`) を導入し、`Exact` エントリ経由の `hd` 欠落を防止した。一方、**#15 と #24 には `META_HD` が存在しない**。<br>さらに **#24 `RT_TT_CYCLE_RESOLVE=1`** (`src/tt_dfpn.rs:L3003-3074`) は `min_c_cyc >= my_depth` で `hd=true` 循環を無汚染の `NoMate`（`dn=0, hd=false`）へ昇格ストアする実装だが、#16 の `META_HD` および `verify_disproof_certificate` を通っておらず、独立敵対的レビューも未了。 |
| **6. `DoubleCountElimination`** | #15 (5.1), #24 (6.5) | **負/混合結果**: 静的 `RT_TT_DCE` (#15) は held-out `floodgate` を 11/11 -> 7/11 へ劣化 (+96MiB RSS)。適応 `RT_TT_DCE_ADAPTIVE` (#24) も既定 OFF で有効性限定的。本番採用しない。 |
| **7. `ProofFootprint` / `LemmaTable`** | #15 (5.2, 5.3), #24 (6.5), Issue #20 | **明暗分離**: `ProofFootprint` (`src/footprint.rs`) は 270/270 変異検証済みの健全な部分盤面証明書部品。一方 `LemmaTable`（#15 `RT_TT_LEMMAS`・#24 `RT_TT_LEMMAS_ADAPTIVE`）は双王局面をバイパスし、`okamura-2004` NPS を -3.2% 劣化させるなど性能上の優位なし。 |
| **8. 並列探索 (`SharedTt`)** | #15 (5.4), #24 (6.2/6.5) | **設計ギャップ**: 4096-shard `SharedTt` で 8T 4.39x スケーリングを確認。ただし PR #15/#24 では **(a) 認証境界 `solve_verified` 未接続**、**(b) `SharedTt` スロットにも `META_HD` が無い**、**(c) スレッド間で `Mate` と `NoMate` が矛盾したとき無条件に `Mate` を採用する**（`src/tt_dfpn.rs:L1637-1642`）。矛盾時は必ず `Unknown` に倒すべき。 |
| **9. `BoundedTtDfpn` / Phase S** | #10 (`main`), #24 (6.3 `shortest_tt.rs`) | **重複・既定置換リスク**: #10 は厳密キー `BoundedDfpn`＋`SharedBounds`＋`CertifiedAcyclic` で最短化を実現（`z206` 42.2s）。#24 は `BoundedTtDfpn`（1.67s, 25.2x高速化）を追加し、`src/shortest.rs` を大きく置換して既定 `Full` 経路に乗せ替えた。<br>**健全性ギャップ**: **`BTtSlot::meta` に `BMETA_HD` が無い**（`src/shortest_tt.rs:L4-49`）ため、固定メモリ置換＋`Exact` 格納下で PR #16 の P-C と同型の経路汚染が構造的に起き得る。また `BoundedDfpn` のような `SharedBounds` 反証シード分離テスト・Muse 式 Graph オラクル差分検証を未通過。 |
| **10. `sakui` / `mudaai`** | `main`, #15, #24, Issue #23 | **補完・方針統一**: Issue #18/#23 により**公称手数が主指標**（`z206`=43手）で確定。#24 (6.3) は `src/sakui.rs` の複製探索を `make_move`/`unmake_move` 化し `Full+sakui` 全体を高速化（全7問で `pv_minimal=1, dag_ok=1, mudaai_ok=1`）。探索中 `mudaai` 処理は Issue #23 研究完了待ち。 |
| **11. 合法手生成・ビットボード** | #12 (Stage 4), #24 (6.2) | **直列進化・無衝突可能**: #12 が `Board::occ` と `make_move`/`unmake_move` を導入し、#24 が `kind_bb`・compile-time LUT・スタック `MoveList`・`peek_move_hashes` で **1T 1.1M vps** を達成。探索論理と独立で全エンジンに恩恵があるため採用優先度が高い（単体一致テスト `fastpath_tests.rs` 強化が必要）。 |
| **12. 独立検証器** | #4, #6, #8, #10, **#16**, #24 | **#16 が要**: #16 以前は `ProofDag` 検証器のみ、`NoMate` 検証器が存在しなかった。#16 が `DisproofCertificate`＋`verify_disproof_certificate`＋`tt_adversarial_review_tests`＋`tt_fault_injection_tests` を確立。<br>**今後の穴**: `BoundedTtDfpn` による `pv_minimal`（厳密短い詰みが存在しないこと）自体の独立検証器はまだ無く、将来の課題。 |
| **13. ベンチマーク基盤** | `main`, #11, #12, #14, #15, #16, **#22**, #24 | **統合方針明確**: **PR #22 (`bench/corpus/`) を唯一の公式問題台帳・評価ルール正本**とし、`bench/problems_phase_t.tsv`・`bench/problems_heldout_stage5.tsv`・`examples/tt_cert_perf.rs`（認証コスト計測）を台帳体系配下に整理する。 |

---

## 4. 「一方のPRが他方の健全性対策を上書きする」具体的危険箇所

| 危険シナリオ | 上書きされる PR #16 / #10 の健全性対策 | 該当箇所 | 回避策 |
|---|---|---|---|
| **1. PR #15 または PR #24 を PR #16 なしで適用** | `DfpnSolver::solve_inner_tt` が `TtVerdict::NoMate` を直接 `DfpnResult::NoMate` へ返し、Issue #17 の `verify_disproof_certificate` 境界を完全消失 | PR #24 `src/dfpn.rs:L1642, L1669-1670` / PR #15 `src/dfpn.rs` | **PR #16 を先に統合し、#15/#24 適用時は `solve_verified` 呼び出しを正本とする** |
| **2. PR #15/#24 の `TtSolver::solve` / `TtTable` を無修正で採用** | F5 の `TtSolver::solve` crate 内部化（`research-tt-raw` 隔離）と INV-5 の `TtTable` 非公開化が消滅し、生 `Mate` 判定が公開 API に再露出 | PR #24 `src/tt_dfpn.rs:L293, L1472` vs PR #16 `L237, L984, L1123` | `pub struct TtTable` を `struct TtTable` に戻し、`solve` は `fn solve` + `pub fn solve_verified` を維持 |
| **3. PR #24 の `Cluster` 分割時に `META_HD` が脱落** | #16 の INV-4 `META_HD = 1 << 10` が PR #24 の `meta` 定数定義に含まれておらず、`Exact` 経由の経路汚染（P-C）が復活 | PR #24 `src/tt_dfpn.rs:L172-204` vs PR #16 `L157-200` | PR #24 `Cluster` 移植時に `META_HD` ビット・`store(..., hd)`・`init_child` の `hd` 伝播を必須移植 |
| **4. PR #24 で `src/shortest.rs` を `BoundedTtDfpn` に無条件置換** | #10 の厳密キー `BoundedDfpn` 経路が失われ、`BMETA_HD` 欠落・未検証置換境界の `BoundedTtDfpn` が既定 `SolveMode::Full` になる | PR #24 `src/shortest.rs` (diff `-1389`), `src/shortest_tt.rs:L4-49` | `BoundedDfpn` を既定維持し、`BoundedTtDfpn` は `BMETA_HD` 追加と独立検証後に opt-in 選択へ |
| **5. PR #15/#24 の `SharedTt` 結果集約をそのまま採用** | ワーカー間で `Mate` と `NoMate` が矛盾した場合でも `Mate` を採用し、さらにどちらも独立検証を通さない | PR #24 `src/tt_dfpn.rs:L1637-1642` | 矛盾検出時は即 `Unknown` + 診断カウンタ記録、通常終了時も `solve_verified` 境界を通過させる |
| **6. `RT_TT_CYCLE_RESOLVE=1` の無条件有効化** | `hd=true` 循環反証を `hd=false` として `TtTable` に永続格納し、誤 `NoMate` が探索全体へ波及するリスク | PR #24 `src/tt_dfpn.rs:L3003-3074` | 当面 `research-tt-experiments`＋既定 OFF に閉じ、有効時でも `verify_disproof_certificate` を必ず通過させる |
