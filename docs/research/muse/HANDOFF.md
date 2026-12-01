# HANDOFF — research/soundness-counterexamples

第3の独立研究開発エージェント（テーマ：反例駆動による探索アルゴリズムの
健全性検証）の引き継ぎファイル。利用枠切れ・セッション交代に備え、
**各コミットのたびに現状をここへ反映する**。

## 担当範囲と競合回避

- 基準点：`main` = `85bed7c`（PR #6 ProofDag マージ済み）。
  調査時点（2026-12-01 22:17 JST）でオープン PR は **0件**。
- 既存ブランチ：`phase-a-soundness`, `phase-b-bench`,
  `phase-b2-root-rebuild-budget`, `phase-c1-proof-dag`,
  `phase-e1-oracle-v2`, `research/codex-frontier-witness`。
- Codex 担当（探索効率・推定再利用）／Antigravity 担当（ProofDag・
  証明再利用・最短化＝Phase C/S）とは対象が重ならない。
  本ブランチは AGENTS.md §5-5 / ROADMAP Phase E-2・E-3 のうち
  **検証基盤（抽象 AND/OR グラフの反例探索）** のみを担当する。
- 本体アルゴリズム（`src/dfpn.rs`, `src/solver.rs`, `src/proof.rs` 等）は
  **変更しない**。追加は新規ファイル＋`src/lib.rs` へのモジュール登録
  1行のみ。不具合が本体で確認できた場合は、修正せず最小反例と
  回帰テスト（本体修正後に通るべきテストは `#[ignore]` 明記）で報告する。

## 作業状態

- [x] 調査：最新 main・オープン PR・AGENTS.md・ROADMAP・
      LONG_MATE_ROADMAP・GHI.md・SEMANTICS.md を確認
- [x] 独立ブランチ `research/soundness-counterexamples` 作成
- [ ] コミット1：本ファイル＋`SOUNDNESS.md`（仮説・設計・数学的根拠）
- [x] コミット2：`src/soundness.rs` 生成器＋独立参照ソルバー＋戦略検証器
- [x] コミット3：グラフ版 df-pn モデル＋比較ハーネス
- [x] コミット4：縮約器＋`examples/hunt_soundness.rs`
- [x] コミット5：将棋レイヤ不変条件テスト（予算単調性・再利用・手数制限）
- [x] コミット6：ハント実行・結果を `SOUNDNESS.md` へ記録・回帰テスト化
- [ ] 最終：全テスト＋clippy（新規コード分）＋PR 提出（10点報告）

## 再開手順

```sh
git checkout research/soundness-counterexamples
cargo test --release soundness   # 検証基盤のテスト
cargo run --release --example hunt_soundness -- --seeds 0..2000
```

## 未解決・注意

- グラフ版 df-pn は rt 本体の**モデル**であり、本体そのものではない。
  モデルで見つけた反例は「本体でも再現するか」を将棋レイヤで
  確認して初めて本体の不具合と呼ぶ（`SOUNDNESS.md` §5 の区別）。
- `oracle::solve_graph` は既存の参照実装（Phase E-1 で検証済み）。
  本研究の参照ソルバーはそれと**別アルゴリズム**（上限付きトップダウン
  再帰）で実装し、既存オラクルとも三者比較する。

## 追記（2026-12-01 22:40 JST）

- Issue #7（共有ゴール正本）を確認し、本作業が Muse 担当
  （反例駆動の独立検証＋ベンチマーク用オラクル）と一致することを
  確認した。ハンドオフ置き場は本ファイル（`docs/research/muse/`）。
- 結果：層B 三者一致 600 件／Phase S 不変条件／層A ハント
  15,000 比較で不一致 0 件＋手作業構成の GHI 反例 1 件
  （モデル限り、本体不具合ではない）／層C 不変条件は全て保持。
  詳細は `SOUNDNESS.md` §6、未解決は §7。
- 次の作業：z206 段階分離ベンチ（Issue #7 後続マイルストーン）。

## 追記（2026-12-01 22:52 JST）— PR提出済み

- PR #8: https://github.com/attaka/rust-tsume/pull/8
  （head `2cf0509`、スナップショットpush 4コミット：
  `f6b5537` / `817f22a` / `43c71ea` / `2cf0509`、基準 `85bed7c`）
- 全テスト 126 passed / 0 failed / 1 ignored、clippy新規分 0 件。
- ローカル作業ツリー：`~/workspace/shogi/rust-tsume-soundness`
  （ブランチ `research/soundness-counterexamples`、ローカル
  コミット履歴はスナップショットpushのためGitHub側と別系統）。

## 追記（2026-12-01 23:05 JST）— レビュー修正

- PR #8 レビュー（P1×2・P2）に対応：`check_distances` の
  Or 最小距離検査、`check_nomate_region` の詰み終端拒否、
  negative テスト 3 件追加、z076 上限テスト強化、集計表の
  転記誤り（2,413→2,418）と 68% の対象範囲の明記を修正。
- 次の研究課題（本人指示）：GHI 応急策で失われた正しい反証の
  安全な回復（TCA／経路依存反証の分離／履歴条件付き反証
  キャッシュ／SCC 循環解決の比較）。z206 段階分離ベンチと
  並行し、本体実装とは競合させない。

## 追記（2026-12-01 23:15 JST）— 自己改善サイクル開始

- 本人の指示で最低5回の自己改善サイクルを開始。研究状態は
  `docs/research/muse/` の6ファイル（HANDOFF／HYPOTHESES／
  EXPERIMENTS／FAILURES／NEXT／METRICS）で維持する。
- サイクル1（検証器の健全性）実装・計測まで完了：
  証明書全列挙（n=5で746万割当て、異常受理0）と
  ミューテーション85,500件（全件拒否）。C1-H2は当初の
  全域形が列挙自身により反証され、領域局所の契約へ精密化
  （FAILURES.md F5）。独立サブエージェントによる敵対的
  レビューを実施中。結果を受けて修正コミットを追加する。
- z206段階分離ベンチは別worktreeで実行中（結果待ち）。
