# 回帰コーパス4作品 攻略ログ（2026-12-03〜、AI担当）

対象：z038（proven_bound 23＝公称23、中編120秒）、z053（19 vs 公称15、短編60秒）、z144（29 vs 公称21、中編120秒）、z152（17 vs 公称15、短編60秒）。いずれも BoundedTtDfpn（PR #50、head `b9acb10`）でも証明取得済み・最短化未完（Unknown）。

## 実験計画（着手前宣言）

### 段階1：未完原因の特定
- 仮説：post（最短化）フェーズの律速は作品ごとに異なる。(a) z038 は proven_bound＝公称で「より短い詰みの不存在証明」が律速、(b) z144 は proof 自体が重く（proof_ms 41秒）post の残り予算不足、(c) z053/z152 は bound と公称の差（4手／2手）を埋める反証探索が律速、のいずれか、または TT 追い出し・イテレーション戦略の問題。
- 計測：既存バイナリ（rt-pr44-review の bench_one、PR #50 ビルド）で各作品を帯別制限どおり再実行し、BENCH1 の min_iters／min_visits／min_proof_hits／min_disproof_hits／refine_andor_ms／pv_extract_ms／est_nodes／max_depth を取得。guided（既定）と kh ポリシーを比較する。
- 成功基準：4作品それぞれについて、律速箇所を数値で特定できること。
- 早期停止：同一計測の再実行で新しい情報が得られなければ打ち切る。

### 段階2：健全性を維持した改善
- 候補：TT 容量（L3 指針＝公称256MiB。bench_one の RT_TT_MB 既定は256）、min ポリシー切替、反証シード（certified）、推定モード等の既存ノブの範囲での構成変更を優先し、コード変更は最小限・新規ブランチ＋PR とする。
- 不変条件：有界反証を無界 NoMate へ昇格させない、三値健全性（Unknown を NoMate と返さない）、誤判定ゼロ。
- 成功基準：4作品のうち1作品以上が pv_minimal=1 で完走、または全作品について律速と必要条件（時間・メモリ・アルゴリズム）を確定できること。
- 早期停止：同一アプローチで3回失敗したら再評価する。

## 記録

### 2026-12-03 段階1：再現計測（guided、帯別制限、既存バイナリ）

bounded_eval と visits が完全一致し再現性を確認（z152 visits=555,317、z053=1,065,025、z038=310,356、z144=6,848,500。いずれも決定論的）。

| id | proof_ms | post_ms | min_iters | min_visits | min_proof_hits | min_disproof_hits | refine_andor_ms | peak_rss |
|---|---|---|---|---|---|---|---|---|
| z152 | 4,537 | 55,539 | 2 | 6,418,318 | 979,712 | 1,842,734 | 55,030 | 195MB |
| z053 | 10,650 | 49,381 | 3 | 6,005,332 | 893,898 | 2,855,692 | 48,904 | 188MB |
| z038 | 2,263 | 118,075 | 1 | 12,726,176 | 693,201 | 1,575,299 | 117,339 | 257MB |
| z144 | 100,669※ | 19,422 | 4 | 1,169,577 | 174,295 | 89,547 | 19,010 | 177MB |

※z144 の proof_ms は bounded_eval 時 41,161ms。visits は同一（6,848,500）で時間差は VM 負荷変動（計測時 load 5〜7、他担当のテスト実行と競合）。**時間は負荷依存、visits は決定論的**。以後は visits を主指標とする。

### 段階1 所見（原因の特定）

1. **律速は post（最短化）の有界探索そのもの**。4作品とも refine_andor_ms が post の 98〜99% を占める。抽出・検証・再構築は無視できる水準。
2. **z038 は最悪ケース**：min_iters=1、つまり `best_plies−2＝21` の最初の反証プローブ1回で post 予算117秒・12.7M visits を使い切り未決定。証明は2.3秒で終わっており、純粋に「23手より短い詰みの不存在証明」が巨大。
3. **z053/z152 も同型**：2〜3イテレーションで 6.0〜6.4M visits を消費し未決定。最小化速度は約110〜125K visits/s（負荷時変動あり）。
4. **z144 は別型**：proof 自体が重い（6.85M visits）。bounded_eval では proof 41秒＋post 79秒でも未完、今回再実行では proof が残り時間を圧迫し post は19秒しか得られなかった。proven_bound=29 と公称21の差8手も最大で、複数回の bound 引下げが必要。
5. **メモリは律速ではない**：peak_rss は 177〜257MB。最小化TT は `BoundedTt::with_clusters(1 << 15)` ＝ 32,768クラスタ×8ウェイ×40B ≒ **10MiB 固定**（shortest.rs のハードコード。bench_one の RT_TT_MB=256 は証明側TT専用で最小化には無関係）。イテレーションごとに TT を新規作成し SharedBounds からシードする設計のため、イテレーション内の再展開コストが疑わしい。
6. Stage 2 の他構成でも全滅（z152 static_delayed は bound=15＝公称を 0.7秒で取得しても post 59秒未完）。推定モードの差ではなく有界反証探索の規模の問題。

### 段階2 の実験順序
- E-A：z152 を制限600秒で実行し「完走に必要な総 min_visits」を実測する（負荷非依存の必要条件）。
- E-B：反証シード certified（RT_BENCH_DISPROOF_SEED=certified、コード変更なし）の効果を z152/z053 で測る。
- E-C：最小化TTクラスタ数を環境変数化する最小パッチ（既定は現行どおり 1<<15）をローカル実験用に作り、1<<18／1<<20 で min_visits の変化を測る。効果があれば新規ブランチ＋PR で提案する。

### 2026-12-03 E-A 結果（z152、制限600秒、guided、既定TT）

- 結果：**未完（unknown）**。min_iters=2、min_visits=**21,411,470**、min_proof_hits=4,288,547、min_disproof_hits=8,333,551、proven_bound=17 のまま。proof visits は 555,317 で不変。
- 計測時の VM 負荷が高く（load 5〜7、他担当のテストと競合）、実効CPUは壁時計の約1/3（proof_ms が 4,537→23,881 に悪化）。ただし visits は決定論的であり、「21.4M visits でも第2イテレーションが終わらない」という結論は負荷に依存しない。
- 含意：z152 の有界反証（15手以下詰みの不存在、またはその前提の検証）は 21M visits 級を超える規模。単なる時間延長（帯別制限の10倍＝600秒）でも届かない。

### 2026-12-03 E-C 準備

- `shortest.rs` に `min_tt_clusters()` を追加し、`RT_MIN_TT_CLUSTERS`（2の冪、既定 1<<15）で最小化TTクラスタ数を変更可能にした。TT容量は効率のみに影響し、判定には影響しない（抽出証明は独立検証、有界反証は拡大されない）ことをコメントに明記。
- パッチ版バイナリをビルドし、z076 で PR #50 純正バイナリ（eval-step2/diag/bench_one.pr50 に保全）と全カウンタ一致を確認（visits=2,688、min_visits=1,163、mate 3手・bound 9・pv_minimal=1）。
- 実験中：z152、RT_MIN_TT_CLUSTERS=1048576（1<<20、約384MiB）、制限300秒。

### 2026-12-03 E-C 結果（最小化TT 1<<20 ≒ 384MiB、guided）

**z152：解題（新規）**。mate、pvlen=15、proven_bound=15、pv_minimal=1（ExactMinimal 認証）。総57.8秒（帯別制限60秒以内）、post 50.3秒、min_iters=2、min_visits=3,191,650（既定TTでは 21.4M でも未完 → **必要visitsが少なくとも6.7分の1以下**）、peak_rss 573MB。厳密最短15手＝公称15手と一致。

**z053：解題（新規）**。mate、pv_minimal=1、総42.6秒（制限60秒以内）、post 27.8秒、min_iters=3、min_visits=2,797,198（既定TTでは 6.0M でも未完）。proven_bound は 19→15 に更新され**公称15手と一致**（厳密最短15手の認証）。返却PVは無駄合フィルタ後の証人手順で pvlen=13。これは単一証人手順の長さであり公称手数ではない（AGENTS.md の PV 概念分離どおり）。

**z038：未完**。制限120秒、min_iters=1、min_visits=17,035,168（既定TTの 12.7M を上回る visits を消化しても rem=21 プローブ未決定）。peak_rss 755MB。TT拡大だけでは届かず、反証空間そのものが大きい。追加の打ち手（TT 1<<21、時間延長、Kaggle分散）を検討。

**z144：未完（120秒）**。proof 44.3秒（6.85M visits、全体の37%）＋post 75.7秒、min_iters=5、min_visits=12,578,514、proven_bound=29 のまま。proof の重さと bound 差8手（29 vs 公称21）の複合。制限300秒で必要条件を計測中。

**結論（現時点）**：律速の主因は最小化TT 10MiB のスラッシングで確定。z152・z053 は TT 拡大のみで帯別制限内に解題できた。残る z038・z144 は反証／証明空間自体の規模が次の壁。

### 2026-12-03 z144 の律速特定（イテレーショントレース、RT_MIN_TRACE による計測）

制限120秒・TT 1<<20 でのイテレーション内訳：

| iter | target | 結果 | visits | best_plies |
|---|---|---|---|---|
| 1 | 27 | 証明（pn=0） | 2,549 | 29→27 |
| 2 | 25 | 証明 | 3,168 | 27→25 |
| 3 | 23 | 証明 | 21,519 | 25→23 |
| 4 | 21 | 証明 | 3,502,178 | 23→**21（公称到達）** |
| 5 | 19 | 締切で未決定 | 13,271,052（120秒時）／300秒時は累計約46M | — |

つまり z144 は **iter4 で公称21手の検証済み被覆証明に到達していた**。しかし iter5（19手への反証プローブ）が締切で切れると、`refine_mate` の Incomplete 処理が締切停止の場合に限り検証済みの改善（best_proof／best_pv／best_plies）を全て破棄して Unknown を返していた（ノード予算停止の場合は Mate（非最短）で返す非対称があった）。

### 2026-12-03 改善2：締切停止時の検証済み改善のサルベージ（dfpn.rs、refine_mate）

- 変更：締切／キャンセル停止でも、`best_plies < ub` の検証済み改善がある場合は破棄せず、last_proven_bound を更新し、無駄合仕上げを新しいノード予算付き Control（200,000ノード、締切なし、外部キャンセルは stop フラグで引き続き有効）で実行して Mate（pv_minimal=false）として返す。改善がない場合は従来どおり Unknown。
- 健全性の根拠：best_proof は最小化ループ内で check_proof_dag_for ＋ verify_proof_dag_covering を通過した被覆証明であり、最短性は主張しない（pv_minimal=false を維持）。仕上げが制御エラーになれば従来どおり Unknown に劣化する。
- **結果（z144、制限120秒・TT 1<<20）：mate、pvlen=21、proven_bound=21（公称21と一致）、pv_minimal=0、総120.0秒**。トレースの visits は修正前と完全一致（探索は決定論的に不変、変わったのは結果の扱いのみ）。
- z144 の残件：厳密最短の認証（ExactMinimal）には 19手プローブの完走が必要。300秒・TT 1<<20 でも iter5 は未完（累計 min_visits 49.9M）。

### 2026-12-03 品質ゲート（TTノブ＋サルベージ＋トレース計装入りビルド）

- 全テスト：**199 passed / 0 failed / 1 ignored**（PR #50 のゲートと同一水準を維持）。
- clippy：編集ファイル（shortest.rs／dfpn.rs）に新規警告なし。fmt：編集ファイルは整形済み（差分は自ブロックのみ）。

### 2026-12-03 TTサイズの膝（z152、制限60秒、guided）

| クラスタ | TT容量 | verdict | min_visits | total_ms | peak_rss |
|---|---|---|---|---|---|
| 1<<15（既定） | 12MiB | unknown（未完） | 21.4Mでも未完（600秒時） | — | 196MB |
| 1<<16 | 24MiB | mate 15/15・最小認証 | 4,371,651 | 39.2s | 212MB |
| 1<<17 | 48MiB | mate 15/15・最小認証 | 3,279,188 | 29.5s | 236MB |
| 1<<18 | 96MiB | mate 15/15・最小認証 | 3,159,317 | 29.0s | 285MB |
| 1<<20 | 384MiB | mate 15/15・最小認証 | 3,191,650 | 57.8s※ | 573MB |

※1<<20 の時間は高負荷時の計測。visits は 1<<17 以上で頭打ち（約3.16〜3.28M）。**推奨既定は 1<<18（96MiB）**：visits は最小水準、RSS は 285MB に収まる。1<<15→1<<16 の間に崖がある。

### 2026-12-03 回帰再実行（新構成：TT 1<<20＋サルベージ、帯別制限、22作品）

bounded_eval（PR #50 純正）との照合（verdict／pvlen／proven_bound／pv_minimal）：

- **18作品が完全一致**（z147・z010・z076・z027・z067・z003・z063・z206・z041・z045・z068・z086・z087・z096・z140・z199・z211 は mate のまま、z038 は unknown のまま）。時間は軒並み改善（z096 38.6→18.9秒、z211 117.7→72.4秒、z041 98.6→85.1秒ほか）。
- **改善方向の差分3作品**：z053（unknown→mate、厳密bound 15・最小認証）、z152（unknown→mate 15/15・最小認証）、z144（unknown→mate、bound 21・非最短）。
- **z221 のみ証人手順長が差分**（pvlen 17→19）。認証値（bound 19・pv_minimal=1）は一致しており、pvlen は無駄合フィルタ後の単一証人手順長で認証量ではないため後退ではない。
- 誤判定ゼロ。生データ：`diag/regression_bigtt.csv`。

### 2026-12-03 z038／z144 の長時間試行（Kaggle へ分散）

- Kaggle（kotaroa、CPU：Xeon 2.20GHz・4コア・RAM 32GB、カーネル `rt-mincap-z038-z144` v1）に、PR #50＋TTノブ＋サルベージのソースを送り、release ビルド後に z038 と z144 を TT 1<<21（約768MiB）・制限1800秒・guided で直列実行中。環境が異なるため時間はローカルと直接比較しない（visits で比較する）。
- ローカル残量メモリ（約0.8GB）では TT 1<<21（約805MB）＋証明TT 256MB が OOM 圏内だったため Kaggle を選択した。

### 2026-12-03 Kaggle 第1弾 結果（カーネル rt-mincap-z038-z144 v1、TT 1<<21・制限1800秒）

- **z038：解題・ExactMinimal**。iter1（target 21）が **38,249,192 visits で反証完了（dn=0、stop=None）**。mate、proven_bound=23、pv_minimal=1、総211.4秒（post 209.1秒）、proof visits 310,356（ローカルと一致）、peak_rss 1.24GB。厳密最短23手＝公称23手。反証の必要量は約38M visits と確定（帯別制限120秒では約17M が上限のため制限内では届かない）。
- **z144：mate（サルベージ相当）**。pvlen=21、proven_bound=21、pv_minimal=0、総680.8秒。iter5（target 19）は締切ではなく **訪問予算100M（min_ctl 上限）** で停止し 95,944,801 visits を消費（累計 min_visits 99,989,971）。ExactMinimal への次の律速は訪問予算と判明。
- 生ログ：`kaggle/z038_z144_result.txt`（GitHub 研究ブランチにも保存）。

### 2026-12-03 提出物

- **Draft PR #53**：https://github.com/attaka/rust-tsume/pull/53 （ブランチ `feat/min-tt-capacity-salvage` @ df86e32、ベースは PR #50 の `feat/bounded-tt-dfpn`）。内容は TT 容量ノブ（shortest.rs）と締切サルベージ（dfpn.rs）。push 後に読み戻してローカルと一致を確認。PR 本文は10項目レポート形式。
- 研究ブランチ `research/muse/issue-25-corpus-evaluation`（commit 1950560）へ報告書・ログ・回帰CSV・Kaggleログ・コーパスv3を保存し、読み戻し照合済み。
- Issue #25（コメント 7351944781）と #48（7351945420）に結果を記録。

### 2026-12-03 Kaggle 第2弾 結果（z144 ExactMinimal 追試、カーネル rt-mincap-z144-vb v2）

- v1 はソースzip取得時の一時的 HTTP 503 で即死したため、ダウンロードリトライ付きで v2 を再投入し完走。
- 結果：iter1〜4 は第1弾と同一（target 21 の証明 4,017,934 visits）。iter5（target 19）は **268,585,568 visits** で締切停止（stop=Deadline、pn=1 dn=1 のまま未決定）。累計 min_visits 272,630,738、総1800.2秒、peak_rss 1.10GB。verdict はサルベージで mate・bound 21・pv_minimal=0 を維持。
- **確定事項**：z144 の ExactMinimal には 2.7億 visits 超の最終反証が必要（z038 の反証全体 38M の7倍超）。現行の有界探索の誘導では桁が足りない。残件として記録し、本課題ではここまでとする。
- 生ログ：`kaggle/z144_vb_result.txt`。

### 2026-12-03 最終記録

- 報告書 `REGRESSION_ATTACK_REPORT.md` を最終版に更新し、研究ブランチへ再保存する（Kaggle 第2弾ログ `kaggle_z144_vb_result.txt` を追加）。
- Issue #25・#48 へ追記コメントを投稿する。

