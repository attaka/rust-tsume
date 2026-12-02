# 統合後 `rust-tsume` 目標アーキテクチャ設計

統合方針の第一原則は **「高速化は探索コアに閉じ、外部に確定判定 (`Mate` / `NoMate`) を出すときは必ず独立再生検証器を通過させる」** ことである（PR #16 INV-1〜INV-6、Muse GHI/C11知見、`AGENTS.md` 準拠）。

---

## 1. 全体構成図（探索コアと検証境界の分離）

```mermaid
flowchart LR
    subgraph LOW["共通低レベル基盤 (Phase T Stage 4 + 6.2)"]
        BB["Board (kind_bb, occ, make_move/unmake_move)"]
        MG["Stack MoveList / Compile-time Ray LUT"]
        VER["Independent Verifiers (oracle_solve, ProofDag, DisproofCertificate)"]
    end

    subgraph CORE["内部探索エンジン (生判定: 研究/内部用)"]
        PROD["既定 DfpnSolver (Arena + Exact Hash/Key)"]
        TT1T["実験 TtSolver 1T (8-way Cluster + META_HD)"]
        TTPAR["実験 Parallel SharedTt (4096-shard + META_HD)"]
        EXP["実験機構 (research-tt-experiments: CycleResolve/DCE/Lemmas)"]
    end

    subgraph GATE["必須検証境界 (Public Definite Verdict Boundary)"]
        PDAG["ProofDag 抽出 + check_proof_dag_for_controlled + verify_proof_dag_covering"]
        DCERT["DisproofCertificate 抽出 + verify_disproof_certificate"]
        UNK["失敗 / 予算超過 / キャンセル / スレッド矛盾 -> Unknown"]
    end

    subgraph POST["後段: 最短性証明・作意・無駄合"]
        BD["既定 BoundedDfpn (PR #10 Exact Key + SharedBounds + CertifiedAcyclic)"]
        BTT["Opt-in BoundedTtDfpn (BMETA_HD + 独立検証済条件)"]
        SAK["sakui / mudaai (make_move高速化, 公称手数主指標)"]
    end

    BB --> CORE
    MG --> CORE
    BB --> POST
    MG --> POST

    PROD --> PDAG
    PROD --> DCERT
    TT1T --> PDAG
    TT1T --> DCERT
    TTPAR --> PDAG
    TTPAR --> DCERT
    EXP -.-> TT1T
    EXP -.-> TTPAR

    PDAG -- "Mate Verified" --> POST
    PDAG -- "Err / False" --> UNK
    DCERT -- "NoMate Verified" --> OUT["Public DfpnResult::NoMate"]
    DCERT -- "Err / False" --> UNK

    BD --> SAK
    BTT -. "opt-in after audit" .-> SAK
    SAK --> OUT2["Public DfpnResult::Mate (pv, pv_minimal, nominal/strict)"]
```

---

## 2. 領域別アーキテクチャ設計（全9要件）

### 2.1 本番用の既定探索エンジン
- **既定値（Default）は厳格に不変**:
  - `EstMode::Legacy` / `delayed_interpositions = false` / `use_tt_engine = false` / `SolveMode::Full` / `ShortestEngine::BoundedDfpn` (PR #10)。
  - 低レベル盤面・合法手生成（Stage 4 + 6.2 の `kind_bb`, `make_move`/`unmake_move`, スタック `MoveList`）のみを既定エンジンにも共有し、アルゴリズム挙動を変えずにベーススループットを引き上げる。
- **昇格条件の分離**: 既定変更（例: `EstMode::Static` + `delayed_interpositions` + `TtSolver` の本番昇格）はコード統合後、Issue #18 台帳上の専有条件ベンチと健全性ゲート通過後に別 PR として判断する。

### 2.2 研究用の実験的探索エンジン
- `TtSolver`（単スレッド `TtTable` および並列 `SharedTt`）は `use_tt_engine`（環境変数 `RT_TT_ENGINE=1`）および `threads` (`RT_TT_THREADS`) による opt-in 経路とする。
- `TtSolver::solve_verified` を唯一の公開確定 API とし、`TtSolver::solve` は `pub(crate)` 以下に封じ込める。
- 生の内部判定（無認証）を観察する実験・ベンチ用途は Feature `research-tt-raw` の `TtSolver::solve_unverified` に隔離する（PR #16 F5 継承）。

### 2.3 安全な TT 再利用
- **型レベルの隔離（PR #16 INV-5）**:
  - `TtTable` / `SharedTt` は `crate::tt_dfpn` のモジュール非公開とし、`BoundedTt` (`crate::shortest_tt`) は `pub(super)` として、非境界探索と手数境界探索が絶対にテーブルを共有できない構造を型で強制する。
- **必須 `META_HD` タグ（PR #16 INV-4 + PR #24 統合要件）**:
  - PR #24 のキャッシュライン分割 `Cluster`（`tags: [u64; 8]` + `slots: [TtSlot; 8]`）を採用しつつ、`TtSlot::meta` に `META_HD: u32 = 1 << 10` を必ず保持する。
  - 単スレッド `TtTable` だけでなく **並列 `SharedTt` の各スロットにも同一 `META_HD` 伝播を適用** する。
- **部分盤面証明の保全**:
  - `ProofFootprint`（PR #15 5.2, `src/footprint.rs`）は Muse C9–C11 条件を満たす検証済みプリミティブとして保持する。一方、負結果に終わった `LemmaTable` / `DCE` 系の呼び出しは後述の実験 Feature に隔離し、TT ホットループの汚染・複雑化を防ぐ。

### 2.4 最短性証明
- **既定正本**: PR #10 の `BoundedDfpn` + `SharedBounds` + `CertifiedAcyclic`（厳密盤面キー、グラフ同一性束縛、seed sub-budget 分離）を維持する。
- **opt-in `BoundedTtDfpn`（`src/shortest_tt.rs`）の採用条件**:
  - PR #24 で削除・置換された `BoundedDfpn` を復活させ `ShortestEngine::{BoundedDfpn, BoundedTt}` で切り替え可能にする（既定は `BoundedDfpn`）。
  - `BTtSlot::meta` に `BMETA_HD` を実装し、`BoundedTtDfpn` 側にも PR #16 同等の `hd` 汚染伝播および反証シード隔離（あるいは `BoundedTt` 経路からの `NoMate` 証明を `pv_minimal` 保証へ直結させる前の独立検証・予算分離）を導入する。
  - 将来課題（Stage 7 以降）: `pv_minimal = true` を返す境界付き反証（手数制限 `L-2` での不詰）そのものを独立検証するメカニズムの検討。

### 2.5 独立した詰み・不詰検証（Unified Verified Boundary）
- **詰み（`Mate`）**:
  - `ProofDag` 抽出（`MAX_EXTRACT_DEPTH = 2048` 暫定上限付き; 将来課題 F1 として反復抽出へリファクタ）+ `check_proof_dag_for_controlled` + `verify_proof_dag_covering` + `verify_pv`。
- **不詰（`NoMate`）**:
  - `DisproofCertificate`（防御側位置戦略）抽出 + `verify_disproof_certificate`（TT非依存・盤面再生・`ExactBoardKey` ベース・優越非使用）。
  - `DfpnSolver::solve_inner_tt` 出口および `TtSolver::solve_verified` の双方で再検証を必須化する（PR #16 INV-1/INV-6）。
- **テスト基盤の恒久維持**:
  - `tests/tt_soundness_fix_tests.rs`, `tests/tt_adversarial_review_tests.rs`, `tests/tt_fault_injection_tests.rs`（`--features fault-injection`）を CI の常設ゲートにする。
  - PR #16 F4 として設計記録済みの「認証処理全体の共有 `MemoryBudget` 実効制限」を Phase F-2 実装課題として引き継ぐ。

### 2.6 作意・完全性検証
- **評価主指標の統一（Issue #18 / #23）**:
  - **公称手数（無駄合除外後）を主指標**、厳密手数（合法手ベース）を補助指標として `sakui`・ベンチ出力・台帳評価を統一する（`z206` 正解＝公称 43手 / 厳密 49手）。
- **低レベル高速化の取り込み**:
  - PR #24 (6.3) による `src/proof.rs`・`src/sakui.rs` の `make_move`/`unmake_move` + `MoveList` 化を取り込み、検証品質を落とさず後処理コストを削減する。
- **無駄合の探索中処理（Issue #23）**:
  - 探索中枝刈りは `mudaai` 健全性条件（特に中合との区別）が未証明の間は `src/solver.rs` の参照実装に留め、df-pn / TT 本線には直接入れない。

### 2.7 並列探索
- **4096-shard `SharedTt`（PR #15 5.4）** を採用し、スレッドごとに安全な探索帯域分散（band diversification）を維持する。
- **必須の安全改造（Stage 4 マージ前提）**:
  1. `threads > 1` でも `TtSolver::solve_verified` を経由させ、`ProofDag` / `DisproofCertificate` の独立検証失敗時は無条件に `Unknown` へ降格する。
  2. スレッド結果集約で `Mate` と `NoMate` が同一ルートで同時発生（内部矛盾）した場合、**`Mate` 優先（PR #15/24 の現状）を禁止し、即座に `Unknown` 返却＋矛盾イベントカウンタ記録** とする。
  3. 並列 `SharedTt` スロットへ `META_HD` を導入する。

### 2.8 実験機能の Feature Flag・環境変数設計

| Feature / Env | 用途 | 既定状態 | 帰属PR | 本線保持方針 |
|---|---|---|---|---|
| `research-frontier-witness` | Codex PR #5 末端一手再検査 | Feature OFF | PR #5/#6 (`main`) | **維持** |
| `research-tt-raw` | `TtSolver::solve_unverified` / `tt_cert_perf` 用生探索観察 | Feature OFF | PR #16 (F5) | **維持（本番ビルド禁止）** |
| `fault-injection` | API境界への偽判定注入テスト専用 | Feature OFF | PR #16 | **維持（テスト専用）** |
| `research-tt-experiments` *(新規推奨)* | `DCE` / `LemmaTable` / `RT_TT_CYCLE_RESOLVE` 等の研究用切替群を条件コンパイル隔離 | Feature OFF | PR #15/#24 整理 | **新規導入（通常ビルドから実験分岐・構造体サイズ増を隔離）** |
| `RT_TT_ENGINE` / `RT_EST_MODE` / `RT_DELAYED_INTER` / `RT_TT_THREADS` | TT・静的推定・遅延合駒・スレッド数の実行時切替 | 既定 OFF / 1T | PR #12/#15 | **維持** |
| `RT_SHORTEST_ENGINE` *(新規推奨)* | `bounded_dfpn` (既定) / `bounded_tt` (opt-in) の切替 | `bounded_dfpn` | PR #10 / #24b | **新規導入（既定保護のため）** |
| `research-probe-cache`, `research-adaptive-probes`, `research-stagnation` | PR #11 / #14 用 | — | PR #11/#14 | **`main` へは不採用**（各研究ブランチに保存） |

### 2.9 同一目的の重複実装に対する正本選定と旧実装の維持・廃止方針

| 領域 | 競合・重複する実装 | 提案する正本 (Canonical) | 旧実装・代替実装の扱い |
|---|---|---|---|
| **TT エンジン構造** | PR #12/#16 の一体 `Cluster` vs PR #24 の cache-line 分割 `Cluster` + `prfm` | **PR #24 分割 `Cluster` ＋ PR #16 `META_HD` & 非公開化** | PR #12 の旧 `Cluster` レイアウトは #24a 統合時に置換廃止（挙動ではなくレイアウトのみ置換） |
| **TT 公開判定API** | PR #15/#24 `TtSolver::solve -> TtVerdict` vs PR #16 `solve_verified -> TtVerifiedVerdict` | **PR #16 `solve_verified`** | `solve` は crate 内部化、`solve_unverified` は `research-tt-raw` 限定 |
| **最短性探索** | PR #10 `BoundedDfpn` (`src/shortest.rs`) vs PR #24 `BoundedTtDfpn` (`src/shortest_tt.rs`) | **当面 PR #10 `BoundedDfpn` を既定正本**（`BoundedTtDfpn` は `BMETA_HD`・検証後に並行 opt-in） | 旧独立 AND/OR 最短化は既に PR #10 で置換済み。`BoundedDfpn` は安全実績の基準として維持 |
| **基本推定・遅延合駒** | PR #11 `probe_cache`/`adaptive` vs PR #12 `EstMode::Static` + `delayed_interpositions` | **PR #12 `EstMode` + `delayed_interpositions`** | PR #11 は Close 推奨（研究ブランチ保全） |
| **停滞・順列実験** | PR #13 (`codex-probe-*`)・PR #14 (`telemetry`) vs 本線 | **本体には採用しない** | 各研究ブランチ (`research/codex-*`) をアーカイブとして永続保全 |
| **問題台帳・評価枠組** | `bench/problems_phase_t.tsv` 散在 vs PR #22 `bench/corpus/` | **PR #22 `bench/corpus/` が全体台帳の正本** | `problems_phase_t.tsv` / `problems_heldout_stage5.tsv` は台帳の用途別サブセットとして紐付け維持 |
| **リリース最適化設定** | `main` 既定 (`opt-level=3`) vs PR #24 (`lto="thin"`, `codegen-units=1`) | **PR #24 (`lto="thin"`, `codegen-units=1`)**（10%前後の実行速度向上） | dev / test プロファイルはビルド時間確保のため変更しない |
