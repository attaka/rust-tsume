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

## 未確認・対象外

- 上記5ブランチ以外の研究ブランチ（例：`research/autonomous-c9plus-20261202`、`research/soundness-counterexamples`）は本マニフェストの対象外であり、今回の照合は実施していない。
- スナップショット方式の性質上、リモートのコミット履歴はローカル履歴の複製ではない。履歴の確認はローカルコミットSHAと Bundle を正とすること。
