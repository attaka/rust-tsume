# SHARE_MANIFEST — rt 統合研究の GitHub 共有記録

作成：2026-12-02（共有再実行時）
リポジトリ：https://github.com/attaka/rust-tsume

## 位置づけ

- 履歴の正本はローカルコミットと Git Bundle であり、リモートの各ブランチは**内容共有用のスナップショット**である（スナップショット方式のため、リモートのコミットSHAはローカル元コミットのSHAとは一致しない）。
- 照合方法：ローカル各ファイルの blob SHA（`git hash-object`）と、GitHub API で取得したリモートブランチのツリーの blob SHA を全件比較した（照合スクリプト `~/workspace/shogi/share-push-work/verify_tree.py`）。
- main へのマージはしていない。main の HEAD は共有作業の前後とも `2db02d7709b8b81f825366652047ba43e9d84294` で不変。

## ブランチ別記録

### 1. research/integration-phase1（統合ドキュメント＋INT-1成果）
- ローカル元コミット：`1bbb3adf6165d3becf680222af4563e39becf347`（ツリー `~/workspace/shogi/rust-tsume-integration`）
- リモートSHA：`69c2061bdb3d046d47b737fc986180c6183b35f9`
- URL：https://github.com/attaka/rust-tsume/tree/research/integration-phase1
- 照合結果：共有対象146ファイル全件が内容一致（差異0、ローカルのみ存在するファイル0）。リモート側にのみ存在する12ファイル（`src/shortest.rs`、`bench/results/phase_s_*.csv` 等）は、このブランチの土台に含まれる Phase S 由来のファイルで、共有対象の欠落ではない。
- 含むもの：統合研究ドキュメント一式、`docs/research/muse/INT1_Z206.md`、`INT1_RAW_RESULTS.txt`、`INT1_RAW_LINES.txt`、Phase T／因子分離の生データと再現スクリプト。
- 先行スナップショット（いずれも今回の最新版に置き換え済み）：`b5197d312fee1a22e33f7d88611db6a90e927187`（138ファイル）、`845c02861d62cc7b0ebaf2bc54befac241c5d8c8`（143ファイル、ローカル元 `728d062`）。
- 同期記録：`~/workspace/shogi/rust-tsume-integration.muse-github-snapshot-sync.json`

### 2. research/int1-z206-main（INT-1 計測ハーネス）※今回新規作成
- ローカル元コミット：`ed0f05a4be70d07445358079f58de3868ff2b5a0`（ツリー `~/workspace/shogi/rust-tsume-int1-main`、起点 main `2db02d7`）
- リモートSHA：`859a862abb1d5989ab0a88479cd374e1285d7264`
- URL：https://github.com/attaka/rust-tsume/tree/research/int1-z206-main
- 照合結果：105ファイル全件が完全一致（ローカルのみ／リモートのみ／内容差異いずれも0）。
- 含むもの：`examples/int1_z206.rs`、`int1_lines.txt`、`int1_results.txt` ほか main 起点の全ファイル。
- 同期記録：`~/workspace/shogi/rust-tsume-int1-main.muse-github-snapshot-sync.json`

### 3. fix/tt-soundness（TT健全性修正）
- ローカル元コミット：`2561d7f23db7e532da7fcaf30ef61dc8269956af`（ツリー `~/workspace/shogi/tt-soundness/rt`）
- リモートSHA：`2bbe20574365cbbb615929d81df116c2633d55b4`
- URL：https://github.com/attaka/rust-tsume/tree/fix/tt-soundness
- 照合結果：118ファイル全件が完全一致（今回再照合済み）。
- 含むもの：反証証明書と独立検証器の実装、`tests/tt_soundness_fix_tests.rs`、設計文書。
- 同期記録：`~/workspace/shogi/tt-soundness/rt.muse-github-snapshot-sync.json`
- 状態：未マージ（マージは承認制）。
- **追記（2026-12-02、敵対的レビュー反映）**：ローカル元コミット `cee929c`（`7e3fe63` 攻撃テスト群＋`0916842` F1抽出深さ上限＋`def76b3`／`cee929c` レビュー文書）を追加スナップショット。リモートSHA：`ebfd89659ecf88f129a360178d7345e4fa4b3462`（中間スナップショット `b67b19face2b40ae537427204cfd8987b4966a1e` を経由）。照合結果：121ファイル全件が blob SHA 完全一致（不足・余分・不一致いずれも0）。含むもの（追加分）：`tests/tt_adversarial_review_tests.rs`、`examples/tt_cert_perf.rs`、`docs/tt_adversarial_review.md`、`src/tt_dfpn.rs` の更新。状態：未マージのまま。
- **追記（2026-12-02、PR #16追加対応反映）**：ローカル元コミット `ffeafe0`（`a3a55da` F5 API制限＋`478aafb` 故障注入＋`004bfe0` F3注記修正＋`ffeafe0` 範囲整理・マージ戦略・F1残存リスク・F4設計の文書）を追加スナップショット。リモートSHA：`25db16b612674e9c680a690ceea4aa3c1e790691`。照合結果：同期記録は123ファイル分を登録済み。完了確認（2026-12-02）で、`cee929c..ffeafe0` の変更ファイル全10件のリモート blob SHA とローカル blob SHA の一致を個別に読み戻し確認し、PR #16 の head が `25db16b` であること、変更のないファイルは前回ラウンドの121ファイル全件照合を引き継ぐことを確認した。PR #16 は draft・未マージのまま（本文訂正済み、関連 Issue #17 作成済み）。追加対応への独立レビューは全観点 survive・低指摘6件（文書面のみ）・条件付き採用可。最終記録は `TT_PR16_FOLLOWUP.md`（本フォルダ）。状態：未マージのまま。

### 4. research/n1-disproof-dag（N1：Certified DisproofDag 最小構成）
- ローカル元コミット：`1ce07b18ed2079d19eeeb0f2fc5ae86609d83cc2`（ツリー `~/workspace/shogi/rust-tsume-n1` の現行HEAD。全145ファイルの内容がこの状態と一致することを今回照合した）
- リモートSHA：`84c85bcac5986204379d4c0c524618f8b20c3d4b`
- URL：https://github.com/attaka/rust-tsume/tree/research/n1-disproof-dag
- 照合結果：145ファイル全件が完全一致（今回再照合済み）。
- 含むもの：`docs/research/muse/N1_DESIGN.md`、`N1_RESULTS.md`、実装、実験ハーネス（`examples/n1_eval.rs`、`examples/n1_adv_probe.rs`）。
- 同期記録：`~/workspace/shogi/rust-tsume-n1.muse-github-snapshot-sync.json`

### 5. phase-t（Phase T 評価・因子分離）
- ローカル元コミット：`c85f1f31158011eb8993b2222ced8d975dfe0bf7`（ツリー `~/workspace/shogi/phase-t-eval/rt`）
- リモートSHA：`c8cbe0d8cc20c1219b0fc3ae9570fca79c5106f9`
- URL：https://github.com/attaka/rust-tsume/tree/phase-t
- 照合結果：116ファイル全件が完全一致（今回再照合済み）。
- 含むもの：Phase T 系のソースと計測修正。生データ（`factorial_raw.tsv` 等）と再現スクリプトは research/integration-phase1 側にも収録。
- 同期記録：`~/workspace/shogi/phase-t-eval/rt.muse-github-snapshot-sync.json`

### 6. research/l1-measurement（L1ボトルネック計測）
- ローカル元コミット：`1f5ae4d`（ツリー `~/workspace/shogi/rust-tsume-l1`）
- リモートSHA：`a80db185d321fa1bf069640aa6974ad932d64ae5`
- 照合結果：155ファイル全件が blob SHA 完全一致（同期記録JSONに記載）。
- 同期記録：`~/workspace/shogi/rust-tsume-l1.muse-github-snapshot-sync.json`

### 7. research/muse/issue-19-l2-factorization（L2因子分離計測、Issue #19）※2026-12-02新規作成
- ローカル元コミット：`28fdb8f303c988f9e493cc1c19d485ccad839977`（ツリー `~/workspace/shogi/rust-tsume-l2`、起点 L1 `1f5ae4d`）
- リモートSHA：`0193d74e1578c831b956d7831fe22aa062f6a7d0`
- 照合結果：158ファイル全件が blob SHA 完全一致（ローカルのみ／リモートのみ／内容差異いずれも0、今回照合済み）。
- 含むもの：L2計装（`src/dfpn.rs`・`src/tt_dfpn.rs`）、`examples/l2_measure.rs`、`examples/l2_board_bench.rs`、`run_l2.py`。報告書と生データは本フォルダの `L2_RESEARCH.md` と `l2_raw/`。
- 同期記録：`~/workspace/shogi/rust-tsume-l2.muse-github-snapshot-sync.json`
- 状態：未マージ（研究ブランチ）。

### 8. research/muse/issue-23-mudaai-v2（無駄合意味論v2研究、Issue #23）※2026-12-02新規作成、同日凍結・保全
- ローカル元コミット：`5e735883`（ツリー `~/workspace/shogi/rust-tsume-mudaai-v2`、起点 L2 `28fdb8f`。ハーネス `4195fcd`＋報告書 `5e73588`）
- リモートSHA：`b1c6722010368745db96caf1a3195075ba444d1e`
- 照合結果：202ファイル全件が blob SHA 完全一致（ローカルのみ／リモートのみ／内容差異いずれも0、今回照合済み）。
- 含むもの：計測ハーネス（`examples/mudaai_v2_bench.rs`、`examples/mudaai_diff_hunt.rs`、`run_mudaai_v2.sh`）、報告書と生データ（`docs/research/issue23/MUDAAI_V2_RESEARCH.md`、`docs/research/issue23/mudaai_v2_raw/`）。報告書の正本は本フォルダの `MUDAAI_V2_RESEARCH.md`。
- 同期記録：`~/workspace/shogi/rust-tsume-mudaai-v2.muse-github-snapshot-sync.json`
- 状態：未マージ（研究ブランチ）。2026-12-02 18:17の凍結指示により新規サイクル停止。未完部分は報告書§6に明記。Phase D（Claude独自研究）として統合対象。

## 未確認・対象外

- 上記5ブランチ以外の研究ブランチ（例：`research/autonomous-c9plus-20261202`、`research/soundness-counterexamples`）は本マニフェストの対象外であり、今回の照合は実施していない。
- スナップショット方式の性質上、リモートのコミット履歴はローカル履歴の複製ではない。履歴の確認はローカルコミットSHAと Bundle を正とすること。
