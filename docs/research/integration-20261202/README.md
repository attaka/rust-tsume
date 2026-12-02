# 統合研究ドキュメント（2026-12-02）

attaka/rust-tsume における3エージェント（AGY／Codex／Muse）の統合研究の記録。
最終目標は Issue #7：健全性を維持したまま公平な実測で KHO・shtsume を超えること。
方向性：「推定を軽くし、証明を蓄積し、安全に再利用し、同じ探索を二度と繰り返さないエンジン」。

## 各研究の状態

| 研究 | 状態 | 対象ブランチ／コミット | 備考 |
|---|---|---|---|
| Phase 1 調査（AGY／Codex／Claude棚卸し＋横断分析） | 完了 | 本フォルダの各調査文書 | 実コード精読ベース |
| INT-1（z206 の49手／43手の根拠の独立検証） | 進行中 | `research/int1-z206-main`（起点 main `2db02d7`） | 証明ログ・棋譜の取得と別経路での独立検証、無駄合手順の特定 |
| N1 Certified DisproofDag（単一Req集合の最小構成） | **完了・確定** | `research/n1-disproof-dag`（`~/workspace/shogi/rust-tsume-n1`、最終 `1ce07b1`） | 健全性仮説＝実験的支持、性能仮説＝棄却で確定（2026-12-02 本人承認）。本番 BoundedDfpn 接続はゲートで停止（承認済み）。性能研究は終了し、Antichain 拡張には着手しない。独立検証器・健全性修正・反例・生データは保全対象（下記） |
| 因子分離 2×2（none/static × delayed off/on） | 完了 | `phase-t`（ローカル `c85f1f3`） | 同一バイナリ・3反復。生データは `factorial_raw.tsv`。仮説判定は下の判定一覧 |
| Phase T 評価（推定方式の公平比較＋TTレビュー） | 完了 | `PHASE_T_EVAL.md` | 適応推定は不要と結論。N2 は凍結 |
| Static＋遅延合駒（推定層の構成） | **既定候補として確定** | `FACTORIAL_EVAL.md`／`PHASE_T_EVAL.md`（`phase-t` `c85f1f3`） | 留保：z027 では両因子とも訪問数が増える性能逆行がある。static 系は証明手数が短くなる違いがある（実測：z027 で proven_bound 13 対 none 系 17） |
| TT 健全性修正 | 完了（独立レビュー通過・**未マージ**） | `fix/tt-soundness`（`210b38f` 設計／`6d70703` 本体／`01ae961` clippy／`2561d7f` 追補テスト） | main へのマージは引き続き承認制 |
| 長手数新規調査（DCE／TCA／Footprint） | 完了 | `LONGMATE_SURVEY.md` | 移植前に重複・停滞の内訳計測（L1）が先という結論 |
| Conditional Proof TT | **凍結（着手条件未達）** | `CONDITIONAL_PROOF_TT.md` | 2026-12-02 本人決定。N1 が性能上の利益を示さなかったため着手条件を満たさず、条件の緩和はしない。本格実装は禁止のまま |
| Memory-Efficient Long-Mate Search | 研究候補として登録のみ | `MEMORY_EFFICIENT_LONGMATE.md` | 第一段階は実装ではなく原因分析。着手は INT-1 完了後、本人の承認事項 |
| L1 ボトルネック計測 | 完了 | `research/l1-measurement`（`1f5ae4d`） | `L1_MEASUREMENT.md`＋`l1_raw/` |
| L2 因子分離計測（Issue #19）＋無駄合探索中処理（Issue #23） | **完了** | `research/muse/issue-19-l2-factorization`（ローカル `28fdb8f`、リモート snapshot `0193d74`、158/158照合） | `L2_RESEARCH.md`＋`l2_raw/`。Gemini実装課題 P1〜P6 を提案。無駄合は H-M1 条件明文化（探索中判定は df-pn 本線では棄却） |
| N4 二層手数確定（厳密／公称の分離） | 未着手 | INT-1 の結果が入力 | Issue #7 成功条件の再定義案を含む |
| N2 認証コスト適応型推定 | 凍結 | — | Phase T との公平比較で必要性が確認されるまで着手しない |

## 全研究の判定一覧（成功・失敗・未判定）

2026-12-02 時点の確定状態。各仮説・系統ごとに、判定、根拠文書、対象コミットを示す。「実験的支持」は数学的証明ではない。

| 仮説・系統 | 判定 | 根拠文書 | 対象コミット／所在 |
|---|---|---|---|
| N1 健全性仮説（H-N1-a：単一Req付き反証証明書の抽出・独立検証・T1包含再利用は誤判定を生まない） | **実験的支持（確定）** | `N1_RESULTS.md`（`~/workspace/shogi/rust-tsume-n1/docs/research/muse/`） | `research/n1-disproof-dag`（設計 `f8db868`〜レビュー記録 `1ce07b1`）。コーパス8,995クエリ＋差分ファズ約39.6万クエリで誤判定ゼロ |
| N1 性能仮説（H-N1-b：探索間永続化の実用性） | **棄却（確定）** | 同上 | ヒット9件、切り離し回数不変 |
| N1 性能仮説（H-N1-c：切り離し地点変換＋需要駆動の実用性） | **棄却（確定、純損益基準）** | 同上 | 削減6,112訪問に対し証明書総コストが上回り、総時間は中央値で悪化 |
| N1 本番 BoundedDfpn 接続実験 | **ゲートで停止（実施せず。本人承認）** | 同上 | 成功条件未達のため接続せず、失敗として記録 |
| N1 Antichain 拡張 | **着手しない（確定）** | 同上 | 律速は Req 集合の表現力ではなく証明書の生成・検証・照合コスト |
| N1 の保全対象 | **保全** | `N1_DESIGN.md`／`N1_RESULTS.md` | 独立検証器、健全性修正（チェッカー硬化 `b07a44c`）、反例（チェッカー単体の偽証明書受理。現行パイプラインでは到達不能）、生データ。再現：`examples/n1_eval.rs`、`examples/n1_adv_probe.rs`。所在：`~/workspace/shogi/rust-tsume-n1`、ブランチ `research/n1-disproof-dag` |
| 因子分離 H-F1（static 推定に独立した性能効果がある） | **支持** | `FACTORIAL_EVAL.md` | `phase-t` `c85f1f3`。ただし z027 の逆行を明記 |
| 因子分離 H-F2（遅延合駒の効果は推定なしでも成立する） | **支持** | 同上 | z206 で訪問数 −58%・時間 −67%。ただし z147 の解題は組合せでのみ成立 |
| 因子分離 H-F3（2因子の交互作用） | **相補的** | 同上 | z147 は static＋遅延合駒の組合せでのみ解題。**前任の結論「決定的因子は遅延合駒単独」は本実験で修正された** |
| 因子分離 H-F4（低持駒局面では static は効かない） | **棄却** | 同上 | muso_030 で訪問数・時間とも改善（ただし容易な問題で留保付き） |
| 因子分離 H-F5（長手数難問の失敗は推定律速ではなくメモリ律速） | **支持** | 同上 | okamura-2004 は全構成 arena 上限到達で停止。推定時間率は最大2.9% |
| 推定時間率100.8%（Phase T 評価時の異常値） | **計測欠陥と確定** | 同上 | 異精度タイマーの比による見かけの異常。修正後の計測では最大16.5% |
| Static＋遅延合駒の既定化 | **既定候補として確定** | `FACTORIAL_EVAL.md`／`PHASE_T_EVAL.md` | 留保：z027 の性能逆行、static 系の証明手数の短縮 |
| 適応型推定の既定化／N2（認証コスト適応型推定） | **見送り・凍結（確定）** | `PHASE_T_EVAL.md` | Phase T 比較で必要性が確認されない限り着手しない |
| TT 健全性修正 | **完了（独立レビュー通過）** | `TT_SOUNDNESS_FIX.md` | `fix/tt-soundness`（最終 `2561d7f`）。**未マージ**（マージは承認制）。96回の検証付き解法で誤判定0、敵対的レビュー5観点で破れず |
| Conditional Proof TT | **凍結（着手条件未達）** | `CONDITIONAL_PROOF_TT.md` §4.2 | N1 が性能上の利益を示さなかったため。条件の緩和はしない |
| INT-1（z206 二層確定の独立検証）／N4 | **未判定（進行中／未着手）** | INT-1 成果物（作成中） | N4 は INT-1 の結果が入力 |
| C11-5／N3（失敗駆動の適応的共有） | **未判定** | `C11_5_DESIGN.md`（設計のみ） | 着手前提の E18 が未記録 |
| 長手数調査の最小実験 L1〜L3 | **未判定（提案段階）** | `LONGMATE_SURVEY.md` | L1（重複・停滞の内訳計測）が移植判断の前提 |
| Memory-Efficient Long-Mate Search | **未判定（登録のみ）** | `MEMORY_EFFICIENT_LONGMATE.md` | 第一段階は原因分析。着手は INT-1 完了後・本人承認 |
| L2 因子1（bookkeeping の単独支配要素 ≥20%） | **支持されず（基準未達）** | `L2_RESEARCH.md` §2 | 最大は索引操作14.2%。削減可能プールは合算≈30%（索引＋ループ走査＋ppt）。提案 P2〜P5 |
| L2 因子2（軽量フロンティアで arena メモリ ≥50% 削減） | **支持** | `L2_RESEARCH.md` §3 | ノードの≥66%は Board 不要。軽量記録で −57%、実体化コスト 1〜2%。提案 P1 |
| L2 因子3（Board 圧縮表現） | **保存形式として支持／作業形式として棄却** | `L2_RESEARCH.md` §4 | PackedPos 72B（−70%）、eq 約140倍高速。ただし全走査は4〜12倍低速 |
| L2 因子4（TT 再導出コスト ≥10%） | **支持** | `L2_RESEARCH.md` §5 | 最外エピソードで総訪問の43.9%（64MiB、okamura 5M訪問） |
| L2 因子4（TT 犠牲者ポリシーの改善） | **棄却** | `L2_RESEARCH.md` §5 | 代替案はいずれも基準未達。現行ポリシー維持。世代優先は単一 solve 内では無効果（p0≡p2） |
| 無駄合 H-M1（探索中判定の健全性条件） | **支持（条件明文化）** | `L2_RESEARCH.md` §6 | 健全なのは L0 が厳密値かつ畳み手順が証明済みの場合のみ。証明上限での代用は反例あり（抽象モデル＋z206 の53対49）。df-pn 本線への探索中組み込みは棄却 |
| 無駄合 H-M3（公称手数の算出一致） | **部分的に支持** | `L2_RESEARCH.md` §6 | 既存テスト群 7/7。通過範囲外のコーパス差分検証は未実施 |
| 無駄合 H-M2（探索中処理の性能効果） | **未判定（未計測、理由記録済み）** | `L2_RESEARCH.md` §6 | 健全な変種は探索中に厳密手数を要し df-pn では構成不能 |

## 文書一覧

- `AGY_SURVEY.md` — AGY 成果（ProofDag／Phase S／SharedBounds／Bounded df-pn+／CertifiedAcyclic）の実コード調査
- `CODEX_SURVEY.md` — Codex 成果（Frontier Witness／ProbeCache＋Adaptive／Phase T）の実コード調査
- `INTEGRATION_MAP.md` — Claude 側資産棚卸し、P1〜P5 引き継ぎ、技術対応関係、優先順位
- `CROSS_ANALYSIS.md` — 共通化できる構造、推定／証明の分離、弱点×解消技術、新アルゴリズム仮説（N1〜N4）、組み合わせの限界
- `PHASE_T_EVAL.md` — 推定方式の同一条件比較と TT エンジンの健全性レビュー所見
- `FACTORIAL_EVAL.md` — 推定×遅延合駒の 2×2 因子分離
- `TT_SOUNDNESS_FIX.md` — TT 健全性修正の設計・実装・敵対的テスト結果
- `LONGMATE_SURVEY.md` — DCE／TCA／Footprint LemmaTable の融合可能性と合成の健全性
- `CONDITIONAL_PROOF_TT.md` — 条件付き証明 TT の研究課題登録（反例候補 CE-1〜CE-8、着手条件）。2026-12-02 に着手条件未達として凍結が決定
- `MEMORY_EFFICIENT_LONGMATE.md` — メモリ効率重視の長手数探索の研究候補登録（第一段階は原因分析）
- `factorial_raw.tsv` — 因子分離実験の生データ
- `L1_MEASUREMENT.md` — L1 ボトルネック計測（生データ `l1_raw/`）
- `L2_RESEARCH.md` — L2 因子分離計測（Issue #19）と無駄合探索中処理の研究（Issue #23）（生データ `l2_raw/`）

## 未解決事項

- z206 の厳密49手は Phase S 報告値であり、独立検証は INT-1 で進行中（確定値として扱わない）。公称43手との差6手の無駄合手順の特定も INT-1 の担当。
- E18（seed17 の方式別 RSS）と P5 の残部（clone 負荷の計測）が未完了。C11-5／N3 は E18 を前提に並行研究。
- TT 健全性修正の残存リスク：健全性の主張は境界の証明書検証に依存し、TT 内部の不変条件は数学的には未証明。巨大な NoMate では証明書コストによる Unknown 降格が増える可能性。
- 本番 pn/dn の閾値相対意味論と、Muse 側証明書（閾値フリー）の意味論のずれは未解決（新規研究が必要な領域）。
- 巨大 SCC での署名断片化そのものは、条件を区別する限り解消できない（緩和のみ）。

## 再現手順

- TT 健全性修正のテスト一式：
  `cd ~/workspace/shogi/tt-soundness/rt && cargo test --release --test tt_soundness_fix_tests --test tt_dfpn_tests --lib`
- 因子分離の生データ：本フォルダの `factorial_raw.tsv`（Phase T 評価の生データは `~/workspace/shogi/phase-t-eval/results.tsv`）。
- 各実験の再現コマンド・成功条件は、対応する評価文書（`PHASE_T_EVAL.md`、`FACTORIAL_EVAL.md`、`TT_SOUNDNESS_FIX.md`）に記載。
- 仮説ごとの判定（支持／棄却／未判定）は各文書および `INTEGRATION_MAP.md` の優先順位表が正本。

## 運用規律

- 研究は独立 worktree・研究ブランチで行い、main へのマージは本人の承認まで行わない。
- 性能改善と健全性修正は別の小規模 PR に分離する。
- テストで誤判定ゼロであることと、数学的健全性が証明されたことを混同しない。
