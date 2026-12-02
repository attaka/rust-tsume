# 段階的マージ計画・検証基準・既定ON昇格判断

- **重要前提**: 本書は統合の設計図であり、**オーナーの明示承認なしに `main` へのマージ・PR の Close・研究ブランチの削除を行わない。**
- すべての統合段階は **「依存関係」「健全性ゲート（Issue #17 / PR #16）」「変更リスク（既定不変）」** に基づき順序付けた。

---

## 1. 隔離ワークツリーでのドライラン模擬結果（2026-12-02 実測）

`/tmp/rt-merge-sim` 上で `origin/main` (`2db02d7`) を基点に、推奨 Stage 1〜3 の連続統合を実機シミュレーションした（シミュレーション後に一時ワークツリーは削除済み、本番 `main` および `phase-t-stage6` は未変更）。

1. **Stage 1+2 (`PR #13` + `PR #22` + `PR #12` を順に `git merge`)**: コンフリクト **0件**。
2. **Stage 3 (`PR #16` 健全性差分 `git diff origin/phase-t-adaptive-estimation..origin/fix/tt-soundness` を `git apply --index`)**: 12ファイル `+2900/-49` が **コンフリクト 0件** でクリーンに適用完了。
3. **統合後リリースビルド検証（全件パス）**:
   - `cargo test --release --test tt_soundness_fix_tests -- --test-threads=1`: **7/7 passed**
   - `cargo test --release --test tt_adversarial_review_tests -- --test-threads=1`: **11/11 passed**
   - `cargo test --release --test tt_dfpn_tests`: **6/6 passed**
   - `cargo test --release --test dfpn_tests`: **22/22 passed**
   - `cargo test --release --features fault-injection --test tt_fault_injection_tests -- --test-threads=1`: **5/5 passed**（誤判定漏れ 0件）
   - `cargo check --release --features research-tt-raw --example tt_cert_perf`: **エラー 0件**
4. **Stage 4 / Stage 5 候補の競合確認（模擬ベースライン上に `git merge --no-commit` 後 abort）**:
   - `+ PR #15`: Git 自動マージ後のコンフリクト **2ファイル**（`src/dfpn.rs`, `src/tt_dfpn.rs`）。※意味的チェック要 (`tests/tt_dfpn_tests.rs`)
   - `+ PR #24`: Git 自動マージ後のコンフリクト **2ファイル**（`src/dfpn.rs`, `src/tt_dfpn.rs`）。※実際は `src/shortest.rs` の仕様保護のため分割移植（Stage 5a〜5c）を推奨。

---

## 2. 推奨マージ順序（承認後の実行ステータス）

- **Stage 1（実行済み）**: **PR #13**（`bb8084b`）および **PR #22**（`00dc7c1`）を `main` へマージ、**PR #11** を Close（`origin/research/codex-adaptive-probes` 保全）、**PR #14** に研究保存/コード不採用アーカイブ記録を投稿。
- **Stage 0（統合候補PR作成済み）**: `integration/ci-and-research-baseline` — GitHub Actions CI（`.github/workflows/ci.yml`, `bench-corpus.yml`）、統一ベンチランナー `bench/run_corpus_bench.py`、統合計画文書一式。
- **Stage 2+3 一本化（承認方針 §3 準拠）**: PR #12 と PR #16 が完全に包含関係（PR #12 の 21ファイル全件が PR #16 に含まれ、差分 `0ec5ff7..25db16b` が純粋健全性層 12ファイル）であることを確認した上で、**#12 と #16 を一体化した単一統合候補 `integration/pr12-pr16-tt-verified` として提示する**（PR #12 を単独で `main` に残さない）。
- **対象外**: RuleBench (TSRB) は今回の統合範囲から除外して別途研究向けに保留する。

---

### Stage 0: ガバナンス・CI・共通研究基盤整備
- **対象**: `.github/workflows/ci.yml`, `.github/workflows/bench-corpus.yml`, `bench/run_corpus_bench.py`, `docs/integration/*`
- **内容**: `rustfmt`・`clippy`・`default` & `research-frontier-witness` テスト・条件付き `tt_soundness_fix` / `tt_adversarial_review` / `fault-injection`・独立証明検証・代表問題回帰を自動検証し、長時間ベンチは手動トリガー (`workflow_dispatch`) に分離。

---

### Stage 1: 研究記録・ベンチマーク台帳の統合（**PR #13** + **PR #22** — **完了**）
1. **マージ対象PR**: **PR #13** (`research/codex-probe-findings` -> `bb8084b`), **PR #22** (`research/muse/issue-18-benchmark-corpus` -> `00dc7c1`)
2. **前提となるPR**: なし（旧 `main` `2db02d7`）
3. **実績**: 両 PR とも Draft 解除後に無競合マージ完了。全研究ブランチ未削除。

---

### Stage 2: Phase T Stage 1–4 探索基盤（**PR #12**）
1. **マージ対象PR**: **PR #12** (`phase-t-adaptive-estimation` @ `0ec5ff7`)
2. **前提となるPR**: Stage 1（推奨・順序依存なし）および **直後の Stage 3 連続適用予定の確定**。
3. **必要な修正**: PR 本文／注意書きに「TT 経路は opt-in (`use_tt_engine=false`) であり、Stage 3（PR #16）マージ完了まで Issue #17 はオープン維持・生 TT 経路の本番使用不可」が明記されていること（既定 OFF 維持）。
4. **コンフリクト解消方針**: 無競合でマージ可能（`git merge-tree` 実測 CLEAN）。
5. **再実行するテスト**: `cargo test --release --all-targets`, `cargo test --all-targets --features research-frontier-witness`, `rustfmt --check`。
6. **再計測するベンチマーク**: `examples/bench_one` で既定エンジン (`Legacy`, `use_tt_engine=false`) の `z076`/`z010` 動作が `main` と矛盾しないこと、および Stage 4 `T3_T4_tt` の対照値（`z206` ~437ms）確認。
7. **合格条件**: `dfpn_default_configuration_is_unchanged` 含む全テスト合格、既定設定不変。
8. **ロールバック条件**: `fastpath` (`board.rs`/`movegen.rs`) で既存探索に誤合法手・ハッシュ不一致が出た場合、または Stage 3 が遅延して生 TT 経路が誤消費される恐れが生じた場合は即時 revert。

---

### Stage 3: Phase T TT 健全性修正・検証境界の確立（**PR #16 健全性層**）【最重要ゲート】
1. **マージ対象PR**: **PR #16** (`fix/tt-soundness` @ `25db16b` の健全性層差分 `0ec5ff7..25db16b` を Stage 2 後の `main` 上へリベースして統合）
2. **前提となるPR**: **PR #12**（Stage 2）
3. **必要な修正**:
   - PR #16 ブランチを Stage 2 後の `main` にリベースし（または `0ec5ff7..25db16b` の12ファイル差分を新ブランチへ載せ替え）、純粋な健全性層 PR として Ready 化。
   - F1 残存リスク（再帰抽出上限 2048）・F4（メモリ予算は設計のみ）を既知制限としてリリースノートに明記。
4. **コンフリクト解消方針**: 隔離ワークツリー模擬で **コンフリクト 0件**（`git apply --index` で完全適用確認済み）。
5. **再実行するテスト**:
   - `cargo test --release --test tt_soundness_fix_tests -- --test-threads=1` (7/7)
   - `cargo test --release --test tt_adversarial_review_tests -- --test-threads=1` (11/11)
   - `cargo test --release --features fault-injection --test tt_fault_injection_tests -- --test-threads=1` (5/5)
   - `cargo test --release --test tt_dfpn_tests` (6/6) / `dfpn_tests` (22/22) / 全ターゲット
   - `cargo check --release --features research-tt-raw --example tt_cert_perf`
6. **再計測するベンチマーク**: **専有（非競合）マシン上で** `examples/tt_cert_perf` および `bench/problems_phase_t.tsv` 全8問の「生探索 / 抽出 / 検証 / 合計時間 / ピークRSS / Unknown降格件数」を計測し、PR #16 の未完計測（z206, okamura-2004）を補完する。
7. **合格条件**: 故障注入テストで誤判定漏れ 0件、差分行列・220ランダムファズで `oracle_solve` 矛盾 0件、`TtTable` 非公開化・`solve` 非公開化維持、Issue #17 クローズ可能水準の達成。
8. **ロールバック条件**: 独立検証器 (`verify_disproof_certificate` / `check_proof_dag_for_controlled`) と `oracle_solve` の不一致が 1件でも発見された場合。

---

### Stage 4: Phase T Stage 5 統合（**PR #15** 適合リベース版）
1. **マージ対象PR**: **PR #15** (`phase-t-stage5` @ `588d45e` を Stage 3 後 `main` へリベース＋健全性適合したもの)
2. **前提となるPR**: **PR #12**（Stage 2）＋ **PR #16**（Stage 3）
3. **必要な修正（必須）**:
   - **並列 `SharedTt` の検証境界統合**: `threads > 1` でも `TtSolver::solve_verified` 経由を必須化し、並列探索の `NoMate` にも `DisproofCertificate` 抽出＋`verify_disproof_certificate` を義務付ける（失敗時は `Unknown`）。
   - **スレッド間矛盾時の安全化**: `src/tt_dfpn.rs:L1637-1642` の「`Mate` と `NoMate` 矛盾時に `Mate` を優先」する実装を廃止し、**即座に `Unknown` へ降格＋矛盾検出フラグ記録**に修正。
   - **並列 `SharedTt` への `META_HD` 適用**: 単スレッド同様に非終端 `Exact` エントリに `META_HD` を記録・伝播する。
   - **負結果実験の隔離**: `DoubleCountElimination` と `LemmaTable` は `#[cfg(feature = "research-tt-experiments")]` または厳格な opt-in (`default=false`) に閉じ、`TtTable` ホットパスへの性能劣化をゼロに抑える。
   - `ProofFootprint` (`src/footprint.rs`) はそのまま取り込む。
4. **コンフリクト解消方針**: 模擬マージで確認された 2ファイル（`src/dfpn.rs`, `src/tt_dfpn.rs`）および `tests/tt_dfpn_tests.rs` を以下の原則で解消する：
   - **PR #16 の `solve_verified` / `META_HD` / `TtTable` 非公開 / `solve_unverified` 境界を正本として残し**、その内部バックエンドとして PR #15 の `SharedTt`・`use_lemmas`・`double_count_elim` を接続する。
5. **再実行するテスト**: Stage 3 の全スイート＋`footprint_tests` (270/270 変異含む)＋**新規追加する `SharedTt` 多スレッド故障注入・スレッド矛盾 `Unknown` テスト・並列 tiny-TT 追い出し時 `oracle_solve` 比較テスト**。
6. **再計測するベンチマーク**:
   - `okamura-2004` (1T vs 4T vs 8T)、`floodgate_01..10`（1T/8T、認証込み合計時間）、`z206` Full+sakui（公称 43手・厳密 49手）、`zuko_100_kotobuki`（認証込み）。
7. **合格条件**: 4T/8T 並列＋認証有効時に `oracle_solve` 矛盾 0件・故障注入漏れ 0件、`zuko_100_kotobuki` の `ProofDag` 独立検証通過、`DoubleCountElimination`/`LemmaTable` 既定 OFF で 1T 性能退行なし。
8. **ロールバック条件**: 並列探索（`SharedTt` 追い出し・共有競合）下で `solve_verified` が誤判定を許した場合、または 1T 認証コスト・NPS が許容外に悪化した場合。

---

### Stage 5a: PR #24 分割統合 Part A — 基本探索・後処理高速化・調査成果（`PR #24a`）
1. **マージ対象PR**: **PR #24** からチェリーピック／分割した新規 PR `24a`（Stage 6.1 `z206` KHO不一致調査, 6.2 `kind_bb`/LUT/`MoveList`/`Cluster`キャッシュライン分割/`prfm`/thin LTO, 6.3 のうち `proof.rs`/`sakui.rs` `make_move`化, 6.4 `shtsume` 分析と3者比較データ）
2. **前提となるPR**: Stage 4 (**PR #15** 適合版) および Stage 3 (**PR #16**)
3. **必要な修正**:
   - PR #24 の分割 `Cluster` 構造体に **PR #16 の `META_HD` ビット定義と格納/読出ロジックを必ず組み込む**。
   - `pub struct TtTable` へ戻さない（PR #16 のモジュール非公開 `struct TtTable` 維持）。
   - `src/shortest.rs` および `src/shortest_tt.rs` は本 PR には含めない（Stage 5b へ分離）。
   - `RT_TT_CYCLE_RESOLVE` と `Adaptive DCE/Lemmas` は本 PR には含めない（Stage 5c へ分離/不採用）。
4. **コンフリクト解消方針**: `board.rs` / `movegen.rs` / `proof.rs` / `sakui.rs` は PR #24 側を採用し、`tt_dfpn.rs` は Stage 4（`META_HD` + `solve_verified` + `SharedTt`）の上へキャッシュライン分割 `Cluster` と `peek_move_hashes` のみを適用。
5. **再実行するテスト**: 全テストスイート（`fastpath_tests` 含む bitboard/movegen 等価性徹底検証）＋ PR #16 健全性・故障注入全スイート。
6. **再計測するベンチマーク**: `okamura-2004` (1T 目標 1M+ vps、1T/8T 認証込み)、`floodgate_01..10`、PR #22 台帳の dev サブセットで `sakui`/`proof` 高速化効果を再計測。
7. **合格条件**: 既存の全 `Board::generate_checking_moves` / `generate_evasions` / `board_hash` と新高速パスの全テスト完全一致、1T スループット維持、健全性テスト全合格。
8. **ロールバック条件**: `kind_bb` / `unmake_move` の状態不整合（駒損益・王位置・ハッシュズレ）や故障注入漏れが 1件でも検出された場合。

---

### Stage 5b: PR #24 分割統合 Part B — `BoundedTtDfpn` opt-in 統合（`PR #24b`）
1. **マージ対象PR**: 新規分割 PR `24b`（`src/shortest_tt.rs` + `src/shortest.rs` への切替口追加）
2. **前提となるPR**: Stage 5a（`PR #24a`）および Stage 3（`PR #16`）
3. **必要な修正（必須）**:
   - **PR #10 `BoundedDfpn` を削除・置換せず残存**させ、既定は `BoundedDfpn`、opt-in 設定（`ShortestEngine::BoundedTt` / `RT_SHORTEST_ENGINE=bounded_tt`）で `BoundedTtDfpn` を選べる構造にする。
   - **`BTtSlot::meta` に `BMETA_HD` を実装**し、手数制限付き探索での `Exact` / `Disproven` / `Proven` エントリに経路依存汚染保護を導入する。
   - 対 `BoundedDfpn` / `oracle_solve` の tiny-TT（強制追い出し）下・循環局面・合駒局面・優越 ON/OFF での差分テストと敵対的テストを新規作成する（Muse による独立レビュー推奨）。
4. **コンフリクト解消方針**: `src/shortest.rs` の旧 `BoundedDfpn` 削除を差し戻し、ファサード関数内で設定フラグにより `BoundedDfpn` と `BoundedTtDfpn` を分岐させる。
5. **再実行するテスト**: `shortest_tests`, `proof_tests`, `sakui_tests`, 新規 `shortest_tt_adversarial_tests`、および z076/z010/z147/z206/z027/muso_030/toybox_01/toybox_03 の `Full` 検証。
6. **再計測するベンチマーク**: 専有環境で 7問の `Full` モード実行（特に `z206` `post_ms`: `BoundedDfpn` vs `BoundedTtDfpn`, `pv_minimal`, 公称43手/厳密49手）。
7. **合格条件**: `BoundedDfpn` 既定経路の一切の退行ゼロ、`BoundedTtDfpn` での tiny-TT/循環/優越差分テストで `oracle_solve` および `BoundedDfpn` との最短手数矛盾ゼロ。
8. **ロールバック条件**: `BoundedTtDfpn` が真の最短手数より長い（または偽の最短手数）を主張する反例が 1件でも見つかった場合。

---

### Stage 5c: PR #24 分割統合 Part C — `RT_TT_CYCLE_RESOLVE` 実験隔離導入（`PR #24c`）
1. **マージ対象PR**: 新規分割 PR `24c`（`RT_TT_CYCLE_RESOLVE` のみ。**Adaptive DCE / Adaptive Lemmas は本体へは統合せず `phase-t-stage6` に保存**）
2. **前提となるPR**: Stage 5a（`PR #24a`）および Stage 3（`PR #16`）
3. **必要な修正（必須）**:
   - `#[cfg(feature = "research-tt-experiments")]` または厳格な `default = false` + `solve_verified`（`verify_disproof_certificate`）必須通過の下に隔離。
   - `min_c_cyc >= my_depth` 条件による循環昇格（`src/tt_dfpn.rs:L3003-3074`）が **真の GHI・非最深祖先経由の循環・兄弟間合流** で誤って `hd=false` 昇格を起こさないか、Muse の `graph_model` / 独立オラクルによる **敵対的反例探索と形式的不変条件検証** を実施。
4. **コンフリクト解消方針**: Stage 5a 後の `src/tt_dfpn.rs` に安全条件付きフックを追加するのみ。
5. **再実行するテスト**: 新規 `cycle_resolve_adversarial_tests`（最小不動点オラクル差分・`hard_fg01/02/04` 検証・220ランダムファズ `cycle_resolve=true`）＋ PR #16 故障注入スイート。
6. **再計測するベンチマーク**: `stage6_5_ablation_cycle.csv` 条件（23局面、既定 OFF vs ON、認証あり・専有環境）。
7. **合格条件**: 独立検証器通過のもとで `hard_fg01/02/04` 解決再現かつ全差分・ランダムファズ矛盾 0件。
8. **ロールバック条件**: `cycle_resolve=true` により内部生エンジンが偽 `NoMate` を生成（たとえ `solve_verified` が後段で弾いたとしても `Unknown` 降格率悪化・内部不変条件破綻を確認）した場合、本体導入を見送り分類 E（研究保存）へ移す。

---

### 非マージ PR の扱い（オーナー承認後実施）
- **PR #14 (`research/codex-stagnation`) [分類 E]**: コード（`src/dfpn/telemetry.rs` 等）は `main` へマージしない。オーナー承認を得て PR #14 は成果記録（`docs/research/codex/stagnation`）のみ docs 専用 PR に切り出すか、そのまま Close しブランチ `research/codex-stagnation` を永続保全する。
- **PR #11 (`research/codex-adaptive-probes`) [分類 F]**: `main` との競合・PR #10 前の分岐・新規解題 0・Phase T との重複を理由に、オーナー承認を得て PR を Close する（ブランチ `research/codex-adaptive-probes` は削除せず保全）。

---

## 3. 既定ON化（Default Promotion）の昇格判断表

**原則: 「main にマージすること」と「既定 ON（Default）にすること」は完全に分離して判断する。**

| 機能名 | マージ方針 | 既定ON可否 | 定量根拠・健全性理由 | 既定ONへの昇格条件（全て満たすこと） |
|---|---|---|---|---|
| **固定メモリTTエンジン** (`use_tt_engine` / `RT_TT_ENGINE`) | Stage 2+3+5a で統合（`solve_verified`必須） | **当面 既定OFF維持** | 速度・解題力（`z206` 437ms, `zuko_100` 17.4s）は圧倒的だが、PR #16 認証コスト（特に長手数 z206/okamura での抽出・検証時間と RSS）の専有再計測が未完了。F1 スタック再帰制限・F4 メモリ制限・GHI 下の `dom_disproven` 条件付き健全性も未解消。 | (1) Issue #17 完了（Stage 3統合）、(2) Issue #18 コーパス dev/val 上の専有条件で認証込み性能・Unknown 降格率が非 TT を上回る、(3) F1 反復抽出または十分スタック安全性＋F4 `MemoryBudget` 実装。 |
| **並列探索** (`SharedTt` / `RT_TT_THREADS`) | Stage 4 で統合 | **既定 1T 維持（OFF相当）** | 8T で 4.39x スピードアップは確認されたが、現時点の PR #15/24 は認証境界未接続・`META_HD` 未対応・スレッド矛盾時 `Mate` 優先バグあり。マルチスレッド実行はライブラリ利用側の CPU/メモリ予算制約も受ける。 | (1) Stage 4 安全修正（`solve_verified`＋`META_HD`＋矛盾時 `Unknown`）完了、(2) 並列での確定判定非決定性/競争による誤判定ゼロの大量ファズ通過、(3) 明示設定または CLI 既定値ポリシー合意。 |
| **BoundedTtDfpn** (`src/shortest_tt.rs`) | Stage 5b で `BoundedDfpn` と並行 opt-in 統合 | **既定OFF維持**（既定は `BoundedDfpn`） | `z206 post_ms` 42.2s -> 1.67s (25.2x) は非常に魅力的だが、`BTtSlot::meta` に `BMETA_HD` が無く、独立敵対的レビューも未実施。また最短性保証の独立検証器が存在しない状態で固定 TT 追い出しを既定にするのは危険。 | (1) `BMETA_HD` 実装、(2) Muse 等による独立敵対的レビューと tiny-TT/循環/優越差分テスト通過、(3) dev/val コーパスで `BoundedDfpn` との手数完全一致確認。 |
| **`RT_TT_CYCLE_RESOLVE`** | Stage 5c で `research-tt-experiments` 隔離統合 | **絶対に既定OFF** | `hard_fg01/02/04` 不詰解消に有効な一方、最小循環深さ判定 (`min_c_cyc >= my_depth`) で `hd` 汚染を消して永続化する機構は数学的証明および Muse 級グラフ反例監査が未実施。 | (1) 独立グラフモデル＋オラクル大規模差分テストで反例 0、(2) 健全性証明（または正当性定理の明文化）と敵対的レビュー承認、(3) 認証境界での降格増加なし。 |
| **`DCE`** (`RT_TT_DCE`) | Stage 4 で研究隔離（`default=false`） | **既定OFF（昇格見送り）** | PR #15 (5.1) 実測で held-out `floodgate` 解決率が **11/11 -> 7/11 に低下**・RSS +96MiB。明確な負の実験結果。 | 原則昇格しない。アルゴリズムを根本刷新しない限り研究用記録に留める（維持コストが重ければ将来整理対象）。 |
| **`LemmaTable`** (`RT_TT_LEMMAS`) | Stage 4 で研究隔離（`default=false`） | **既定OFF（昇格見送り）** | PR #15 (5.3) で双王（実戦型）局面は全バイパス、`okamura-2004` の NPS が **-3.2% 悪化**。正の純増が確認できていない。 | `ProofFootprint` を活用した双王対応・低オーバーヘッド設計の新規提案と優位性実測が出るまで昇格しない。 |
| **Adaptive DCE / Lemmas** (`RT_TT_DCE_ADAPTIVE` / `RT_TT_LEMMAS_ADAPTIVE`) | **本体非採用**（Stage 5c 対象外・`phase-t-stage6` ブランチ保存） | **既定OFF（本体実装も不採用）** | PR #24 (6.5) 自身の評価で有効性が乏しく、`src/tt_dfpn.rs` の分岐・構造体肥大化の保守コストだけが残るため。 | 本体復帰の予定なし。PR #24 ブランチ (`phase-t-stage6`) に研究成果として保全し、本流コードには持ち込まない。 |
