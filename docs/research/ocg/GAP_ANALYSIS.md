# REQ-001〜009 ギャップ分析（OCG 自律研究）

- 制定: 2026-12-03
- 基準 main: `1ce5d48`（PR #95 マージ時点）
- 要件定義書: PR #97 `952e63a`（`docs/solver_requirements.md` v1.0、main 未統合）
- 方針: IMPLEMENTED（実装済み）と ACCEPTED（受入確認済み）を区別。証拠はコード・テスト・実測のみ。

## 総括

健全性基盤（REQ-006/007）が最も成熟しており、独立検証器・証明書・反例回帰テストが実装済み。
解題・作品解（REQ-001〜005）は部分実装で、特に「完全性検証（check）の独立機能」と「全域検証」が欠落。
解析（REQ-008）は初期実装。最適化（REQ-009）は計測基盤あり・長編未達。**ACCEPTED は 0 件**（受入基準の独立確認が未実施）。

---

## REQ-001 解題と完全性検証の分離 — PARTIAL

- 実装: `src/solver.rs`（solve）、`src/shortest.rs`（厳密最短）、`src/mudaai.rs`（無駄合）、`src/sakui.rs`/`src/derive.rs`（作意候補）。solve 側の「公称手数・最短性・無駄合・作意候補」は揃っている。
- 未実装: **check（作品の完全性を独立検証）が独立機能として存在しない**。CLI は `--dfpn/--proof-only/--explain/--analyze/--sakui` のフラグのみで `check`/`verify` サブコマンドがない（`src/main.rs`）。完全性検証が未完でも認証済み解題結果を保持する、という「分離」の契約が型レベルで保証されていない。
- 受入基準（11手作意+17手別解で解題と不完全性を別報告）: **未確認**。

## REQ-002 一般化された無駄合 — PARTIAL / RESEARCHING

- 実装: `src/mudaai.rs` は KHO `mudaai_filter.py` の移植で、**即時無駄合**の `is_mate_modulo` / `filter_pv` / `verify_line_modulo_for`。盤面復帰を必要条件としない方針は AGENTS.md に明記。
- 未実装: **遅延無駄合・一般化無駄合**の必要十分条件は未確立（Issue #23「search 中の除外 vs 事後フィルタ」）。dfpn.rs の `delayed_interpositions` は KHO の遅延**展開**（性能技法）であり、無駄合の「遅延」とは別概念。
- Muda/Effective/Unknown の三値: `mudaai.rs` に effective interposition 判定はあるが、公開三値分類の完全な実装は未確認。
- 受入基準（除外根拠の再検証・未証明除外で誤認証しない）: 即時無駄合は回帰あり、一般化は未達。

## REQ-003 厳密解と慣習的作品解の両立 — PARTIAL

- 実装: 厳密手数 = `oracle_solve`/`shortest.rs`（strict）、公称手数 = `mudaai::filter_pv`/`MateModulo`。`ProvenBound::{Known,Unknown}` で上界を明示。
- 未実装: 慣習規則（同手数駒余り・変長）の**バージョン管理と探索からの分離**が未確立。公称値のゲーム値計算は Issue #55（PR #96 が D_nominal 参照オラクルを追加、未マージ）。
- 受入基準（厳密/公称が異なる作品で双方を別出力）: z206（43公称/49厳密）で `FILTERED_PV` 分離は実測済み。**変長の許容条件は未確定**（要件書も明記）。

## REQ-004 厳密一意性と本質的一意性 — PARTIAL

- 実装: `src/derive.rs` が攻方/玉方の uniqueness を分離（`strict_unique`、PR #90）。`src/sakui.rs` が `SakuiFlags`（余詰・変化・駒余り）。
- 未実装: 成不成・以遠打・移動非限定・手順前後・最終手余詰・変同の**差異の網羅的記録**、および**詰み戦略の同値関係**の数学的定式化（研究課題）。
- 受入基準（同値性未証明なら同一視しない）: 合流棋譜を履歴・手数なしに同値認定しない設計はあり。一般同値関係は未達。

## REQ-005 全域検証と慣習的評価の分離 — RESEARCHING

- 実装: `src/shortest.rs` の `ShortestOutcome::Incomplete` は「全域検証が未完」を表現する内部型。`src/dfpn.rs` の `ShortestOutcome::Incomplete` も同様。
- 未実装: **Complete/CompleteWithNotes/Incomplete/Unknown を作品検証として外部出力する独立機能がない**。初手・途中・長手数余詰の手数無制限検証（全域検証）を「check」として独立実行する経路が欠落。
- 受入基準（公称残り手数内の不詰を無制限の不詰と誤認しない、未検証箇所を明示）: `SoundnessShogi` 回帰で「depth-bound を nomate にしない」は担保。全域検証の明示は未達。

## REQ-006 ゲーム理論に基づく意味論 — IMPLEMENTED（参照実装）/ 研究目標

- 実装: `src/oracle.rs`（最小不動点の到達ゲーム参照ソルバー、`solve_graph`/`solve_graph_with_frontier`）。`src/soundness.rs`（抽象 AND/OR グラフの `reference_solve`・`mate_within`・SCC 厳密解法 `scc_exact_solve`・グラフ版 df-pn `GraphDfpn`）。GHI 処理は `GHI.md` と `RT_GHI_STRICT`（PR #94）。
- 証明済み: AGENTS.md Theorem 1（打歩詰の持駒独立性）、Theorem 2（反証方向の持駒優越、GHI 応急策下で条件付き）。
- 未解決: 探索エンジン（df-pn/TT）の**健全性・完全性の数学的証明**は研究目標。GHI の完全分離（Phase E-3）は未完。
- 受入基準（循環・履歴依存の反例で参照意味論と一致）: `oracle_tests`/`soundness_tests` で差分検証済み（3,847 グラフで 0 誤判定）。ただし「証明」ではなく実験的裏付け。

## REQ-007 独立証明書検証と形式証明 — PARTIAL

- 実装: 詰み証明 `Proof`/`ProofDag` + `check_proof_dag_for`/`verify_proof_dag_covering`（`src/proof.rs`）。不詰証明 `DisproofCertificate` + `verify_disproof_certificate`（`src/tt_dfpn.rs`）。`src/proofpieces.rs`（持駒要求計算・被覆検証）。fault-injection（`tests/tt_fault_injection_tests.rs`、feature `fault-injection`）。
- 未実装: 上下界・最短性・無駄合・同値性・公称解・完全性の**証明書が段階的に未整備**（詰み/不詰の2種のみ独立検証器あり）。**Lean 4 による検証器の健全性の形式証明は未着手**。
- 受入基準（応手欠落・違法手・履歴不整合の改変を拒否）: `tt_adversarial_review_tests`（forged proof DAG / disproof certificate 拒否）で実証済み。

## REQ-008 因果関係・作品構造の数学的解析 — PARTIAL

- 実装: `src/explain.rs`（`--explain`、証明 DAG を全応手付き木へ展開、`analyze_line`/`render_analysis` で代替手を Yes/No/Unknown+継続手数）。`src/features.rs`（`line_features`/`themes()`：打・成・捨て駒・余詰・変化・駒余り・長編）。`src/derive.rs`（最長応手線からの名目手順導出）。
- 未実装: 捨駒・不成・限定打・邪魔駒消去・打歩詰回避などの**手筋の自動認識**、反実仮想の検証、長編の反復・状態変換の抽象化は未達。説明は英語ラベル初版。
- 受入基準（説明を局面・証明・反例に紐付ける）: 部分達成（`explain_tests`）。LLM 非依存の構造化出力はあり。

## REQ-009 健全性を絶対条件とする多目的最適化 — PARTIAL

- 実装: 検証済み TT エンジンが既定（`tt_dfpn.rs`、`verified_tt_engine_is_the_default`）。`bench/`（`run_matrix.py`/`bench_one`/`summarize.py`、git_sha/条件/再現キー付き）。cold/warm 分離・RSS 計測。
- 未達: okamura-2004（59手）は 300s で Unknown（TT visits 100M/109M 枯渇）。『驚愕の曠野』59手・100/200手超・シンメトリー501・ミクロコスモス1525 は未達。**KHO・shtsume との同一条件正式比較（Issue #25/#39）は未完**。
- 既知回帰: Issue #65（warm 最短化劣化で z147 Unknown）。
- 受入基準（再現可能な生データ・比較条件・誤判定/Unknown/回帰の記録）: 計測基盤はあるが正式比較未完。

---

## 対応 Issue マッピング

| REQ | 関連 Issue / PR |
|---|---|
| 001/005 | 未対応（check 分離は新規課題） |
| 002 | #23、`src/mudaai.rs` |
| 003 | #55（公称認証）、PR #96（D_nominal オラクル） |
| 004 | PR #90（strict_unique） |
| 006 | #33（GHI 残リスク）、#31/#32（TT 残リスク）、PR #94（GHI strict） |
| 007 | #7（独立検証）、#17（TT 境界）、PR #8（健全性基盤） |
| 008 | #59（作意コーパス）、#60（解説仕様）、PR #93（line analysis） |
| 009 | #18/#25/#39（コーパス比較）、#65（warm 劣化）、#19/#21（因子計測） |

## 最重要ギャップ（次サイクル候補）

1. **REQ-001/005: check（完全性検証）の独立機能** — 要件上明示され、現行に欠落。全 REQ で最も構造的な未実装。
2. **REQ-007: 証明書種別の拡充**（上下界・最短性・無駄合の独立検証器）— 現状は詰み/不詰の2種のみ。
3. **REQ-009: okamura-2004 解題**（300s Unknown の根本原因）— 実測ボトルネックは estimation（>99% が estimate 内）。
4. **REQ-006: TT 健全性残リスクの解消**（#33/#31/#32）— 健全性優先。
