# BENCHMARK_CORPUS — 詰将棋ベンチマークコーパスの整備

作成：2026-12-02（Muse、コーパス整備系統）。対応 Issue：[attaka/rust-tsume #18](https://github.com/attaka/rust-tsume/issues/18)。基点：main `2db02d7709b8`。関連：Issue #7（共有研究目標）、Open PR #11〜#16（対象の重複なしを確認）。

## 冒頭サマリ

- **収集した作品数：241件**（台帳 `corpus.csv`）。内訳：看寿賞受賞作品 234件（本編226＋修正図・改良図8）、okamura-2004『驚愕の曠野』1件、mate-engine-test のテスト局面 6件。
- **手数帯別**：短編（〜15手）49件／中編（16〜50手）80件／長編（51〜150手）60件／超長編（151手〜）49件／手数未詳 3件。最長は橋本孝治『ミクロコスモス』改良図の公称1525手。
- **出典と利用条件**：mate-engine-test は MIT（再配布可）を確認。看寿賞作品の出典は全詰連（zentsumeren.web.fc2.com）の作品別一覧表と公開KIFで、**サイトに明示的なライセンスがないため全件「利用条件未確認」**とし、GitHub へ push する配布用台帳からは SFEN を除外した（ローカル台帳にのみ保管）。shtsume は MIT（エンジン本体のみ、問題集の同梱なし）。上流 KHO にも問題集の同梱なし。
- **台帳の場所**：配布用 `~/workspace/shogi/benchmark-corpus/corpus.csv`（GitHub ブランチ `research/muse/issue-18-benchmark-corpus` の `bench/corpus/` に保存）。完全版（SFEN 含む）はローカルのみ `~/workspace/shogi/benchmark-corpus/corpus_full_local.csv`。
- **エンジン利用可能性**：KHO fork バイナリ利用可（`KomoringHeights-by-gcc`、fork main f6ea1320 系）。shtsume はローカル未導入だったが、MIT ソースを gcc でビルドできることを実機確認した（バイナリをローカル保管）。rt は各 worktree のビルド基盤（bench/run_matrix.py）が利用可。
- **holdout：34件**（看寿賞作品から SFEN ハッシュで決定論的に選定。開発判断に使わない）。
- **残課題**：比較実行そのもの（Step 2 以降・専有条件）、看寿賞作品の利用条件の確認（全詰連への確認は未実施）、作意の完全照合、厳密手数の検証（大半が未検証）。

## 1. 調査結果（出典別）

### 1.1 rt リポジトリ内の既存問題集
- `bench/problems_core.tsv`（5件：z076・z027・z147・z206・z010）、`problems_smoke.tsv`（2件）、`mid_dfpn_a.tsv`（6件）、`mid_dfpn_b.tsv`（6件）、`mid_nominal_short.tsv`（14件）。重複を除く **24件**で、全て看寿賞作品（z 番号＝看寿賞 No.）である。これらは台帳で `dev` に分類し、SFEN はリポジトリ既収録のため配布用台帳にも含めた。
- `tests/*.rs` には SFEN リテラルが約140件あるが、大半は合成した小規模な回帰テスト局面であり、作品台帳の対象外とした（回帰基盤として現状のまま維持）。
- okamura-2004『驚愕の曠野』（公称59手）は phase-t-eval worktree の `docs/research/codex/okamura.tsv` に収録され、rt 研究ブランチで共有済み。台帳に独立項目として収録した。
- **注意（別図の混同防止）**：看寿賞版の『驚愕の曠野』（z134、岡村孝雄、公称55手）は okamura-2004 と玉位置・公称手数が異なる**別図**である。台帳の両項目に混同禁止の注記を付けた。

### 1.2 看寿賞データベース（`~/workspace/kanju-database`）
- 全詰連の作品別一覧表に載る看寿賞受賞作品 234件（昭和25年〜令和7年）の KIF を 2026-11-30 に収集済み。`works.json` に SFEN と収録手順（作意）が、`index.csv` に作者・作品名・手数・発表誌・完全性が、`solve_report.csv` に KHO fork の解題実績がある。本整備ではこれらを台帳へ統合した。
- KHO fork 解題実績（既知分）：**221件 mate 発見／13件 timeout**。条件は KomoringHeights-optimized（fork main f6ea1320）、USI `go mate`、USI_Hash 512MB、制限時間は公称手数により 120／180／240／300 秒。注意：`go mate` の結果は「制限内で詰みを発見したか」であり、完全性証明（verifywork）とは別物。また公称より短く解けた作が11件あり（余詰候補。修正図のある作品を含む）、台帳の KHO 実績は発見手数つきで記録した。
- 利用条件：全詰連サイトに明示的なライセンス表示を確認できなかった。したがって看寿賞作品の SFEN・作意は**配布物に含めない**。台帳（配布用）には書誌情報と自前の計測記録のみを載せ、SFEN 欄は除外注記とした。ローカル台帳（完全版）は評価実行用に SFEN を保持する。
- 手数データの欠陥：z028・z130 は一覧表の手数が 0 手（未詳）。台帳では「未詳（元データ0手）」と明記した。

### 1.3 KHO（上流・fork）
- 上流は komori-n/KomoringHeights。リポジトリ内に問題集の同梱は確認できなかった（SFEN はコード内の処理対象としてのみ出現）。
- 本人の fork（KomoringHeights-optimized）は GPLv3（YaneuraOu 由来の Copying.txt）。バイナリ `source/KomoringHeights-by-gcc`（ELF x86-64、2026-12-01 ビルド）が実行可能な状態で存在する。
- fork の `works/hard`・`hard2` には難問キャンペーン用の派生データ（jsonl 等）があるが、出典が看寿賞作品と重なるため独立コーパスとしては数えない。

### 1.4 shtsume
- hkijin/shtsume（MIT License、棋人氏）。USI 対応の詰将棋エンジンで、問題集の同梱はない。Windows/macOS 向けリリースが主だが、C ソースと Makefile があり、**本 VM（Linux, gcc）でビルド成功を確認**した（警告のみ、所要は数十秒級）。バイナリは `~/workspace/shogi/benchmark-corpus/tools/shtsume` に保管した（GitHub へは push しない）。
- 解題実績は全件未検証（今後の比較フェーズで測定）。

### 1.5 mate-engine-test（komori-n、MIT）
- KHO 向けのテスト基盤。`tests/tests.yaml` に基本詰み2件、不詰2件（うち千日手1件）、最短手数つき2件（3手・15手）の計6局面。作品コーパスではないが、エンジン間の回帰・不詰判定のスモークセットとして台帳に収録し `validation` に分類した。MIT のため SFEN も配布用台帳に含めた。

### 1.6 その他の公開データベース
- 江戸期の古典作品集（図巧等）は作品自体は古いが、デジタル化された問題集で利用条件を明示した一次ソースを確認できなかったため、今回は収集しなかった（残課題）。
- 詰将棋パラダイス等の商業誌作品は利用条件の観点から収集対象外とした。

## 2. 台帳の設計

### 2.1 項目
`id / title（作品名）/ author（作者）/ band（手数帯）/ nominal（公称手数）/ strict（厳密手数の検証状況）/ source（出典）/ license（利用条件）/ sfen / sakui（作意の収録状況）/ split（区分）/ rt / kho_fork / kho_upstream / shtsume（各エンジンの解題実績）/ source_detail / notes`

- 厳密手数は、検証済みの記録がある作品だけを明記し、他は全て「未検証」とした。既知分：z206＝厳密49手を Phase S が記録（独立した最短性検証は未完）、z010＝厳密19手を確認済み、z076＝厳密9手（Phase S 記録）、z147＝未確定。
- 解題実績は既知分のみを記録し、未測定は「未検証」と明記した。推測で埋めていない。
- 作意は「収録あり（KIF 収録手順。評価後の照合専用）」のように**状態のみ**を配布用台帳に記録し、手順そのものは配布物に含めない。

### 2.2 分割方針（dev／validation／holdout）
- 既に研究で使用した作品（rt bench 収録の24件、z134、z069、z69-1）は `dev`（見てしまった以上 holdout にはできない）。
- 残りの看寿賞作品は SFEN の SHA-256 ハッシュの下位桁で決定論的に配分した：holdout 約20%（34件）、validation 約20%（51件）、dev 残り。mate-engine-test の6件は `validation`。
- 結果：**dev 155件／validation 52件／holdout 34件**。
- **holdout の運用**：今後の評価専用とし、開発判断（方式の採否・パラメータ選択）に使わない。holdout の内訳は台帳に記録するが、性能改善の議論では個別結果を根拠にしない。

### 2.3 評価設計（過学習の防止）
- 探索には作品名・公称手数・作者の正解手順を**与えない**。エンジンへ渡すのは SFEN のみとする。
- 台帳の作意情報は評価**後**の照合（作意一致・別解・余詰の判定）専用とする。
- 特定作品の SFEN や作意に依存する特殊処理は禁止（リポジトリ AGENTS.md の "No problem-specific hardcoding" と同一）。
- 作品固有の特徴に基づく改善は、同種の未知作品（validation／holdout）でも有効であることを確認してから採用する。

## 3. エンジン利用可能性

| エンジン | 状態 | 備考 |
|---|---|---|
| rt（rust-tsume） | 利用可 | bench/run_matrix.py＋examples/bench_one.rs。main `2db02d7` が基点 |
| KHO fork（KomoringHeights-optimized） | 利用可 | バイナリ `~/workspace/shogi/kho/KomoringHeights-optimized-main/source/KomoringHeights-by-gcc`。fork main f6ea1320 系、GPLv3 |
| KHO 上流（komori-n/KomoringHeights） | 未導入 | 必要時にビルド（C++、Bazel 等の構成は未確認） |
| shtsume（hkijin/shtsume） | ビルド確認済み | MIT。`~/workspace/shogi/benchmark-corpus/tools/shtsume` に保管。USI 対応 |

## 4. 比較の枠組み（実施計画）

実際の比較実行は本整備には含めない。Step 2 以降、専有条件（他系統の重いジョブが走っていない状態）で以下により実施する。

### 4.1 統一条件
- 同一 CPU・スレッド数（各エンジン単一スレッドを既定とし、変更時は全エンジン同条件）、メモリ上限（USI_Hash 等を同一値に設定し、実 RSS も記録）、制限時間（手数帯ごとに一律。例：短編60秒／中編120秒／長編300秒／超長編600秒。確定は実施フェーズで事前登録する）。
- 規則の統一：千日手は攻方負け、打ち歩詰め禁止、持駒優越の扱い等、rt の SEMANTICS.md の定義に合わせ、各エンジンの仕様差（例：shtsume の探索レベル、KHO の `go mate` 発見ベース判定）を記録した上で比較する。発見ベースの結果と完全証明ベースの結果は区別して集計する。
- 解題成功の判定は6段階（強制詰みの発見／完全な証明／独立検証／厳密最短／公称手数／作意一致）を分けて記録し、単なる Mate 返却を成功とみなさない。

### 4.2 保存原則（実験・ベンチマーク）
各実行について次を台帳／付随記録に残す：git SHA（エンジンごと）、ビルド条件、feature・環境変数、CPU・メモリ・スレッド数、探索予算・時間制限、生ログ・CSV、実行スクリプト、反例、独立検証結果。競合状況（並行ジョブの有無）も記録し、競合下の壁時計は参考値と明記する。

### 4.3 分類カテゴリ
比較結果は作品ごとに以下のいずれか（複数該当可）へ分類する。
- **A：KHO・shtsume は解けるが rt は解けない**（rt の弱点の主対象）
- **B：rt だけが解ける**（rt の強み）
- **C：rt が大幅に遅い**（目安：最速エンジンの10倍超。閾値は実施時に事前登録）
- **D：rt が大幅に速い**（同上）
- **E：全エンジン解けない**（将来の攻略対象プール）

既知分の先行情報：KHO fork が timeout した13件は、rt も未解なら E、rt が解けば B の候補。KHO fork が公称より大幅に短く解いた作品（例：No.136『木星の旅』公称411手→5手）は余詰・別図の可能性があるため、分類前に作意照合を必須とする。

### 4.4 採用基準
- 単一作品の高速化だけでは採用しない。コーパス全体で解題率・総時間・探索量・メモリ消費・Unknown・誤判定を評価する。
- 解題能力が低下した作品は原因を分析してから判断する。
- 難問の段階的攻略：現行 rt で解けない作品のうち、既存エンジンが比較的短時間で解ける作品を優先し、『驚愕の曠野』だけに計算資源を集中させない。

## 5. 残課題
1. 比較実行（Step 2 以降）：統一条件の事前登録、専有条件での実施、分類カテゴリへの全件振り分け。
2. 看寿賞作品の利用条件の確認（全詰連への確認、または利用条件を明示した代替ソースの採用）。確認できるまでは SFEN を配布物に含めない運用を継続する。
3. 古典作品集など利用条件の明示された追加ソースの調査。
4. 厳密手数の検証拡大（現状は大半が未検証）と、作意の完全照合（KHO が短く解いた11件の余詰判定を含む）。
5. z028・z130 の公称手数（元データ0手）の原典確認。

## 成果物
- 本書：`~/workspace/shogi/integration-research-20261202/BENCHMARK_CORPUS.md`
- 配布用台帳：`~/workspace/shogi/benchmark-corpus/corpus.csv` → GitHub ブランチ `research/muse/issue-18-benchmark-corpus` の `bench/corpus/corpus.csv`
- 完全版台帳（ローカルのみ）：`~/workspace/shogi/benchmark-corpus/corpus_full_local.csv`
- 台帳生成スクリプト：`~/workspace/shogi/benchmark-corpus/build_corpus.py`（再生成可能）
