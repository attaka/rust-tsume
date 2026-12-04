# bench/corpus — 詰将棋ベンチマークコーパス台帳

対応 Issue: #18。詳細報告は `REPORT.md`、比較の実施計画は `COMPARISON_PLAN.md`。

## 収録内容

`corpus.csv`：241件（看寿賞受賞作品234件、okamura-2004『驚愕の曠野』、mate-engine-test のテスト局面6件）。
手数帯別：短編49／中編80／長編60／超長編49／手数未詳3。

項目：`id, title, author, band, nominal_plies_primary（作意手数）, strict_plies_aux（冗長手数の検証状況）, mudaai_status, mudaai_detail, l2_candidate, source, license, sfen, sakui（作意の収録状況）, split, rt, kho_fork, kho_upstream, shtsume, source_detail, notes`

解題成績の主指標は作意手数とし、冗長手数は補助指標として保持する。`mudaai_status` は無駄合の有無・検証状況（検証済み3件：z206・z076・z010、残りは作意走査による推定）、`l2_candidate` は z206 以外の無駄合検証用作品9件（L2 研究の検証対象）を示す。

## 利用条件と配布範囲

- mate-engine-test 由来の6件は MIT License のため SFEN を含む。
- rt リポジトリに既収録の作品（bench の z 系24件、okamura-2004）は SFEN を含む。
- 上記以外の看寿賞作品は、全詰連サイトに明示的なライセンスがないため**利用条件未確認**とし、本台帳（配布用）には SFEN を含めていない。完全版台帳はローカルにのみ保管する。
- 作意手順そのものは本台帳に含めない（収録状況のみを記録）。

## 区分（split）

- `dev`（155件）：開発判断に使用可。既に研究で使用した作品を含む。
- `validation`（52件）：方式の確認用。
- `holdout`（34件）：今後の評価専用。**開発判断（方式の採否・パラメータ選択）に使わない。**

配分は SFEN の SHA-256 ハッシュによる決定論的割当て（既使用作品は dev 固定）。

## 評価設計

- 探索には作品名・作意手数・作者の正解手順を与えない。エンジンへ渡すのは SFEN のみ。
- 作意情報は評価後の照合専用。
- 特定作品の SFEN や作意に依存する特殊処理は禁止。
