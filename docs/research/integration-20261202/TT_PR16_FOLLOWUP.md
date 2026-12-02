# PR #16 追加対応 最終記録（統合研究フォルダ版・正本）

担当：PR #16 追加対応（2026-12-02）＋完了確認・残件仕上げ（2026-12-02）。ブランチ側コピーは `docs/tt_pr16_followup.md`（コミット `ffeafe0` に含まれる）。本書は GitHub 保存の最終状態（最新リモートSHA・照合結果・独立レビュー結果）を含む正本であり、ブランチ側コピーとの差分は §10〜§12（完了確認と独立レビューの記録）のみ。

## 冒頭サマリ

- **PR本文訂正の要点**：PR #16 の差分は「Phase T 本体」「健全性修正＋敵対的レビュー＋本追加対応」の2層であることを実測値つきで明示し、タイトルと本文を訂正した。従来の本文は健全性層のみを説明しており、main との差分全体（Phase T を含む）の説明として不正確だった。
- **マージ戦略の結論**：段階的マージ（スタック型）を推奨。Phase T を独立 PR で先に main へ（TT 経路は既定オフ＝opt-in の維持と、未認証 NoMate の制限明記が条件）、健全性層はその上に載せ替えた独立 PR で続く。TT 経路の既定有効化は専有条件の性能評価完了後に別途判断する。PR #16 は draft・未マージのまま維持し、マージは本人の承認後とする。
- **F3・F5の実施結果**：F3 は誤注記4箇所（3ファイル）を修正し、厳密5手／公称3手を回帰テストに固定した（兄弟局面の G2p は Mate(1) と判明し併せて修正）。F5 は未検証 solve を crate 内部化し、研究用経路を feature `research-tt-raw` に分離した。全テスト合格。
- **故障注入テストの結果**：偽 Mate／偽 NoMate の注入、予算切れ、キャンセルを含め、**確定判定の漏れは 0 件**（5テスト合格）。正しい判定の注入は本物の証明書で認証される（非空虚性の対照）。
- **残存リスクと方針**：F1 の深さ上限は暫定対策であり完全なスタック安全性ではない（1MiB スタックではなお異常終了、reprove 内 `search_node` は無制限再帰、1525手級の抽出可能性は未検証）。将来案として反復型抽出を記録するに留め、本 PR で大規模リファクタリングは行わない。F4 はメモリ予算の設計のみを本書に記録し、実装は TT・メモリ管理研究の範囲とする。
- **独立レビューの結果**（§11）：追加対応の変更分（`cee929c..ffeafe0`）への新規文脈レビューで、全5観点 survive、指摘は文書面の低6件のみ、総合判定は「条件付き採用可（条件は文書修正のみ）」。
- **最新HEAD・PR・再現手順**：ローカル HEAD `ffeafe0`、リモート `fix/tt-soundness` HEAD `25db16b`（内容一致を照合済み、§10）。PR #16：https://github.com/attaka/rust-tsume/pull/16（draft・未マージ）。関連 Issue：#17。再現手順は §9。

## 1. PR #16 の差分の精査（実測）

PR #16 の base は `main`（`2db02d7`）だが、ブランチ `fix/tt-soundness` は Phase T ブランチの上に積まれている。したがって GitHub 上の差分は以下の合算である（いずれも `git diff` の実測値）。

| 層 | ローカルコミット範囲 | ファイル数 | 増減 |
|---|---|---|---|
| Phase T 本体 | `2db02d7..0ec5ff7`（9コミット） | 21 | +4,553 / −166 |
| 健全性修正＋敵対的レビュー＋本追加対応 | `0ec5ff7..HEAD` | 11（＋本書で12） | +2,774 / −49（本書の docs コミット前） |
| PR 全体（対 main） | `2db02d7..HEAD` | 28（＋本書で29） | +7,278 / −166（同上） |

Phase T 本体の内訳：

- `src/tt_dfpn.rs` 新規（1,803行）：compact 8-way TT df-pn+ エンジン、双方向の持駒優越、ProofDag 抽出。
- 静的／適応推定（`EstMode::Static`／`Adaptive`）、遅延合駒（delayed interposition chains）、fast any_evasion（`src/dfpn.rs`、`src/shortest.rs` 連携）。
- 合法手生成の高速化：bitboard occupancy、make/unmake、allocation-free movegen（`src/board.rs`、`src/movegen.rs`）。これは TT 経路だけでなく全ソルバーに影響する。
- ベンチ基盤と記録（`bench/problems_phase_t.tsv`、`bench/results/phase_t_*.csv`、`docs/phase_t_*.md`、`tests/tt_dfpn_tests.rs`）。

健全性層の内訳：

- 健全性修正（`210b38f`／`6d70703`／`01ae961`／`2561d7f`）：認証境界 `solve_verified`、DisproofCertificate と独立検証器、META_HD テイント、TT 分離。
- 敵対的レビュー（`7e3fe63`／`0916842`／`def76b3`／`cee929c`）：攻撃スイート、F1 修正（抽出深さ上限）、レビュー文書、認証コスト計測例。
- 本追加対応（§5〜§7）：F5（`a3a55da`）、故障注入（`478aafb`）、F3（`004bfe0`）、本書。

### 依存関係の核心

Phase T 時点の `solve_inner_tt`（`0ec5ff7` の `src/dfpn.rs`）は、raw の `TtVerdict::NoMate` をそのまま `DfpnResult::NoMate` に変換していた。Mate 側は抽出＋DAG 検査を経由していたが、NoMate 側には証明書も独立検証もなかった。健全性修正はこの境界を、`solve_verified`＋DisproofCertificate の再生検証＋`DfpnSolver` 側での再検証に置き換えたものである。したがって依存は一方向であり、健全性層だけを Phase T なしに main へ入れることはできない。逆に Phase T 単独では、TT 経路の NoMate は未認証のまま残る。

緩和要因：`DfpnSolver` の TT エンジンは既定オフである（環境変数 `RT_TT_ENGINE` または `set_use_tt_engine` による opt-in。`src/dfpn.rs` の `use_tt_engine` 既定値 `false`）。Phase T を入れても main の既定経路は TT を使わない。

## 2. マージ戦略（結論）

推奨は段階的マージ（スタック型）である。

- **Stage 0（現在）**：PR #16 は draft のまま維持する。追加対応は本ブランチへ分離コミットで積む（F5／故障注入／F3／文書）。
- **Stage 1：Phase T の独立 PR（base = main）**。ゲート条件：(a) Phase T の安全性・性能評価の完了（別系統の Phase T 公平評価、専有条件で実施）。(b) TT エンジンの既定オフ（opt-in）維持を PR 本文に明記し、TT 経路の NoMate が未認証であることを既知の制限として記載する。(c) board／movegen の高速化は全ソルバーに影響するため、Phase T 側の差分テスト証拠（既定不変性テスト等）が揃っていること。(d) 全テスト合格。
- **Stage 2：健全性層の独立 PR（base = Stage 1 マージ後の main、本ブランチを載せ替え）**。ゲート条件：(a) 独立敵対的レビュー完了（済）。(b) F1 修正（済）。(c) F3／F5／故障注入（済、本追加対応）。(d) 認証コストの専有条件再測定は未完であり、その旨を PR 本文に明記する。これは TT 経路の既定有効化のゲートであって、認証境界そのもののマージの必須条件ではない（境界は性能が悪くても安全側に倒れるため）。
- **Stage 3（別判断）**：TT 経路の既定有効化は、専有条件での性能評価（z206・okamura-2004 を含む）と認証コスト測定の完了後、本人の承認で別途判断する。本対応の範囲外。

代替案として、PR #16 を単一のまま両ゲート完了後に一括マージすることも可能だが、Phase T の性能評価で差し戻しが起きた場合に健全性修正まで止まるため推奨しない。いずれの段階でも、マージは本人の承認を得てから行う。Stage 1／2 の PR を実際に切る作業は本対応の範囲外（戦略の提示まで）とする。

## 3. F1 の残存リスクと対応方針

深さ上限 `MAX_EXTRACT_DEPTH = 2048` 手は暫定対策として採用する。完全なスタック安全性を保証するものとは扱わない。

1. **1MiB スタックでは修正後も異常終了する**：上限到達時のスタック使用量は実測 1〜2MiB であり、2MiB では正常に失敗するが 1MiB ではなお溢れる（定数のコメントに記載済み）。方針：制限は維持し、「通常の 2MiB 以上のスタックでの異常終了回避」という主張範囲を明記する。小さいスタックのスレッドから抽出を呼ぶ利用法は想定しない。
2. **reprove 内 `search_node` の無制限再帰**：`extract_rec` の reprove が呼ぶ `search_node` は一般探索と共通で、深さ上限を持たない。F1 の機構（抽出自体の潜行）とは別経路の同種リスクで、既存事項としてレビュー再審査でも指摘されている。方針：堅牢性改善の範囲で、探索側の深さ上限または反復化を別途検討する。本 PR では触らない。
3. **深さ上限による浅い再試行の抑制**：上限起因の失敗が抽出内の `failed` 集合に登録され、同一抽出内の浅い再試行を抑えることがある。影響は完全性のみ（`failed` は false しか生まず、誤った認証は生まない）。方針：現状維持。解けるはずの局面が上限起因で Unknown になる実害が観測されたら、深さ起因の失敗と通常の失敗を `failed` 登録で区別することを検討する。（独立レビュー §11 指摘5：機構の正確な記述は「打ち切られたフレーム自身は登録されず、false を受け取った祖先ノードが登録される。`failed` 集合は反証抽出側のみ」。効果自体は祖先経由で実在する。）
4. **1525手級での証明書抽出可能性は未検証**：上限 2048 はミクロコスモス級の必要深さ 1525 に対して 523 手の余裕があるという計算上の話であり、その規模の実局面で抽出が完走することは未検証である。方針：長手数研究（z206 → 『驚愕の曠野』 → 100手超）の過程で実測する。本 PR の主張範囲には含めない。
5. **将来案：明示的スタックによる反復型抽出**：`extract_rec`／`extract_disproof_rec` を反復型に書き換えれば、スタック使用量をヒープ上の明示データで管理でき、上限を「手数」ではなく「メモリ予算」（§4）で表現できる。検討事項として記録するに留め、本 PR では実施しない。

## 4. F4：証明書まわりのメモリ予算の設計（設計のみ）

現状：`Control` には `memory_budget_bytes` フィールドと `check_memory` の足場があるが、`DfpnSolver`／`BoundedDfpn`／TT 認証経路のいずれも実効的なメモリ上限を執行していない（AGENTS.md Phase F-2 の既知事項）。認証抽出のメモリは呼び出し側 `Control` のステップ予算にのみ比例し、証明書／DAG の蓄積に対する独立上限はない。無制限の `Control` で抽出を呼ぶとメモリを使い切り得ることがレビュー中に実測されている（レビュー文書 §5 F4）。

設計要件（TT・メモリ管理研究に組み込む）：

1. **予算の対象**：(a) 探索 TT／arena、(b) 抽出の作業集合（memo／on_stack／failed、再帰の深さ相当分を含む）、(c) 抽出済み証明書・ProofDag の蓄積、(d) 検証器の再生用 board map、(e) reprove による再探索分。認証経路全体で単一の予算プールを共有し、内訳を計測可能にする。
2. **執行点**：既に `ctl.step()` を呼ぶ境界（抽出・検証・reprove の各再帰／ループ）で `check_memory` を消費量と突き合わせる。消費量はアロケーション計数（証明書ノード数、DAG ノード数、board map 件数と構造体サイズ）で近似し、RSS 実測はベンチマーク側で検証する。
3. **超過時の契約（必須）**：予算超過は異常終了ではなく `StopReason::MemoryBudget` の `Err` として返し、呼び出し側で Unknown へ降格させる。F1 の深さ上限のような暗黙の打ち切りでメモリを縛る設計にしない。
4. **既定値と設定面**：`tt_mb` と同じ流儀で認証予算の既定値と設定 API を用意し、無制限は研究用の明示的な選択に限る。
5. **受け入れ条件**：okamura-2004 級（ピーク RSS 約 1.1GB が観測済み）で、予算あり／なしの RSS・解題可否・Unknown 降格率を計測すること。L1 計測の知見（arena の約 80% が未展開フロンティア、等）と接続して評価する。

実装は TT・メモリ管理研究の範囲で別途行う。本対応では設計の記録のみ。

## 5. F3 の実施結果

- 誤注記の修正（コミット `004bfe0`）：`tests/tt_soundness_fix_tests.rs` のコーパス注記、`tests/tt_dfpn_tests.rs` のコーパス注記と tiny-budget テストの注記・変数名（`nomate_box` → `mate_box`）、`tests/dfpn_tests.rs` の兄弟局面の注記。
- 兄弟局面 `3pkp3/9/3p1p3/9/4R4/9/9/9/9 b G2p 1` の ground truth を oracle で確認したところ **Mate(1)**（13ノード）であり、こちらも「bounded NoMate」の誤注記だったため併せて修正した。本体 `b B2p 1` は oracle で Mate(5)・4,659ノードとなり、レビューの確定値と一致した。
- 回帰テスト `interposition_position_is_strict_mate_5_nominal_3` を追加：厳密手数は `oracle_solve == Mate(5)`、公称手数は `DfpnSolver` Full の `pv_minimal` な PV（長さ3、`verify_line_modulo` 合格）で、それぞれ分離して固定した。`tt_soundness_fix_tests` は 6 件から 7 件になり全合格。

## 6. F5 の実施結果

- `TtSolver::solve` を crate 内部化した（コミット `a3a55da`）。既定ビルドの公開 API が返す確定判定は `solve_verified` のみに限定される。
- 研究用経路は feature `research-tt-raw` の `TtSolver::solve_unverified` に分離した。`examples/tt_cert_perf.rs` は `required-features = ["research-tt-raw"]` を宣言し、研究用ツールとして分離した。
- `TtRawVerdict` 型自体は `TtVerifiedStats.raw`（診断データ）の型として必要なため公開のまま残し、型と `raw` フィールドの doc に「診断専用であり判定として消費してはならない」旨と公開範囲の制限を明記した。
- raw 判定を読んでいたテスト 5 箇所（`tt_dfpn_tests` の tiny-TT テスト、`tt_adversarial_review_tests` の移植性・停止・予算・降格集計）は、`TtVerifiedStats::raw` 経由に書き換えた。これは同一の決定論的探索を包むため、主張の強さは変わらない。
- 検証：`tt_dfpn_tests` 6/6、`tt_adversarial_review_tests` 11/11、`tt_soundness_fix_tests` 7/7、`dfpn_tests` 22/22、lib 単体テスト 13/13 が合格。編集ファイルに新規 clippy 警告なし。
- 残存判断：`extract_proof_dag`／`extract_disproof_certificate` は検証前の証明書データを返す API であり判定自体は返さないため、公開のまま残した（doc に要検証である旨が明記されている）。これらも判定 API に準じて制限すべきかは今後の設計判断として残す。（独立レビュー §11 指摘1：要検証の明記は `extract_disproof_certificate` の doc のみにあり、`extract_proof_dag` の doc にはない。§6 の記述は2 API で分けて正確化することが推奨される。）

## 7. 故障注入テストの結果

実装（コミット `478aafb`）：`solve_verified` を raw 探索と認証半分 `certify_raw` に分離し（本番コードの変更はこのリファクタのみ）、feature `fault-injection` 限定で `solve_verified_with_injected_raw_verdict` を公開した。既定ビルドには注入経路は存在しない。テストは `tests/tt_fault_injection_tests.rs`（feature なしでは空にコンパイルされる）。

検証器単体への攻撃（レビュー §3）とは別に、公開 API の境界で以下を確認した：

- 偽 Mate の注入 → NoMate 局面 2 件（打歩詰め、循環飛車＋歩）：いずれも認証されず Unknown へ降格。
- 偽 NoMate の注入 → Mate 局面 2 件（1手詰：クリーンな Unknown。合駒 Mate(5)：F1 と同条件＝ステップ予算 600k・4MiB スタックのスレッドで、異常終了せず非確定）。
- 対照（非空虚性）：正しい判定の注入は Mate／NoMate とも本物の証明書で認証され、証明書の再検証も合格した。Unknown の注入は Unknown のまま。
- 認証失敗・予算切れ・キャンセル：予算 0 とキャンセル済み `Control` では、注入した主張が真の場合でも `Err`（呼び出し側で Unknown 化）となり、確定判定は漏れない。

結果：5 テスト合格、**誤判定漏れ 0 件**。（独立レビュー §11 指摘2・3：注入面は `raw.verdict` の上書きのみで TT 汚染を伴う raw 故障は未再現であること、偽 Mate 側の assert は `Err` でも合格する設計であること＝いずれもテスト範囲の限定であり境界の破れではない、を併記する。）

## 8. PR 本文の訂正

PR #16 のタイトルと本文を、本書 §1 の層の区別と §2 のマージ戦略、§3 の F1 残存リスク、§5〜§7 の実施結果を反映した内容に訂正した（コネクター経由、読み戻しで確認）。PR は draft・未マージのまま維持する。関連 Issue は #17（TT 健全性の問題追跡。F1〜F5 の重大度・修正状況・回帰テストを記録）を作成し、PR 本文と相互リンクした。親研究目標は Issue #7。

## 9. 再現手順

前提：`export PATH="$HOME/.cargo/bin:$PATH"`、`~/workspace/shogi/tt-soundness/rt`、release ビルド。

```bash
# F3 の固定を含む健全性スイート（7/7）
cargo test --release --test tt_soundness_fix_tests -- --test-threads=1
# F5 で書き換えたスイート（6/6、11/11）
cargo test --release --test tt_dfpn_tests
cargo test --release --test tt_adversarial_review_tests -- --test-threads=1
# 故障注入（5/5、誤判定漏れ0件）
cargo test --release --features fault-injection --test tt_fault_injection_tests -- --test-threads=1
# 研究用ベンチのビルド確認（feature なしではビルド対象にならない）
cargo check --release --features research-tt-raw --example tt_cert_perf
```

注：本対応ではメモリ逼迫（スワップ使用中）のため重いベンチマークは実行していない。認証コストの専有条件再測定（z206・okamura-2004 を含む）は別系統の Phase T 評価の残件であり、本書の数値には含めない。

## 10. 完了確認（2026-12-02、読み戻し実測）

前任エージェントが最終報告なしに終了したため、完了確認担当が全項目を実測で再確認した。

- **push 状態**：同期記録 `~/workspace/shogi/tt-soundness/rt.muse-github-snapshot-sync.json` の最新エントリはローカル123ファイル分をリモートコミット `25db16b612674e9c680a690ceea4aa3c1e790691` として記録。GitHub 読み戻しで PR #16 の head が `fix/tt-soundness` @ `25db16b` であることを確認した。ローカル `ffeafe0` からの変更ファイル全10件（`cee929c..ffeafe0` の差分：変更8件＋追加2件）について、リモート blob SHA とローカル blob SHA の一致を個別に確認した（全件 MATCH）。変更のないファイルは前回ラウンド（`cee929c` → `ebfd896`、121ファイル全件照合済み）の結果を引き継ぐ。結論：**push 済み・内容照合済み**（新規 push は不要だった）。
- **PR #16**：GitHub 読み戻しで、open・draft・未マージ、タイトル訂正済み、本文に層の区別表・マージ戦略・F1残存リスク・F3/F5/故障注入の実施結果・Issue #17 へのリンクを含むことを確認した。base は main @ `2db02d7`。
- **Issue #17**：GitHub 読み戻しで存在を確認（open、タイトル「TT engine soundness: uncertified NoMate in the Phase T TT path — verified verdict boundary (PR #16)」、PR #16 および #7 と相互リンク）。
- **main の不変**：PR #16 の base SHA が `2db02d7709b8b81f825366652047ba43e9d84294` のままであることを読み戻しで確認した。マージはされていない。
- **テスト再実行（現 HEAD `ffeafe0`、release）**：`tt_soundness_fix_tests` 7/7、`tt_dfpn_tests` 6/6、`tt_adversarial_review_tests` 11/11、`tt_fault_injection_tests`（feature 有効）5/5、`dfpn_tests` 22/22、lib 13/13、全て合格。`cargo check --features research-tt-raw --example tt_cert_perf` も成功。
- 注意：作業ツリーの git `origin` はローカルパス（`~/workspace/shogi/phase-t-eval/rt`）を指しており、通常の `git push` は GitHub へ届かない。共有は従来どおりコネクター経由のスナップショット方式で行われている（今回の確認でも新規 push は発生していない）。

## 11. 独立レビュー（追加対応の変更分、2026-12-02）

前任の実施形跡が記録に無かったため、新規文脈のレビュアーを1回使って `cee929c..ffeafe0` の4コミットを反証姿勢でレビューした（レビュアーはファイル無編集、検証用プローブは外部クレートとして実測）。

- **観点1 F5**：survive。`TtSolver::solve` の private 化をプローブで実証（E0624）、再export・別名・bin/example 経由の露出なし、`solve_unverified` は既定ビルドに存在しない（E0599）、`required-features` の実効も確認。本番経路で `raw.verdict` を判定として読む経路は `src/` 内に存在しない。
- **観点2 故障注入**：survive。注入経路は feature 限定で既定ビルドに存在しないことをプローブで実証。`certify_raw` 分離は `cee929c` 時点の本体との逐語移動であることを突き合わせ確認。テストは非空虚（正しい注入は証明書の再検証まで assert）。実走 5/5。
- **観点3 F3**：survive。ground truth を oracle（上限5M）で独立再測定し、本体 Mate(5)・4,659ノード、兄弟 Mate(1)・13ノードが記録と完全一致。回帰テストは厳密（oracle）と公称（pv_minimal＋verify_line_modulo）を分離して固定。
- **観点4 F1残存リスク記録**：survive。`MAX_EXTRACT_DEPTH = 2048` のチェック位置（状態変更前、両抽出関数）、定数コメントと §3・PR 本文の三者一致、`search_node` の無制限再帰（深さ引数なし）を確認。
- **観点5 文書の実測値**：survive。§1 の差分表を `git diff` で再計測し全値一致。テスト件数も全て実走で再現。

指摘は低6件のみ（高・中なし）。いずれも健全性そのものではなく文書・テスト範囲の正確さに関するもの：

| # | 内容 | 扱い |
|---|---|---|
| 1 | `extract_proof_dag` の doc に要検証の警告がなく、§6 の「doc に明記」は同 API については不正確 | 残件として記録（§6 に併記済み）。doc 修正は次の文書コミットで対応するのがレビュアー推奨 |
| 2 | 故障注入は verdict フィールドのみの汚染で、TT 汚染を伴う raw 故障は未再現 | テスト範囲の限定として記録（§7 に併記済み） |
| 3 | 偽 Mate 側 assert が `Err` でも合格し「Unknown へ降格」より弱い（実走では Err なし） | 同上 |
| 4 | 公称最小性は solver 自身の `pv_minimal` 依存。兄弟 Mate(1) はコメントのみで assert 固定なし | 残件として記録。真値自体はレビュアーが実測確認済み |
| 5 | §3.3 の `failed` 登録の機構記述がノード単位で不正確（登録は祖先側、証明抽出側に `failed` はない） | §3 に正確な機構を併記済み |
| 6 | PR 本文のコミット範囲表記が両層とも off-by-one（`7c0d521..` は8コミット、`210b38f..` は11コミット。ファイル数・増減の実測値自体は正） | 残件として記録。PR 本文の表記統一はレビュアー推奨 |

**総合判定：条件付き採用可**。条件はコードではなく文書の修正のみ（指摘1の doc 明記と §6 の正確化、指摘6の PR 本文表記の統一）。いずれも段階的マージ戦略と本人の承認判断自体を妨げるものではない。本記録では指摘を残件として明示し、文書修正コミット自体は今回の完了確認の範囲外とした（実施する場合は新たなスナップショット push と再照合が必要）。

## 12. 残件一覧（本対応の範囲外・未完として明示）

1. 独立レビュー指摘1・6の文書修正（`extract_proof_dag` の doc 明記、PR 本文のコミット範囲表記の統一）。低重大度、コード変更なし。
2. 認証コストの専有条件再測定（z206・okamura-2004 を含む、raw探索／抽出／検証／総時間／ピークRSS／Unknown降格の分離計測）。Phase T 評価系統の残件。
3. PR #16 のマージ判断（Stage 1／2 の PR を実際に切る作業を含む）。本人の承認事項。
4. F4 メモリ予算の実装（Phase F-2、TT・メモリ管理研究の範囲）。
5. 反復型抽出の検討（F1 の将来案）。
