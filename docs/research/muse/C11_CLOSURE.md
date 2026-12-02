# C11 系残課題クローズ報告（E18・P1〜P5・C11-5・C12）

- 実施日: 2026-12-02
- 作業ツリー: `~/workspace/shogi/rust-tsume-c11-closure`、ブランチ `research/c11-closure-e18-c115`、起点 `305bffe`（research/soundness-counterexamples）。正本ツリー `~/workspace/shogi/rust-tsume-soundness` は他チャット作業中のため読み取りのみ。
- main マージ: なし（承認制・現時点禁止のまま）。

## 冒頭サマリ

- **新しく解けた作品**: なし（本クローズは抽象 AND/OR グラフ上の健全性研究の残課題であり、実詰将棋の新規解題はない）。
- **確定できた手数**: なし（同上）。
- **削減できた探索量**: なし。C11-5 の ban 方式は成功条件未達のため棄却（下記）。
- **総実行時間の改善率**: 改善なし。C12 は支配的コストへの計測可能な対象特定まで（下記）。
- **誤判定・Unknown 件数**: C11-5 評価の全実行で FN=0・FM=0（詳細は §3 の表）。Unknown は incl_dec の既知の完全性損失が残存（開発用再現ケース 3 件中、ban 系で新たに決定できたのは V5 の 1 件のみ）。
- **ピーク RSS**: E18 seed17 で D（DAG・exact）が VmHWM 683,304 kB。B・E は上限時間内に完了せずタイムアウトとして記録（数値ではない）。
- **KHO・shtsume との比較**: 本クローズの対象外（抽象グラフ基盤の残課題）。
- **採用・棄却・保留の判断**: §5 に集約。
- **最新 HEAD・再現手順**: §6。

---

## §1 E18 の完了（seed17 方式別 RSS 等の TBD 補完）

出典 TBD: REVIEW_RESPONSE_C11.md の P5「seed17 per-scheme RSS (process-isolated VmHWM): TBD」。EXPERIMENTS.md に E18 の独立した節は存在せず、E18 の実体は `examples/antichain_eval.rs` の 5 方式比較（A=walk+exact、B=walk+incl_dec、C=walk+Req、D=DAG+exact、E=DAG+Req）であることを確認した。別系統で実行中だった測定は存在せず（プロセス・結果ファイルとも無し）、不足分のみを新規測定した。再測定は TBD 補完に限定し、E13〜E19 の記録は再検証していない。

測定条件: 305bffe 時点の pristine バイナリ、予算 50,000、seed17 = gen_graph(17, nodes=26, fwd=900, back=900, leaf=150)。方式ごとに独立プロセスで実行し VmHWM を読んだ。並行実行の競合があったため壁時計は参考値。VmHWM はプロセス分離で有効。

| 方式 | 結果 | VmHWM |
|---|---|---|
| A (walk+exact) | **未測定**（下記の資源指示により新規の重い測定を開始せず） | — |
| B (walk+incl_dec) | タイムアウト（23 分 04 秒で打ち切り、結果行なし） | 打ち切り時 12,864 kB |
| C (walk+Req) | **未測定**（A と同じ理由） | — |
| D (DAG+exact) | 完了: FN=0 FM=0 Unknown=1、visits=50,000（予算枯渇）、arena=1,012,355 | 683,304 kB |
| E (DAG+Req) | タイムアウト（約 17.5 分で打ち切り、結果行なし） | 打ち切り時 516,108 kB（増加中） |

A・C は B と同じ walk 認証系で、B が 23 分回っても結果行を出さなかった同一インスタンスである。2026-12-02 15:39 の本人の資源指示（メモリ逼迫のため新規の重い測定は開始しない）に従い、A・C の測定は開始しなかった。未測定は未測定として記録する（推測値で埋めない）。

- B のタイムアウトは E11/E19 で既知の walk 認証器の崖（cliff）と同型で、小メモリのまま CPU が回り続ける挙動だった。RSS が律速ではない。
- D は予算枯渇で Unknown。seed17 は DAG 認証でも予算 50,000 では決定できない。
- 生データ: `~/workspace/shogi/c11-closure-data/e18_seed17.txt`。

## §2 P1〜P5 独立レビュー（新規文脈のサブエージェント 1 回）

全文: `~/workspace/shogi/c11-closure-data/P1P5_REVIEW.md`。判定は HEAD（305bffe）版コードに基づく。

| 項目 | 判定 | 要点 |
|---|---|---|
| P1 | 適合 | 非収束時の全消去・カウンタゼロ化・記録、cap=0 の決定的経路、回帰テストの実効性を確認。文書の小誤記 2 件（テスト名、`Some(0)` 表記）のみ |
| P2 | 部分的 | snapshot ガードと trust 新規登録ガードは実装どおり。ただし失効条件の未捕捉経路 4 件を新規特定（下記）。stale ガードには回帰テストなし |
| P3 | 部分的 | 5 setter の feature 化は適合。ただし `examples/rev11_hunt.rs`（603 行）が未コミットで、クリーンな HEAD は manifest エラーでビルド不能（重大度 高） |
| P4 | 適合 | raw キーと norm_sig の分離は完全。ただし回帰テストは健全性のみで修正を固定できない（重大度 低〜中） |
| P5 | 部分的 | SUM 化・req_us・コーパス別報告は実装済み。seed17 RSS は TBD のまま未完了で、文書も IN PROGRESS と明示（この点は正直） |

テスト実測（レビュアー）: 既定 5/5 合格、feature 付き 6/6 合格（未追跡ファイルが存在する環境）。HEAD 単独ではビルド不能。

### P2 の未捕捉経路（新規発見、重大度 中）

refresh 後・次回 validate までの search フェーズ内で、どちらのカウンタ（struct_version / invalidations）も上げずに arena を書き換える経路:

- (a) expand の子リンク生成・terminal 化（SCC merge が伴わない場合）
- (b) aggregate の decidedness 反転
- (c) search の repetition 直接書き込み（未決定→dn 決定）
- (d) materialize の masked エントリ差し替え（search 経由は上げるのに非対称）

最終 certification が backstop になるため誤判定への直結は確認されず、実害の主域は完全性・性能と trust 合成。文書の「Both channels are now closed」はこの範囲で過大申告。

### クローズ側の対応

- P3（高）: `rev11_hunt.rs` を本ブランチにコミットし、HEAD 単独でビルド可能な状態にした（内容は正本ツリーの未追跡コピーと同一であることを照合済み）。
- P2: 文書側の過大表現を是正する addendum を本ブランチの REVIEW_RESPONSE_C11.md に追記した。ガード自体の拡張実装は本クローズの範囲外（新規機構の追加になる）として保留し、未捕捉経路を記録に残した。
- P4: 2 テストに incl_hits の合計 > 0 の assert を追加し、norm_sig 分離を固定した（テスト結果は §6）。
- P1: addendum で誤記 2 件を訂正した。

## §3 C11-5（認証失敗駆動の適応的共有）の評価

設計書: 正本ツリー `docs/research/muse/C11_5_DESIGN.md`（仮説・成功条件・打ち切り条件は事前固定済みのものをそのまま使用）。

比較方式: V0=walk+exact（基準 A）、V1=walk+incl_dec（ban なし）、V2=恒久 ban、V3=失効 ban（子リンク fingerprint）、V4=最小 ban、V5=完全一致フォールバック（初回の帰属失敗で包含再利用を以後無効化）。

### 因果トレース（実施済み）

開発用 3 反例すべてで blame トレースを取得した（`examples/c115_trace.rs`、生データは実行ログ）。確定した因果:

- ケース 1・2: 設計の想定連鎖（ステップ 1〜5）がそのまま確認できた。包含リンクされた子 E の部分木の葉が sig(E) には忠実だが、認証する祖先 X の sig(X) ∪ walk に無く、X が認証失敗する。同一の帰属が検証ラウンド 4〜7 で反復した。
- ケース 3: blame 帰属不能。失敗した葉は包含リンクされた子の部分木ではなく、エントリ自身の展開で作られた葉だった。失敗エントリの sig は SCC 合体前の凍結値（空）で、後から合体した祖先への葉をカバーしない。
- ケース 1 にも未帰属の失敗連鎖が併存する（gid 1 側）。つまり帰属可能な失敗だけを直してもケース 1 は決定しない構造だった。
- 実測で判明した設計との差異: ban だけでは循環が切れない。失敗した祖先は再実体化されず既存リンクが残り続けるため、検証時点でリンクを外す（unlink）処理を全方式に追加した。あわせて ban の文脈判定は、設計文の「新しいパスの gid 集合」では観測された失敗型に発火しない（対象 t は常にパス上に在る）ため、認証規則と一致する「親の sig ∪ {親 gid}」に変更した。いずれも逸脱としてここに記録する。

### 結果（開発用 3 反例、予算 50,000）

| ケース | V0 | V1 | V2 | V3 | V4 | V5 |
|---|---|---|---|---|---|---|
| 1（13 ノード） | NoMate (33) | Unknown (29) | Unknown (29) | Unknown (29) | Unknown (29) | **NoMate (42)** |
| 2（10 ノード） | NoMate (19) | Unknown (20) | Unknown (20) | Unknown (20) | Unknown (20) | Unknown (21) |
| 3（8 ノード） | NoMate (18) | Unknown (12) | Unknown (12) | Unknown (12) | Unknown (12) | Unknown (12) |

括弧内は visits。V2〜V4 は ban 記録 1 件・unlink 1 件が発生したが ban の再相談（rejects）は 0 件で、未帰属の失敗連鎖が残り決定に至らなかった。V5 はケース 1 のみ決定（フォールバック発動＋unlink で再導出が進んだ）。ケース 3 は blame 自体が発生せず全方式が V1 と同一挙動。

生データ: `~/workspace/shogi/c11-closure-data/c115_repro.txt`。

### DAG 認証での再現ケースと seed17（設計前提の切り分けを含む）

設計書の seed17 条項「incl_dec が 6,758 visits で決定」は、walk 認証では再現しなかった（V0 自体が 900 秒上限に到達。E18 の B も同型）。切り分けの結果、これは **DAG 認証の数値**だった:

- dag+exact: Unknown（visits=50,000 枯渇、60 秒）
- dag+incl_dec: **NoMate、visits=6,758**（1.2 秒、incl_hits=109,964）— 設計書の数値と完全一致

再現ケースを DAG 認証で再評価しても結果は walk と同型だった（DV1〜DV4 は Unknown、DV5 はケース 1 のみ NoMate）。完全性損失は認証器の強さに依存しない。

seed17（DAG、予算 50,000）での ban 方式:

| 方式 | 判定 | visits | ban | unlink | rejects |
|---|---|---|---|---|---|
| DV1（ban なし） | NoMate | 6,758 | 0 | 0 | 0 |
| DV2（恒久） | NoMate | 6,758 | 8 | 8 | 0 |
| DV3（失効） | NoMate | 6,758 | 8 | 8 | 0 |
| DV4（最小） | NoMate | 6,758 | 8 | 8 | 0 |
| DV5（フォールバック） | **Unknown** | 50,000（枯渇） | 0 | 8 | 0 |

- DV2〜DV4: blame と unlink は発火したが、決定経路には影響せず visits は不変。ban の再相談（rejects）は全方式を通じて **0 件** — 記録された ban が後の再利用を実際に遮断した場面は、今回の全評価を通じて一度も無かった。
- DV5: 初回の帰属失敗で包含再利用を切った結果、seed17 の決定可能性そのものが失われた。単純フォールバックは「安全な対照」ではなく、incl_dec が最も効く局面で有害であることが実測された。

生データ: `~/workspace/shogi/c11-closure-data/c115_reprodag.txt`、`c115_seed17dag.txt`。walk 版 seed17 は全方式とも上限時間内に結果が出ず（V0 で 900 秒到達）、数値としては記録しない。

### コーパス（E18 と同一条件: 予算 50,000、dense のみ 20,000）

全方式・全コーパスで **FN=0、FM=0**（誤判定なし。認証が全判定をゲートするため、ban/unlink は健全性を損なわなかった）。

| コーパス | V0 Unknown | V1 Unknown | V2 | V3 | V4 | V5 | 備考 |
|---|---|---|---|---|---|---|---|
| GHI 800 | 0 | 0 | 0 | 0 | 0 | 0 | visits: V0 9,600 → V1 9,200。ban 記録なし |
| mutations 196 | 1 | 1 | 1 | 1 | 1 | 1 | V2〜V4: ban 1 件・unlink 1 件・rejects 0 |
| random n=14 500 | 9 | 9 | 9 | 9 | 9 | 8 | visits: V0 5,843 → V1 4,732。V2/V4: ban 30 件・rejects 4・unlink 37。V3: ban 28 件・expired 2。V5 は 1 件多く決定 |
| dense n=30 30 | 1 | 未完 | 未完 | 未完 | 未完 | 未完 | V0 のみ完了（wall 5.7 秒）。V1 が残り約 54 分を消費し、全体上限 3,600 秒で打ち切り。以後の方式は未完 |

- rejects は random コーパスでのみ発生した（V2/V4 で 4 件）。再現ケースと seed17 では 0 件だった。
- dense の V1 が極端に遅いのは、密グラフでの incl_lookup の包含スキャン爆発（E16 の支配項）による。walk+incl_dec は dense では実用にならないことが再確認された。
- 生データ: `~/workspace/shogi/c11-closure-data/c115_corpora.txt`。

### holdout

holdout 評価は**未実施**。理由は 2 つ:(1) H1 が開発用再現ケースで既に失敗し、方式の棄却が確定したため、棄却済み方式の holdout 比較は判定を変えない。(2) 2026-12-02 15:39 の資源指示により新規の重い測定を開始しない。holdout の採掘手順（未使用シード帯 GHI 800〜1200 で V0 が決定し V1 が Unknown なグラフを凍結してから比較）は `examples/c115_eval.rs` の `holdout` モードとして実装済みだが、実行はしていない。

### 成功条件の判定

- H1（3 反例が予算内で決定、seed17 が incl_dec の約 2 倍以内）: **未達**。再現ケース条項は V2〜V4 が 0/3、V5 が 1/3。seed17 条項は DAG では V2〜V4 が満たしたが（6,758 visits で決定）、V5 は seed17 を Unknown 化して大きく失敗。両条項を同時に満たす方式は無い。
- H2（全コーパスで FN=FM=0、Unknown が基準 A 以下）: 完了したコーパス範囲では**充足**（FN=FM=0、Unknown は V2〜V4 が基準 A と同数、V5 は random で 1 件少ない）。ただし dense は V0 のみ完了で方式間比較は未完。H2 を満たしても H1 未達のため方式は棄却（成功条件は連言）。
- H3（ban 記録が 1 グラフあたり数十件規模）: 記録件数は小さい（再現ケース 1 件、seed17 で 8 件）が、H1 未達のため意味を持たない。

設計書の打ち切り条件（H1 が 1 件でも失敗したら機構を積まず trace からやり直す）に従い、追加のヒューリスティクスは積んでいない。

## §4 C12（メモリ改善）

実測で支配的なコストに限定した。新規の最適化実装は行っていない（対象となる包含再利用の活用経路自体が C11-5 棄却と資源指示の下にあり、効果測定ができないため、提案に留める）。

- 包含スキャン: E16 の既存記録（seed17 で subset チェック 5,804,115 回、725ms 中 483ms）が支配項。seed17 の walk 系は認証器の崖で完走しないため、この数値は DAG 系の実行に対する記録として扱う。
- clone 負荷: `incl_lookup` が呼び出しごとに keyed リストを clone し、Req arm が候補ごとに抗鎖を clone する（P5 で C12 target として特定済み、コード上の 2 箇所）。削減案は「keyed リストの clone を借用＋候補の事前フィルタに置換」「抗鎖 clone を参照渡しに変更」の 2 点で、いずれも未実装・未測定の提案である。
- seed17 のメモリ実態（E18）: DAG+exact で arena 1,012,355 ノード・VmHWM 683,304 kB に達し予算枯渇した。支配的なメモリ消費は認証方式ではなく arena の増殖そのもので、これは C12 の対象（Memory-Efficient Long-Mate Search 側の課題）である。

## §4.5 実行時のリソース状況（2026-12-02 15:17〜15:39 時点の記録）

- セル制限: 共有 CPU 1.5、共有メモリ 6,144 MiB（ランタイム提示値）。
- VM 実測: MemTotal 7,934 MB、used 7,035〜7,451 MB、MemAvailable 482〜898 MB、Swap 1,023 MB 中 446〜454 MB 使用中。メモリ逼迫とスワップ使用が発生していた。
- 競合: 他系統の `int2_z206`（RSS 約 385 MB、CPU 約 66%）と本系統のコーパス評価が並行実行されていた時期がある。本報告の壁時計はすべて競合下の参考値であり、方式判定は visits と判定結果（競合の影響を受けない量）に基づく。
- 本人の指示（15:16 棄却確定、15:39 資源指示）以降、新規の重い測定は開始していない。実行中だったコーパス評価のみ完了させた。

## §5 採否判断

| 対象 | 判断 | 理由 |
|---|---|---|
| C11-5 ban 方式 V2（恒久）・V3（失効）・V4（最小） | **棄却** | H1 未達（0/3）。ban が再相談される場面自体が無く、未帰属の失敗連鎖が支配的 |
| C11-5 V5（完全一致フォールバック） | **棄却** | 再現ケース 1/3 のみ決定に加え、seed17（DAG）では incl_dec が決定できる問題を Unknown 化した（6,758 → 50,000 枯渇）。対照としてすら有害 |
| 因果トレース（blame_rec・トレース基盤） | **保留（記録として保存）** | 失敗の因果特定には有効だった。残る支配因は「SCC 合体前に凍結された sig を持つエントリが他文脈で展開される」ことで、対処は ban ではなく sig の鮮度管理側の問題として切り分けられた |
| P1〜P5 対応 | P1・P4 は適合で確定。P2 は文書是正のうえ部分的に確定（未捕捉経路は記録）。P3 は rev11_hunt.rs コミットで完了。P5 は E18 完了をもって確定（B・E はタイムアウトとして記録） | §1・§2 |
| C12 | **保留（提案のみ）** | §4 |

誤判定ゼロは実験的裏付けであり、数学的証明ではない（設計書の立場を維持する）。

## §6 最新 HEAD・再現手順・保存状態

### コミット（ローカルブランチ research/c11-closure-e18-c115、起点 305bffe）

- `344c963` — P3 closure: rev11_hunt.rs をコミット（P3 の高重大度欠落の解消）
- `7152d1d` — C11-5: ban 方式の実装・因果トレース・評価ハーネス（棄却済み機構の保存）
- 本報告書・P4 テスト強化・REVIEW_RESPONSE addendum・生データを含む docs コミットがこの上に積まれる（正確なハッシュは Issue #20 の終了コメントに記録）。

### GitHub 保存

- Issue: [#20](https://github.com/attaka/rust-tsume/issues/20)（C11 終了記録、関連 #7）
- リモートブランチ: `research/muse/issue-20-c11-closure`（命名規則 2026-12-02 に従う。新規作成で、既存ブランチの削除・上書き・force push はしていない）
- 方式: コネクターのスナップショット push（履歴はローカルコミットと Bundle が正本、リモートは内容共有用）。スナップショットのコミット SHA と blob 照合結果は Issue #20 の終了コメントに記録する。
- main（2db02d7）へはマージしていない。main への直接 push もしていない。

### 再現手順

```bash
cd ~/workspace/shogi/rust-tsume-c11-closure   # 起点 305bffe + 上記コミット
cargo build --release --example c115_trace --example c115_eval
./target/release/examples/c115_trace            # 3 反例の因果トレース
./target/release/examples/c115_eval repro       # walk 認証の V0〜V5
./target/release/examples/c115_eval reprodag    # DAG 認証の再現ケース + seed17
./target/release/examples/c115_eval seed17dag   # 6,758 visits の切り分け
cargo test --release --test cycle11_review_regression            # 既定 5/5
cargo test --release --features research-unsound \
    --test cycle11_review_regression                             # feature 6/6
# E18: antichain_eval seed17 <A|B|C|D|E>（方式別プロセス、VmHWM を出力）
```

### 未コミット／push 済みの区別

- 本報告書の正本は `~/workspace/shogi/integration-research-20261202/C11_CLOSURE.md`（リポジトリ外）で、同内容をツリー内 `docs/research/muse/C11_CLOSURE.md` に置いてブランチへ保存する。
- 生データの原置き場は `~/workspace/shogi/c11-closure-data/` で、同内容をツリー内 `docs/research/muse/c11-closure-data/` にコピーして保存する。
- 正本ツリー `~/workspace/shogi/rust-tsume-soundness` は一切変更していない（読み取りのみ）。
