# REQ-008 構造化解析データ スキーマ v1（段階0-3）

- 位置づけ： REQ-008（作品構造の数学的解析・解説機能）の段階0-3 で定義する、rt が生成する構造化解析データの形式。計画は `req008_plan/PLAN.md`（ローカル計画資料）段階0、方法の土台はパイロットの方法仕様 v0.1（EXPLANATION_SPEC §5 の事実層分類）。
- 機械可読スキーマ： 同フォルダの `req008_analysis_schema.json`（JSON Schema）。
- Rust 側の実装： `src/analysis.rs`（レコード型・構造検証 `validate()`・JSON 出力 `to_json()`）。生成側の入口は `AnalysisRecord::from_budgeted`（予算つき代替手判定の実行記録から事実層の骨格を作る）。
- バリデータ： `tools/validate_req008_analysis.py`（Python 標準ライブラリのみ）。JSON ファイルが本スキーマの必須項目・列挙値・不変条件を満たすかを検査する。

## 1. 設計原則

1. **事実層と解釈層の分離**： 手番ごとのレコードは、エンジン判定と局面の決定的事実だけからなる「事実層」と、手筋名による「解釈層」を分けて持つ。解釈層の各項目は、根拠となる事実層の観測（observation）を必須で併記する。観測に分解できない意図の言明は入れない。
2. **未確定箇所の明示は必須**： トップレベルの `undecided` は必須項目（空配列でも省略不可）。予算内に決まらなかった手番は未確定としてここに残り、必然性を主張する根拠にはならない。
3. **因果主張には裏付け種別の併記が必須**： `causal_claims` の各項目は `backing`（裏付け種別）を必ず持つ。裏付けのない因果は書けない。
4. **ツール版の刻印は必須**： `tool_commit` は必須項目。解析に使ったツールのコミットを刻む（段階0-2。旧版バイナリが異なる受け判定を返した実績への対応）。
5. **三値の維持**： 全体の判定 `outcome` は complete／incomplete／unknown の三値。予算切れは unknown であり、反例（incomplete）とは混同しない。

## 2. トップレベル項目

| 項目 | 型 | 必須 | 内容 |
| --- | --- | --- | --- |
| `schema_version` | integer | ○ | 本スキーマの版。現在は 1 |
| `work_id` | string | ○ | 作品の識別子（コーパスの作品ID等） |
| `tool_commit` | string | ○ | 解析ツールのコミット（段階0-2 の版固定）。不明な場合は `unknown` と明記し、推測で埋めない |
| `line` | string[] | ○ | 解析対象の手順（USI 列、手番順） |
| `outcome` | enum | ○ | 代替手検証の三値要約： `complete`／`incomplete`／`unknown` |
| `plies` | object[] | ○ | 手番ごとの解析。`line` と同じ長さで、手番順 |
| `causal_claims` | object[] | ○ | 因果の主張（空配列可） |
| `undecided` | object[] | ○ | 未確定箇所の明示（空配列可。ただし §4 の整合規則に従う） |

## 3. 手番ごとの項目（`plies[]`）

| 項目 | 型 | 必須 | 内容 |
| --- | --- | --- | --- |
| `ply` | integer | ○ | 1始まりの手番 |
| `move` | string | ○ | その手番の手（USI）。`line[ply-1]` と一致すること |
| `defender` | boolean | ○ | 玉方手番なら true、攻方手番なら false |
| `codes` | string[] | ○ | 事実層の分類コード（§5 の語彙。未付与なら空配列） |
| `equal_length_variations` | integer／null | ○ | 作意の受けと同手数で詰む変化受けの件数。`R-D1` を付ける場合は必須（null 不可） |
| `alt` | object／null | ○ | 代替手判定の要約（未実施なら null） |
| `interpretation` | object[] | ○ | 解釈層。各項目は `name`（手筋名）と `observation`（観測）の組で、両方必須 |

`alt` の内訳： `alternatives`（代替手の総数）、`mating_alternatives`（玉方手番では「それでも詰む代替」の数、攻方手番では「同様に詰む代替＝余詰候補」の数）、`unknown_alternatives`（未確定の数）、`decided`（全代替手が決定済みか）、`fast_budget`／`decider_pool`（適用した予算。未計測の変換データでは null）、`fast_nodes_used`／`decider_nodes_used`（使用量。同上）。

## 4. 整合規則（バリデータが検査する不変条件）

1. `plies` の長さは `line` の長さと一致し、`ply` は 1 から連番、`move` は対応する `line` の手と一致する。
2. `codes` に `R-D1` がある手番では `equal_length_variations` が必須（作意の受けが唯一の最長手とは限らないため、同長変化の件数なしに最長応手と主張しない）。
3. 解釈層の項目は `name` と `observation` の両方が空でないこと。
4. 因果の主張は、対象手番（`plies`、1つ以上）と裏付け種別 `backing` を必ず持つ。
5. いずれかの手番で `alt.unknown_alternatives > 0` のとき、`outcome` は `complete` でなく、`undecided` は空でないこと。
6. `outcome` が `complete` のとき、`undecided` は空であること。

## 5. 事実層の分類コード（EXPLANATION_SPEC §5 の語彙）

- 攻方： `R-A1` 唯一手／`R-A2` 最短手／`R-A3` 限定手（成・不成）／`R-A4` 非唯一手
- 玉方： `R-D1` 最長応手／`R-D2` 実応手／`R-D3` 合駒（無駄合）／`R-D4` 合駒（有効合）／`R-D5` 逃れ
- 手順全体： `R-S1` 手数の内訳／`R-S2` 作意との一致／`R-S3` 持駒の使用

なお `R-D3`／`R-D4` の分類の正本は REQ-002（無駄合の意味論）であり、判定点の充足までは現行の操作的判定に基づく旨を、分類を生成した側が別途記録する（計画 §3 の接続上の注意）。

## 6. 裏付け種別（`backing`）

| 値 | 意味 |
| --- | --- |
| `decider_complete` | 決定器つき検証（verify_sakui 系）で全代替手が決定済み（Complete） |
| `full_enumeration` | 合法手の全数列挙による事実（例：受けが1通りしかない） |
| `shortest_certified` | 最短認証（pv_minimal と認証上限）による裏付け |
| `scan_fact` | 局面走査の事実のみ（捕獲・持駒増減・王手駒）。因果の示唆に留まり、「検証済みの因果関係」には数えない |
| `certification_info` | 手順自体の認証情報（認証上限、作意一致分類など） |

## 7. 未確定箇所（`undecided[]`）

各項目は `ply`（手番。手順全体に関するものは null）、`scope`（範囲のラベル。例： `alternative_checks`、`move_necessity`）、`detail`（何が・なぜ未確定か）を必須とする。予算つき代替手判定（段階0-1）から生成するレコードでは、未確定の手番ごとに `alternative_checks` の項目が自動で入る。

## 8. 予算について

代替手判定の予算はノード数で指定する（決定的で再現可能なため）。時間予算は将来の拡張とし、本スキーマでは予算・使用量はいずれもノード数で記録する。
