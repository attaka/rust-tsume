# TT健全性修正への独立敵対的レビュー（fix/tt-soundness）

レビュアー：メイン系統とは独立した敵対的レビュアー（2026-12-02）
対象：ブランチ `fix/tt-soundness`、ベース Phase T `0ec5ff7`、修正コミット `210b38f`／`6d70703`／`01ae961`／`2561d7f`、作業場 `~/workspace/shogi/tt-soundness/rt`
前提資料 `TT_SOUNDNESS_FIX.md` は擁護材料ではなく検証対象として扱った。

## 冒頭サマリ（指定形式）

- **新しく解けた作品**：なし（本作業はレビューであり新規解題は目的外）。副産物として、著者コーパスで「bounded NoMate」と注記されていた合駒局面 `3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1` の ground truth を確定した：**厳密5手詰／公称3手**（oracle cap 5M・4,659ノード、DfpnSolver Full の pv_minimal=true で一致）。この局面に対する raw TT の Mate 判定と認証は正しかった。
- **確定できた手数**：上記5手（厳密）／3手（公称）の切り分けのみ。新規の手数確定なし。
- **削減できた探索量**：該当なし（性能改善は本レビューの範囲外であり、レビュアーのコミットに性能変更は含まない）。
- **総実行時間の改善率**：該当なし。同条件比較の実測は§6：認証付きTTは raw 比で z076 6.5倍・z010 3.7〜5.9倍の時間（絶対値では +6〜60ms）を要するが、非TTの DfpnSolver（ProofDagOnly）比では z076 約32〜42倍・z010 約11〜14倍高速であり、認証を付けてもTT方式の速度優位は残る（競合下の参考値、§6参照）。
- **誤判定・Unknownの件数**：誤判定 **0件**（差分行列96回＋ランダム局面ファズ220件＋著者から引き継いだ96回検証、全て oracle と矛盾なし）。Unknown への後退（降格）は測定範囲で **0件**（raw 確定14件→verified 確定14件、内訳一致）。認証由来の Unknown は差分行列で12／96件（raw 側の未確定を含む）。
- **ピークRSS**：性能計測プロセス全体で 3.4MB（対象が小規模局面のため）。認証抽出は呼び出し側 Control のステップ予算に比例してメモリを使う独立上限なし（§5 F4）。
- **KHO・shtsumeとの比較**：本レビューの対象外（健全性レビューであり速度競争の測定はしていない）。
- **採用・棄却・保留の判断**：
  - fix/tt-soundness 本体（認証境界の設計と実装）：**採用推奨**。攻撃は全て検証器に阻まれた。ただし §7 の未証明事項を主張範囲として明記することが条件。
  - レビュアーの F1 修正（抽出の深さ上限）：**採用**（独立再レビューで「留保付き承認」、§5）。
  - RawVerdict の公開範囲（`TtSolver::solve` がライブラリ公開API）：**保留**（設計判断 INV-6 として著者が許容済み。リポジトリ内消費者に誤用はないが、外部公開の是非は本人の判断事項、§5 F5）。
  - main へのマージ：**保留**（本人の承認があるまで禁止のまま）。
- **最新HEAD・PR・再現手順**：レビュー後 HEAD は `def76b3`（fix/tt-soundness。本文書の docs コミットを含む）。中核コミットは `7e3fe63`（攻撃テスト群）→ `0916842`（F1修正）。GitHub へはスナップショット push 済みで全121ファイルの blob 照合が完全一致（リモートSHAの正本は SHARE_MANIFEST.md §3 の最新追記）。PR #16 は作成済み（draft・未マージ、作成時点の head は `ebfd896`。本人が GitHub 上でこの状態を独立確認済み、2026-12-02。最新の head は同期記録と SHARE_MANIFEST.md §3 の追記が正本）。再現手順は §9。

## 1. レビュー範囲と方法

- コード精読：修正差分（`0ec5ff7..2561d7f` の `src/dfpn.rs`／`src/tt_dfpn.rs`）、設計文書 `docs/tt_soundness_fix_design.md`（不変条件 INV-1〜INV-6 と未証明事項§3）、前提資料 `TT_SOUNDNESS_FIX.md`。
- 引き継ぎ証拠（再実行していない）：著者の差分検証96回（clusters {1,16} × (dom,delay) 3組合せ）と §4 の自己レビュー。本レビューの実行検証は、未実施の構成・攻撃面に限定した（徹底事項3）。
- 本レビューの実行検証（全て release、最終 HEAD `0916842` で再実行し合格）：
  - 偽造 DisproofCertificate 変異攻撃（モジュール内単体テスト 4件）
  - 偽造・変異 ProofDag 攻撃（統合テスト 2件）
  - 証明書の移植性、キャンセル／期限／認証予算での劣化（3件）
  - raw→verified 降格集計（16局面）
  - 未実施構成の差分行列（clusters {2,256} と (dom,delay) の off/off・混合、96 solves）
  - ランダムプレイアウト局面ファズ（220局面、oracle cap 20,000）
  - 小TTでの再証明ストレス（z076／z010）
  - DfpnSolver 経由の (dom,delay)=(off,off) エンドツーエンド差分

## 2. 重点確認項目（本人指定10件）への判定

| # | 項目 | 判定 | 根拠 |
|---|---|---|---|
| 1 | 確定判定が独立検証を必ず経由するか | 合格 | `solve_inner_tt` は `solve_verified` のみ使用。Mate は携行DAGを `check_proof_dag_for_controlled`＋`verify_proof_dag_covering` で、NoMate は証明書を `verify_disproof_certificate` で再検証し、失敗・Err は全て Unknown。経由しない確定経路は精読でも実行でも見つからなかった |
| 2 | DisproofCertificate の被覆と逃れの保証 | 合格 | 検証器は実盤面再生のみで、全ORの全王手→AND在籍、全ANDの選択手∈実evasion_moves、到達可能性の一致を検査。偽造変異は全て受理されなかった（§3） |
| 3 | 循環証明書と千日手の整合 | 合格（モデル内） | 証明書の共帰納的意味論は「玉方が詰みを無限に回避できる（千日手成立を含む）＝攻方失敗」であり、詰将棋の反証概念と一致する。攻方の連続王手による千日手も攻方失敗として扱われ整合。これはエンジンの文書化されたモデル（AGENTS.md Theorem 2 と同じ前提）の範囲内の主張 |
| 4 | 千日手・履歴依存性・持駒優越の組合せ | 合格（測定範囲） | META_HD により履歴依存の集計値は終端以外で確定に使われない。テイント付き Exact エントリが持駒の異なる優越 lookup へ漏れないことを単体テストで確認。循環飛車（持駒あり／なし）を含む差分行列・ファズで矛盾0件 |
| 5 | TT追い出し後の再証明と陳腐化 | 合格（測定範囲） | clusters {1,2} の小TTで z076／z010 を再証明ストレス：certified NoMate は出ず、Mate のDAGは厳密チェッカー合格。設計文書§3 の「reprove 中の pn=0 store」未解決論点は、抽出が実手と実 is_mated のみでDAGを組み最終ゲートが独立検証であるため、偽 Mate を構成できないことを精読で確認（境界を越える構成は見つからなかった） |
| 6 | META_HD の保存・伝播・失効の全経路 | 合格 | 全 store 呼び出し箇所を列挙し、終端 store は全て hd=false でマスクされること、非終端の閾値 store のみ `loop_hd \|\| any_child_hd` を伝播すること、Exact ヒット時に init_child が伝播することを確認。終端上書きでテイントが消えることも単体テストで確認 |
| 7 | 遅延合駒による合法応手の欠落 | 合格 | 遅延は重複する合駒を後回しにするだけで恒久的に落とさない。AND節点の pn_n に defer ペナルティ（≥1）が残る間は終端 store が起きず、dn_n==0 は単一の反証応手で十分なため健全。合駒局面を含む全差分検証で矛盾0件 |
| 8 | 有限手数と無制限探索の情報混同 | 合格 | TtTable はモジュール private 化済み。BoundedDfpn（shortest.rs）は TtSolver／TtTable を参照しない（grep で確認）。認証 Mate が返すのは検証器の upper_bound であり、手数の主張はそちらに限定される |
| 9 | 予算切れ・キャンセル・認証失敗時の Unknown 劣化 | **指摘あり → F1 で修正済み** | 停止フラグ事前セット・過去 deadline・認証 Control の予算0 はいずれも Unknown／Err を確認。ただし認証抽出そのものが深さ無制限で、異常終了し得た（F1） |
| 10 | RawVerdict の外部への誤公開 | 保留（F5） | リポジトリ内の消費者（dfpn.rs／usi.rs／main.rs／examples）は全て検証経由で、未検証判定を確定として消費する経路なし。一方 `pub mod tt_dfpn` により `TtSolver::solve` はライブラリ公開APIとして到達可能で、doc には UNVERIFIED の警告がある。INV-6 の設計判断として記録し、判断は本人へ |

## 3. 検証器自身への攻撃結果

### DisproofCertificate 検証器（`verify_disproof_certificate`）

有効な証明書（循環飛車＋持駒歩、AND節点複数）への変異は**全て受理されなかった**：

- root の OR集合からの除去／attacker 反転／空の証明書
- AND節点の除去（王手の被覆漏れ）／OR到達先の除去（選択手が証明書外へ出る）
- 選択手を「証明書外へ行く別の合法逃れ」へ差替（実際に発動するAND節点が存在し、全件拒否）
- 選択手を生成されない手（玉がその場に留まる手）へ差替
- 到達不能な OR／AND 節点の追加（到達可能性カウントで拒否）
- 詰み1手局面への手製証明書（全王手の子を入れ偽の選択手を入れたもの、子を欠いたもの）
- 別局面への流用：持駒を減らした局面／増やした局面／手番を反転した局面のいずれでも Ok(false)

正対照（無変異の証明書）は Ok(true)。

### ProofDag 検証器（`check_proof_dag_for` 系）

手製DAG・ソルバー産DAG（z076、180節点）への変異は**全て受理されなかった**：

- 詰んでいない局面で root=Mated と主張／非王手の Attack 手／王手だが詰まない手＋偽の Mated 葉
- 応手の欠落／応手エントリの重複／応手の手を重複に差替（被覆漏れ）
- 応手の子DAG差替（相互互換でない箇所で実施し拒否を確認。§5 F2 の注意参照）
- root を Defend 節点へ差替（手番不一致）／循環DAG（Attack の子を祖先へ向け替え）／別局面（z010）への z076 DAG の流用

## 4. 差分検証の集計

- 未実施構成の差分行列：96 solves → certified Mate 48、NoMate 36、Unknown 12。oracle との矛盾 **0件**。全ての certified 判定は第二の検証器（Mate は厳密チェッカー、NoMate は証明書再検証）でも合格。
- ランダムプレイアウトファズ：220局面（既存コーパスにない局面）。oracle 決定99件、certified 152件、矛盾 **0件**、oracle 決定済みで verified が Unknown に後退したもの **0件**。certified 判定は全件、検証器で再確認済み。
- 降格集計（16局面、clusters=8、dom+delay）：raw Mate 8／NoMate 6／Unknown 2 → verified Mate 8／NoMate 6／Unknown 2。降格 **0件**（この範囲では認証は raw 判定を全て通した。認証が実際に raw 誤判定を弾く場面は今回の測定範囲には現れなかった＝認証の「保険」が発動する場面は未測定）。
- 再証明ストレス：z076（clusters {1,2} × 3組合せ）、z010（clusters {2}）：certified NoMate 0件、Mate のDAGは全て厳密検証合格。

## 5. 発見事項

### F1（中：堅牢性）認証抽出の再帰に深さ上限がなく、プロセスが異常終了し得た → **修正済み**

- 内容：`extract_rec`／`extract_disproof_certificate` の再帰に深さ上限がない。反証戦略の存在しない局面（例：Mate(5) の合駒局面）へ大きなステップ予算で抽出を呼ぶと、単純路に沿った潜行がスタックを溢れさせ、プロセスが SIGABRT で死ぬ。再現条件：ステップ予算600k・スタック4MiB、または予算1M・スタック8MiB。10万ステップでは正常に Err(NodeBudget)。
- 生産経路での意味：`solve_verified` は「未検証の raw 判定」の後に抽出を呼ぶ。raw NoMate が誤りだった場合に、Unknown へ劣化するはずがプロセス異常終了になる。項目9の契約違反。
- 修正（コミット `0916842`、健全性／堅牢性のみ）：両再帰に `MAX_EXTRACT_DEPTH = 2048`（手数単位、root=0）を導入し、上限超過は Ok(None)／Ok(false) を返す。上限チェックは状態変更（on_stack／memo／証明書）より前に置いた。実測：上限到達時のスタック使用は 1〜2MiB（2MiB で正常失敗、1MiB ではなお溢れる）。1525手のミクロコスモス級でも必要深さ1525に対し523手の余裕がある。
- 回帰テスト：`extraction_on_strategyless_position_fails_instead_of_crashing`（修正前はテストバイナリごと異常終了、修正後は 6.6秒で正常失敗）。
- 独立再レビュー（修正後コードへの分身レビュー）：**留保付き承認**。留保は (a) extract_rec 内の reprove が呼ぶ `search_node` の再帰は一般探索と共通で無上限のまま（既存事項、F1 の機構ではない）、(b) 上限起因の failed 登録が同一抽出内の浅い再試行を抑えることがある（完全性のみ）、(c) コメントの「2048 levels」は正確には2048手／2049フレーム（本文書と定数コメントで手数表記に統一済み）。

### F2（テスト側の学び）子DAG交換が「正しく受理される」ケースがある

z076 の DAG で最初に見つけた Defend 節点は、玉方が同じマスへ香・桂・銀・金のいずれを合駒しても、攻方が同一手でその駒を取って同一の詰み局面に帰着するため、子DAGの交換が真に有効だった。検証器の受理は正しい。攻撃は「交差検証で互換でないことを先に確認した箇所」でのみ意味を持つ形にテストを修正し、その形では拒否を確認した。検証器の欠陥ではない。

### F3（文書の不一致）著者コーパスの注記が1件、実態と異なる

`tests/tt_soundness_fix_tests.rs` のコーパス注記で合駒局面が "bounded NoMate" とされているが、実態は厳密5手詰／公称3手（§冒頭）。著者の差分テスト自体は oracle と比較しているため証拠の結論には影響しないが、AGENTS.md の用語（有界探索は NoMate を返さない）とも合わない。注記の修正を推奨する（本レビューでは著者のファイルを書き換えていない）。

### F4（観察）認証抽出のメモリには独立した上限がない

抽出の作業量は呼び出し側 Control のステップ予算でのみ制限され、証明書／DAG の蓄積に対するメモリ上限はない（`StopReason::MemoryBudget` が未実装である AGENTS.md §5 F-2 の既知事項と一致）。傍証：本レビューのファズが無制限 Control で抽出を呼んだ際、ランダム局面でメモリを使い切り OOM 終了した（実運用の DfpnSolver はノード予算付き Control を渡すため、この形では発動しない）。本番予算（例：200万ステップ）でも証明書サイズに比例したメモリは発生し得る。okamura-2004 で観測された約1.1GB のピークRSSとの関連は未測定。

### F5（保留）RawVerdict の公開範囲

§2 項目10 の通り。リポジトリ内の誤用はなし。公開APIとしての是非は設計判断として本人へ保留する。

## 6. 性能計測（認証の価格と、TT優位の残存度）

方法：`examples/tt_cert_perf.rs`、release、新鮮なソルバーで raw `solve` と `solve_verified` を同一構成（clusters=64、dom+delay、予算200万）で比較。**注意：測定時に他系統の計算ジョブ（int2_z206 等）が走っており負荷が高かったため、以下の絶対値は競合下の参考値**である（2回測定し傾向は一致）。専有条件での再測定が望ましい。

| 局面 | raw | verified | 倍率 | DfpnSolver (ProofDagOnly) | 認証付きTTの優位 |
|---|---|---|---|---|---|
| z076（Mate） | 1.16〜1.92 ms | 7.53〜12.58 ms | 6.5倍 | 317〜403 ms | 約32〜42倍 |
| z010（Mate 19） | 12.23〜20.13 ms | 71.63〜74.11 ms | 3.7〜5.9倍 | 805〜1013 ms | 約11〜14倍 |
| 合駒（Mate 5） | 0.06〜0.08 ms | 0.11〜0.17 ms | 約2倍 | 1.29〜1.41 ms | 約8〜12倍 |
| 循環飛車＋歩（NoMate） | 0.13〜0.21 ms | 0.14〜0.23 ms | 1.1倍 | — | — |
| 打歩詰め（NoMate） | 0.02〜0.03 ms | 0.04〜0.06 ms | 約2倍 | — | — |

- 認証の絶対コストは小さい（DAG 76〜180節点の抽出＋検証で最大でも数十ms）。倍率が大きく見えるのは raw 自体が高速なため。
- ピークRSS：計測プロセス全体で 3.4MB（小規模局面のみの測定。長手数での値は未測定）。
- 結論：認証を付けても、高速TT方式の性能上の利点（対 DfpnSolver で1桁以上の速度差）はこの測定範囲では残る。長手数・大規模局面での認証コストは未測定であり、Phase T 評価（別系統）の範囲。
- **専有条件での最終測定は未実施（保留）**：2026-12-02 15:16 の資源管理方針（最終性能測定は原則専有実行、実行時の資源状態を記録）に従い、競合下の数値を最終値とはしない。2026-12-02 15:18 時点の環境記録：セル制限は共有CPU 1.5・共有メモリ6GiB、ホストは4 CPU・メモリ7.9GB・スワップ1GB（うち449MB使用中）、空きメモリ約0.8GB、ロードアベレージ約2.5。他系統の `c115_eval corpora` と `int2_z206` が各約67% CPU で実行中のため専有条件が成立せず、終了後に同じ `tt_cert_perf` を専有で再実行して本節を更新する。

## 7. 健全性主張の正確な範囲と未証明事項

本レビューが支持する主張：

- 「`solve_verified`／DfpnSolver のTT経路が返す Mate／NoMate は、独立検証器（ProofDag 厳密検証＋被覆検証、DisproofCertificate 再生検証）を通過したものだけである」— コード精読と、検証器への直接攻撃（§3）の範囲で支持。
- 「測定した差分範囲（コーパス＋ファズ、延べ400件超の certified 判定）で oracle との矛盾は0件」— 差分テストの証拠であり、数学的証明ではない。

未証明・未判定のまま残る事項（著者の設計文書§3 と本レビューで確認）：

- reprove 中に store される pn=0 エントリの健全性は「議論」であって証明ではない（本レビューでは反例を構成できなかったが、証明もしていない）。
- dom_disproven の条件付き健全性（GHI 応急策の caveat）は Phase E-3 の課題として残る。認証層はこの caveat を継承する（認証は「TT が主張する証明」を検証するのであって、dom 経由で得た主張も検証対象になるため、caveat が誤判定に直結する経路は検証で遮断される、というのが設計の立場。本レビューの測定範囲では反例なし）。
- 千日手の扱いはエンジンのモデル（繰り返し＝攻方失敗）内での整合のみ確認。実際の対局規則の細部（連続王手の千日手の扱い等）との完全な対応は未検証。
- F4 のメモリ上限、reprove 内 search_node の深さ（再レビュー留保a）は未解決の堅牢性事項。

## 8. PR本文案（fix/tt-soundness へのレビュー反映PR用）

**作成済み（2026-12-02 15:16 の本人方針を受けて）**：PR #16 https://github.com/attaka/rust-tsume/pull/16 （draft、head `fix/tt-soundness` @ `ebfd896`、base `main` @ `2db02d7`）。本文には F1 の内容・原因・修正差分・回帰テスト・残存する留保を全て含めた（以下の本文案と同内容で実際に投稿し、読み戻しで完備を確認済み）。マージは本人の承認があるまで行わない。なお PR の head はレビュー済みスナップショットに固定するため、本書のこの追記はブランチ側コピー（`docs/tt_adversarial_review.md`）には反映していない。

> **Title**: Adversarial review of the TT soundness fix: attack suites + extraction depth cap (F1)
>
> **What this PR contains**
> - Independent adversarial review test suites (`tests/tt_adversarial_review_tests.rs`, new unit tests in `src/tt_dfpn.rs`, `examples/tt_cert_perf.rs`): forged `DisproofCertificate` mutations, forged/mutated `ProofDag` attacks, certificate portability, cancellation/deadline/budget degradation, raw→verified downgrade accounting, a differential matrix vs `oracle_solve` on configurations the fix suite did not run (clusters {2, 256}, (dom,delay) off/off and mixed; 96 solves), a 220-position random-playout differential fuzz, and tiny-TT reprove stress. All attacks were rejected; 0 oracle contradictions; 0 downgrades in the measured corpus.
> - One soundness/robustness fix (F1): `extract_rec` / `extract_disproof_rec` recursion is now capped at `MAX_EXTRACT_DEPTH = 2048` plies. Previously, extraction on a position with no certificate (reachable through a wrong raw verdict — the failure mode the verified boundary exists to contain) could abort the process with a stack overflow instead of degrading to `Unknown` (reproduced at a 600k step budget / 4 MiB stack). The cap check runs before any state mutation; impact is completeness-only.
>
> **Soundness claim (exact scope)**
> Certified `Mate`/`NoMate` from the TT path are gated by the independent verifiers; this PR's attacks found no path around them in the tested surface. This is differential-test and code-review evidence, not a mathematical proof. Unproven items in the design doc §3 (reprove pn=0 stores, GHI caveat for `dom_disproven`) remain open and are inherited, not resolved, by this PR.
>
> **Tests**
> - New: `tt_adversarial_review_tests` 11/11 pass (release, sequential); new `tt_dfpn` unit tests 4/4 pass.
> - Regression: `extraction_on_strategyless_position_fails_instead_of_crashing` aborts with SIGABRT before the fix commit and passes after it.
> - Existing: `tt_soundness_fix_tests` 6/6, `tt_dfpn_tests` 6/6, `proof_tests` 16/16, `dominance_tests` 6/6, lib 13/13 pass at HEAD. No new clippy warnings in added/edited files.
> - Independent re-review of the F1 diff: accepted with reservations (recorded in the review document).
>
> **Performance (contention-affected reference values)**
> Certification costs 1.1×–6.5× over the raw TT search on small problems (absolute: ≤ ~60 ms), while the certified TT remains ~11×–42× faster than `DfpnSolver` (ProofDagOnly) on z076/z010. Peak RSS of the measurement process: 3.4 MB. Re-measurement on an idle machine is recommended before quoting these numbers.
>
> **Reproduction**
> `cargo test --release --test tt_adversarial_review_tests -- --test-threads=1` and `cargo run --release --example tt_cert_perf` at HEAD `def76b3`.
>
> **Not in scope**: no merge to `main` (awaiting owner approval); no performance changes; the corpus comment discrepancy (F3) is reported, not edited.

## 9. 再現手順

前提：`export PATH="$HOME/.cargo/bin:$PATH"`、`~/workspace/shogi/tt-soundness/rt`、release ビルド。

```bash
# 攻撃スイート全体（逐次実行を推奨：並列だとメモリ競合で OOM することがある）
cargo test --release --test tt_adversarial_review_tests -- --test-threads=1 --nocapture

# 偽造証明書の単体攻撃
cargo test --release --lib -- forged tainted

# F1 の修正前再現（7e3fe63 の時点＝テストのみ・修正なしで実行すると異常終了する）
git checkout 7e3fe63
cargo test --release --test tt_adversarial_review_tests -- \
  --exact extraction_on_strategyless_position_fails_instead_of_crashing
git checkout 0916842   # 修正後は同じテストが合格する

# 性能計測（専有条件で）
cargo run --release --example tt_cert_perf
```

## 10. 成果の保存

- ローカルコミット：`7e3fe63`（テスト）、`0916842`（F1修正）、`def76b3`（本書の docs 追加）。いずれも fix/tt-soundness 上、main は不変（`2db02d7`）。
- 本書は統合研究フォルダに保存し、同内容をブランチ側 `docs/tt_adversarial_review.md` にも置いてスナップショットに含めた。
- GitHub へのスナップショット push 完了：全121ファイルの blob SHA が完全一致（不足・余分・不一致いずれも0）。リモートSHAと同期記録の所在は SHARE_MANIFEST.md §3 の追記が正本。
