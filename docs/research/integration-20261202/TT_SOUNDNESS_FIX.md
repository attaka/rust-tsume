# TT 健全性修正 実施報告（Phase T / PR #12 の TT エンジン）

- 実施: 2026-12-02、TT 健全性修正担当
- 作業場: `~/workspace/shogi/tt-soundness/rt`（新規 clone。他担当のツリーは変更なし）
- ブランチ: `fix/tt-soundness`（ベース = Phase T `0ec5ff7`）。**main へはマージしていない**（PR 化可能な独立・小規模ブランチ）
- 設計文書: 同ツリー `docs/tt_soundness_fix_design.md`（不変条件 INV-1〜INV-6、未証明事項 §3）
- 本作業は健全性修正のみ。性能改善は一切含まない。

## 1. コミット

| SHA | 内容 |
|---|---|
| `210b38f` | 修正設計（不変条件・前提・後方互換） |
| `6d70703` | 本体修正（下記 §2）＋敵対的テスト追加 |
| `01ae961` | clippy 警告2件の修正（編集ファイルの新規警告ゼロ） |
| `2561d7f` | レビュー指摘の実測不足（全 SolveMode での NoMate）を埋めるテスト |

## 2. 修正内容

### 修正1: 無検証 NoMate を利用者向け確定判定にしない
- 新規に **DisproofCertificate（反証証明書）** を導入した。内容は「位置的受け側戦略」：OR（攻め方）ノードでは全ての合法王手の行き先が証明書内にあり、AND（受け側）ノードでは合法な回避手が1つ記録され、その行き先が証明書内にある、という閉包集合。循環は共帰納的に許容する（エンジンモデル「千日手 = 攻め方失敗」の下で、無限回避は正当な反証）。
- 独立検証器 **`verify_disproof_certificate`**（新規 free 関数）を実装した。TT を一切参照せず、実盤面の再生（`Board::apply`＋`ExactBoardKey` 再キー化）のみで検証する。持駒優越も使わない。詰んでいる AND 局面は合法回避手が存在しないため証明書に入れない。
- `DfpnSolver::solve_inner_tt` は、NoMate を返す前に証明書をこの検証器で**再検証**する。抽出失敗・検証失敗・中断はすべて `Unknown` へ降格する。

### 修正2: TtSolver 単体 API の無検証 Mate を型で分離
- 生の探索結果の型を `TtVerdict` → **`TtRawVerdict`** に改名し、「未検証であり確定判定として消費してはならない」ことを型名と doc で明示した。
- 新規に **`TtSolver::solve_verified`** を追加した。返す `TtVerifiedVerdict` の確定変種は検証済み証明書を保持する：Mate は `check_proof_dag_for_controlled` ＋ `verify_proof_dag_covering` を通過した `ProofDag`、NoMate は検証を通過した `DisproofCertificate`。消費者が無検証の確定判定を受け取る経路は残っていない（`DfpnSolver` は verified 経路のみ使用）。

### 修正3: 履歴依存性を排除できない反証は Unknown に降格
- 二層で実施した。
  - **内部層**: 非終端（Exact）エントリに履歴依存テイントを記録する `META_HD` ビットを新設した。しきい値超過で保存される集計値が hd 子（千日手葉など）を含む場合にビットを立て、別経路からのヒット時は子を `hd = true` として初期化する。従来はこの情報が記録されず、別経路で `hd = false` として再利用され得た（前任レビューの指摘）。終端エントリではビットを常に落とす（マスキングを `store()` 内で強制）。
  - **境界層**: 証明書抽出はルートから実手順で戦略を再導出するため、探索経路の祖先を千日手葉として仮定した反証は抽出に失敗し、`Unknown` に落ちる。ルート判定の `dn == 0 && !hd` 要求は従来どおり維持した。

### 修正4: bounded 探索との TT 共用を型レベルで禁止
- **`TtTable` をモジュール private 化**した（`pub` を外し、メソッドも非 pub）。`tt_dfpn` モジュール外のコードはこの型を名前で参照できず、`TtSolver` が唯一の所有者になった。`BoundedDfpn`（`src/shortest.rs`、残り手数セマンティクス）はテーブルを保持・共用する手段を持たない。grep でもモジュール外の参照ゼロを確認した。実行時ガードではなく可視性による禁止である。

### 付随する確認（変更なし）
- 再証明中の pn=0 store が抑制されない非対称について：`reprove_avoid` が注入する子は `(pn=INF, dn=0, hd=true)` であり、OR の min 勝者にも AND の pn 合計の構成員にもなれないため、avoid 集合は pn=0 を捏造できない、という解析を設計文書 §3 に記録した。敵対的レビューでもコードと一致することが確認された（ただし証明ではなく議論として明記）。

## 3. 敵対的テストの結果

新規 `tests/tt_soundness_fix_tests.rs`（6件）＋モジュール内単体テスト（1件）：

| テスト | 内容 | 結果 |
|---|---|---|
| verified_tt_never_contradicts_oracle_under_eviction_and_dominance | 16局面（循環・取駒・両王・打歩詰め・持駒格子）× クラスタ数 {1, 16}（強制追い出し）× (優越, 遅延合駒) 3組合せ = **96回の verified 解法**を `oracle_solve` と照合 | 誤判定 **0**。証明書付き Mate は全件 DAG 再検証合格、NoMate は全件証明書再検証合格。非空性も確認（certified Mate ≥3、NoMate ≥3） |
| dfpn_tt_path_only_returns_certified_verdicts | 同16局面を DfpnSolver（TT経路）end-to-end で照合 | 誤判定 **0** |
| dfpn_tt_nomate_is_certified_in_every_solve_mode | Full / ProofOnly / ProofDagOnly の全モードで NoMate 経路を実測 | 合格 |
| disproof_certificate_is_bound_to_its_root_position | 証明書を別の root（詰み局面・別の不詰局面）で検証 | 両方とも正しく棄却 |
| verified_mate_survives_tiny_tt_and_reprove | z010 を128スロット TT で解き、再証明経由の DAG を独立検証。単一クラスタ（8スロット）では Mate 証明書か Unknown のみ許容 | 合格 |
| cyclic_rook_position_is_never_a_certified_mate | 千日手含みの飛車対裸玉を3種の TT サイズで | certified Mate は出ない |
| exact_entry_records_and_returns_hd_taint（単体） | META_HD の記録・伝播・終端マスキング | 合格 |

全テストスイート（release）: **全ターゲット合格、失敗0**（lib 9件、tt_dfpn_tests 6件、tt_soundness_fix_tests 6件、その他既存スイート全て。既存の ignored 1件は従来どおり）。clippy: 編集ファイルの新規警告ゼロ。

再現コマンド:
```
cd ~/workspace/shogi/tt-soundness/rt
cargo test --release --test tt_soundness_fix_tests --test tt_dfpn_tests --lib
cargo test --release   # 全スイート
```

## 4. 独立敵対的レビュー（新規文脈のサブエージェント、修正後コードを攻撃）

5観点すべてで **破れなかった**。誤判定を境界の外へ出す再現 SFEN は構成されなかった。内訳：
1. `verify_disproof_certificate`: 王手限定の十分性（詰将棋モデル内）、choice の合法性検証（real/inter 両方）、到達可能性チェックの迂回、`ExactBoardKey` の完全な同一性（盤面81マス＋両持駒＋手番の全フィールド比較）、循環による有限詰みの受理 — いずれも破れず。
2. 抽出の共帰納的仮定と `failed` メモ: 仮定依存の成功は検証側の到達閉包で捕捉される。`failed` メモの文脈非依存性は完全性の損失（Unknown への格下げ）方向のみ。
3. META_HD: 全 store 経路を追跡し、テイントが不当に消える経路なし。終端 store の hd-free 性の帰納もコードと一致（ただし証明ではない。下記 §5）。
4. 統合: Err 伝播・モード非依存性を確認。レビュー時点で未実測だった全モード NoMate は本報告のテスト追加で実測済みにした。
5. TtTable private 化: 型・所有権の観点で共用不可能を確認。

## 5. 残存リスクと未証明事項（「テストで誤判定ゼロ」と「数学的証明」の区別）

- 本修正の健全性主張は **境界の証明書検証** に依存する。TT 探索内部の主張（「終端エントリは hd-free な集計からのみ保存される」「持駒優越の一般化（atk_cap/def_need/def_cap）が正しい」）は、差分テストで裏付けられた工学的不変条件であり、**数学的には未証明**である。内部で破れても、Mate は ProofDag 検証が、NoMate は証明書検証が境界で止める構造にした、というのが主張の正確な範囲である。
- `verify_disproof_certificate` 自体も新規コードであり、その健全性は安全戦略の議論（有限グラフ上の安全ゲームでは記憶なし戦略で十分）と `oracle_solve` との差分テストに依存する。形式検証はしていない。
- 抽出の完全性は保証されない。本当に NoMate の局面でも、誘導の限界や予算で抽出に失敗すれば `Unknown` に降格する（意図した保守方向）。
- `TtVerifiedVerdict::Unknown` のとき `DfpnSolver` が `aborted = true` とする扱いは修正前からの既存セマンティクスで、外部中断と未確定の区別が呼び出し側で潰れる粗さが残る（健全性ではなく報告精度の問題。レビュー指摘として記録）。
- 抽出・検証とも再帰/到達集合のサイズに比例するコストがかかる。巨大な NoMate 局面では証明書が大きくなり、検証が予算超過で `Unknown` に落ちる可能性がある（性能ではなく完全性のトレードオフ）。

## 6. 後方互換

- TT エンジンは `set_use_tt_engine`（既定 off）の背後にあり、既定ソルバーの挙動は不変（既存テスト `dfpn_default_configuration_is_unchanged` 合格）。
- `TtVerdict` の改名はリポジトリ内の全利用箇所（dfpn.rs、テスト）を更新済み。
