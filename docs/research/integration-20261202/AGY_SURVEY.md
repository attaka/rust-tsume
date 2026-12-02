# Phase 1 調査：Gemini / AGY 成果の実コード精読（AGY_SURVEY）

- 担当: rt 統合研究 Phase 1（AGY 側）
- 日付: 2026-12-02
- 調査方法: 名称・報告ではなく実コードを正とした。GitHub 最新 main（`2db02d7`、PR #10 マージ済み）を `git fetch gh` で取得し `git archive` で読み取り専用に展開して精読した。ローカル作業ツリー（他エージェント作業中）には一切書き込んでいない。
- 主な実体ファイル（main `2db02d7` 時点）: `src/shortest.rs`（2,710 行、Phase S 全体）、`src/proof.rs`（ProofDag）、`src/proofpieces.rs`、`src/dfpn.rs`（統合部＋`certify_acyclic_unbounded_disproofs`）、`docs/phase_s_spec.md`、`tests/shortest_tests.rs`（15 テスト）、`bench/results/phase_s_ablation.csv` / `phase_s_seed_ablation.csv`
- 裏取りした PR: #5（Codex frontier-witness、ProofDag と統合済み）、#6（Phase C-1 ProofDag、基準 `85bed7c` にマージ済み）、#10（Phase S、main `2db02d7` にマージ済み）
- コミット対応: ProofDag = `1da48a3`（Phase C-1）→ PR #6。Phase S 本体 = `231c904`（S-1..S-6）＋ `9650d42`（S-7..S-8）→ レビュー修正 `9c47cba` / `28217cf` / `1bd82c3` / `9fedde7` → PR #10。

## 改訂記録

- 2026-12-02（文書整合）: 用語と手数表記の訂正。(1) 本書で frontier-witness に言及する箇所は、合法手リストのキャッシュではなく「合法手の存在を示す1手の証人の再利用」（Frontier Witness）を指す。同方式は未確定値のみを返し、それ自体は確定証明を生成しない。`estimate()` 全体の証明生成経路（EstWitness／ProofDag 抽出）とは区別する。(2) z206 の「厳密 49 手／公称 43 手」は Phase S の報告値であり、証明ログと棋譜による独立検証が完了するまでは確定値として扱わない旨を各所に注記した。(3) 「合法手キャッシュ」という独立機構は存在しない（CODEX_SURVEY §1）。本書に該当する誤記はなかったが、混同を避けるため本記録に明記する。

## 成熟度の総括表

| 技術 | 成熟度判定 | 一行根拠 |
|---|---|---|
| ProofDag | **実装済み（テスト有）・main マージ済み** | PR #6 で `85bed7c` に入り、PR #10 でも土台として使用。検証器・テスト群あり |
| Phase S（全体） | **実装済み（テスト有）・main マージ済み** | PR #10、敵対的レビュー項目 1〜6 対応済み、アブレーション CSV あり |
| SharedBounds / GraphSharedBounds | **実装済み（テスト有）** | 単一攻方バインド、検証済み注入 API、グラフ同一性バインド、大量差分テストあり |
| Bounded df-pn+ | **実装済み（テスト有）** | `BoundedDfpn`＋グラフ版 `GraphBoundedDfpn` の二重実装で相互検証 |
| CertifiedAcyclic | **実装済み（テスト有）だが実利は未検証** | 健全性テストは厚い。しかしベンチ実測では `seeded_disproofs = 0` で性能寄与ゼロ |
| 反証シード | **実装済み**（2 機構を区別。下記） | 既定は Off。CertifiedAcyclic 経路も既定では無効 |
| 最短手数探索（KH 式） | **実装済み・実測あり** | z206 について厳密 49 手（公称 43 手）を Phase S が報告（独立検証中。本書では確定値として扱わない）。ただし小問題では legacy より遅い回帰あり |

---

## 1. ProofDag

| 項目 | 内容 |
|---|---|
| 実体 | `src/proof.rs`：`ProofId(pub u32)`、`ProofDagNode::{Mated, Attack{mv, child}, Defend{replies}}`、アリーナ `ProofDag{nodes: Vec, root}`（`MATED_ID = ProofId(0)` を全 DAG で共有）。構築は `ProofDag::from_proof`、`build_proof_dag_for_with_control`、df-pn アリーナからの直接抽出 `extract_arena_proof_dag`（`src/dfpn.rs`、`keep_proofs` 既定 ON）。再利用は `src/proofpieces.rs` の `ProofPieces::{insert_dag_controlled, lookup_dag_controlled}`（キー `BoardRoleKey`／`Arc<ProofDag>` 共有） |
| 成熟度 | 実装済み。`tests/proof_tests.rs` 16 件、`tests/proofpieces_tests.rs` 13 件。PR #6 で main 入り、Phase S の `ExactMinimal` 判定の土台として本番経路で使用されている |
| 前提条件・安全性 | 証明側（詰み）の証明書のみを扱い、**履歴依存の主張を一切含まない**。葉は実局面の詰みであり、検証器 `check_proof_dag_for_controlled` が手を実盤面で再生して検証する：循環・範囲外 ID・違法手・応手漏れ・重複応手を拒否し、終端で `turn == attacker.opp()` かつ王手かつ合法手なしを確認。`verify_proof_dag_covering` が全応手被覆と最大手数（上限）を返す。検証は `(ProofId, ExactBoardKey)` でメモ化され、合流ノードを安全に共有できる（検証対象の性質がキーの純関数だから）。ハッシュは digest のみで、同一性は全フィールド完全一致で判定（hash-only identity の禁止を遵守） |
| 計算量・実測 | 計算量の明示記述はコード・文書になし（以下はコード構造からの推定：検証は到達可能な (ノード, 正確局面) ペア数に比例）。実測（Phase C-1 smoke、Config F）：z010 cold 2,928→2,316 ms、warm 2,932→1,819 ms、RSS 29.7→12.1 MB。z206 ルート DAG は 2,445 ノード／121 KB、抽出 0.77 ms、検証 52.38 ms |
| 未解決問題 | DAG の GC・保持メモリ管理は未実装（Phase F-2）。抽出の深さ上限 400。未検証の証明を旧 `ProofPieces::insert*` に渡す経路の硬化は Phase C-2 扱い。**反証側の対応物（DisproofDag）は存在しない** |
| Muse 側との接続点 | **補完関係が最も明確**。ProofDag は「文脈フリーな証明側証明書」、Muse の Req antichain は「祖先仮定付きの反証側証明書」。`check_dag_strict_ctl` のメモ化パターン（キーの純関数性）は、Req が「文脈を値へ押し込む」ことで反証側でもメモ化を可能にする設計（Muse 側 PROOFDAG_COMPARISON の結論）と正確に対応する。統合 H1 の具体形は、ProofDag のアリーナ／検証器パターンを流用した DisproofDag＋Req 認証 |

## 2. Phase S（総体）

| 項目 | 内容 |
|---|---|
| 実体 | `src/shortest.rs` 全体＋`src/dfpn.rs` の `refine_mate` 差し替え。仕様は `docs/phase_s_spec.md`。従来の無誘導 AND/OR 再探索（`Solver::solve` の反復深化）を、KH（KomoringHeights v1.1.0+）式の深さ制限付き df-pn+ に置換したもの |
| 成熟度 | 実装済み・main マージ済み（PR #10）。敵対的レビューの指摘項目 1〜6（反証シード監査、単一攻方バインド、検証済み注入、root GHI とグラフ同一性、z076 回帰の明記、okamura 推定比較）に全て対応した上でマージ |
| 前提条件・安全性 | `ExactMinimal` の返却条件は spec §4 で固定：(1) 抽出 DAG が独立検証器を通る、(2) covering 検証で最大手数＝L*、(3) PV が検証を通る、(4) L*＝1 か、`rem = L*−2` の制限付き探索が `rep_ancestor == None` で dn＝0。いずれか欠ければ `Incomplete` に落ち、最小性を主張しない。呼び出し側の `initial_proof` は盲信せず、検証に落ちれば破棄して素で探索する |
| 計算量・実測 | 実測のみ（漸近評価の記述なし）。z206：legacy は 90 秒／300 秒でタイムアウト、Phase S guided は **116.7 秒で厳密最短 49 手を報告**（frontier-witness 有効時は 80.6 秒。いずれも独立検証中）。z010：最短化 1,828→759 ms（2.41 倍）。z076：legacy 281 ms に対し guided 345 ms と**小問題では回帰**（下記） |
| 未解決問題 | (a) z076 級の小問題で `SharedBounds` 索引＋`BoundedDfpn` 起動の固定費が legacy を上回る（warm で 1.87 倍遅い。実測で明記済み）。(b) `okamura-2004`（59 手級）では推定 `estimate()` が時間の 99% 超を占め詰み発見自体が前進しない（Phase S の対象外、次の推定研究の課題）。(c) 本番アリーナの RSS ベース `MemoryBudget` 強制は未実装（Phase F-2） |
| Muse 側との接続点 | Phase S は Muse の PR #8（C5：stale フラグ崩壊）を設計制約として取り込んでいる：初期 df-pn の `(!history_dependent && dn == 0)` と `dom` を `SharedBounds` へ**一切シードしない**のが既定動作。これは Muse 側の知見が他エージェント実装の安全性を変えた実例であり、統合研究では「Muse の反例 → AGY の設計制約」の流れが既に一度成立している |

## 3. SharedBounds / GraphSharedBounds

| 項目 | 内容 |
|---|---|
| 実体 | `src/shortest.rs`：`SharedBounds{attacker: Color, entries: HashMap<ExactBoardKey, BoundEntry{disproven_len, proven_len}>, dom: HashMap<u64, Vec<BoundedDomEntry>>, proofs: HashMap<ExactBoardKey, IndexedProof>, use_dominance}`。区間不変条件 `disproven_len < proven_len` を全更新で維持（`record_disproof` は `proven_len <= dlen` の更新を拒否、`record_proven` は逆も拒否）。グラフ版は同ファイル `pub mod graph_model` の `GraphSharedBounds`（`GraphIdentity{kinds, children, mate_leaf}` でグラフ構造そのものにバインド） |
| 成熟度 | 実装済み・テスト有。`tests/shortest_tests.rs` に単一攻方バインド、偽の反証注入の拒否、異グラフ汚染の拒否、不正グラフ／範囲外 root の拒否の各テスト |
| 前提条件・安全性（安全条件の定式化として読める部分） | (1) **単一攻方バインド**：`SharedBounds::new(attacker, use_dominance)` で攻方色を固定し、他色の照会には未知区間を返す。(2) **有限／無制限の分離**：有限の `disproven_len = k` は「k 手以内に詰まない」だけを意味し、無制限の NoMate と混同しない。有限反証を無制限 df-pn 状態へ輸出しない。(3) **未検証注入の禁止**：`record_disproof` 等は非公開。外部は `record_verified_disproof` のみで、これは隔離した `BoundedDfpn` で実際に検証し、`rep_deps.is_empty()` の反証だけを記録する。UNBOUNDED の記録は「攻方手番で王手手がゼロ」の局面に限る。(4) **優越（手駒単調性）**：`final_range`／`disproven_bound` の dom 参照は、同一盤面・同一手番で「自手駒 ≦ 記録側かつ相手手駒 ≧ 記録側」のときだけ下限を引き上げる（AGENTS.md Theorem 2 の有限手数版）。dom リストは盤面あたり 16 件で頭打ち（それ以上は捨てる＝完全性の損失のみで健全性は保たれる設計）。(5) **グラフ同一性**：`GraphSharedBounds::for_graph` はグラフ構造の完全コピーを保持し、`matches_graph` が崩れたテーブルは使わない。公開 API は `graph_shape_ok` と root 範囲を検証し、不正入力では panic せず Unknown を返す |
| 計算量・実測 | 区間照会は正確キー 1 回＋dom リスト走査（最大 16 件）。実測は Phase S 全体の数値に内包され、SharedBounds 単体の分離計測はない（未分離と明記） |
| 未解決問題 | 安全条件はコードと spec に散在し、**定理の形での定式化はない**（H2 の対象そのもの）。dom の 16 件キャップによる完全性損失は未計測。proven 側の優越伝播は `record_proven` が正確キーのみで、dom 伝播は反証方向だけ（非対称。これは Theorem 2 の方向性と整合するが、明示的な証明記述はない） |
| Muse 側との接続点 | **単調再利用という同じ骨格**。手駒格子の単調性（Theorem 2 の有限版）と、C11 理論 T1（署名包含の単調性：受理された導出はスーパーセット署名でも受理される）は「条件が緩む方向への再利用は安全」という同型の主張。Muse 側 Lean 形式化（Layer 1：`valid_mono`、`accept_mono`、`req_sound`／`req_complete`）の証明パターンは、SharedBounds の区間＋優越の安全性を定理化する際の雛形になる。逆に SharedBounds の「有限／無制限の分離」は、C11 の「手数制限付き受理」を定式化する際の既存の言語になる |

## 4. Bounded df-pn+

| 項目 | 内容 |
|---|---|
| 実体 | `src/shortest.rs` の `BoundedDfpn`（将棋版）と `graph_model::GraphBoundedDfpn`（抽象グラフ版）の二重実装。ノード `BNode{board, key, rem: MateLen, pn, dn, proven_len, disproven_len, rep_deps, leaf_proof}`、アリーナ索引は `(ExactBoardKey, MateLen)`。推定は `bounded_estimate`（深さ 3、予算 1,200、`EST_CLAMP` で飽和）。子共有時の Zobrist 衝突対策として実盤面完全一致を確認し、不一致なら非共有ノードを新規割当 |
| 成熟度 | 実装済み・テスト有。将棋版とグラフ版が同じ設計で、グラフ版が Muse の参照ソルバーと大量差分検証されている（§6 参照） |
| 前提条件・安全性 | 核は **`rep_deps`（反証の経路依存 provenance）**：`rep_deps: Vec<(深さ, ExactBoardKey)>` は、その反証が依存する経路上の祖先の集合。空でない反証は (a) 現在の経路と `rep_deps_match_path` で照合できた場合だけ共有再利用し、不一致なら非共有ノードへ切り離す（`ghi_repairs` で計数）、(b) **`SharedBounds` へは永続化しない**（永続化は `rep_deps.is_empty()` の反証のみ）。root（深さ 0）では `rep_deps` は構造的に空であることを `debug_assert` と実行時ガードの両方で確認し、空でなければ `ExactMinimal` を返さず `Incomplete`／`ghi_aborts` に落とす。推定側も、予算打ち切りの不完全な推定ループが dn＝0 を捏造しないようガードされている（spec §5-1 (d)） |
| 計算量・実測 | 漸近評価の記述なし。アリーナ上限 `DEFAULT_ARENA_CAP = 2,000,000` ノードで `MemoryBudget` 停止（ただしこれはノード数上限であり、RSS ベースの実メモリ強制ではない）。実測は Phase S の数値に内包 |
| 未解決問題 | `rep_deps_match_path` は**深さ位置まで含めた完全一致**を要求する保守的な照合で、同じ祖先集合が異なる深さ配置で現れる場合の再利用はできない（完全性の損失方向）。推定コストが支配的な局面（okamura 型）では BoundedDfpn 自体が前進しない |
| Muse 側との接続点 | **統合で最も有望な接合部**。`rep_deps` は Muse の Req antichain／SCC 署名と同一概念の本番実装であり、表現だけが違う：AGY は「依存祖先の明示リスト＋経路との完全一致」、Muse は「最小の必要祖先集合の antichain＋包含による受理（T1/T2）」。H3（手数制限付き不詰証明への Req 包含適用）は、`rep_deps_match_path` の完全一致を「Req ⊆ 現在の署名」という包含受理へ緩和する問題として、そのまま実装可能な形で定式化できる。逆方向では、AGY の「永続化は依存ゼロのみ」という単純で強い規律は、C11 で発見された incl_dec の完全性低下（リンクされた部分木の葉が認証側の署名と合わない問題）への実務的な回答候補になる |

## 5. CertifiedAcyclic

| 項目 | 内容 |
|---|---|
| 実体 | `src/dfpn.rs` の `DfpnSolver::certify_acyclic_unbounded_disproofs(&self, ctl) -> Result<Vec<usize>, StopReason>`。初期 df-pn アリーナ上の最小不動点（LFP）認証器 |
| 成熟度 | 実装済み・テスト有（`src/dfpn.rs` 内ユニットテスト群：正例／未展開分岐／手の欠落／誤った子／AND 衝突／循環のみ、の各負例と、Control の Cancelled／Deadline／NodeBudget／MemoryBudget の各停止）。ただし**性能上の実利は未検証**（下記） |
| 前提条件・安全性（対象範囲が重要） | 認証対象は**無制限の反証のみ**で、根拠は履歴情報への全面的な不依存にある：`history_dependent` フラグ、`index`、`tt`、`dom`、`estimate()` を一切使わない。基底集合 C0 は「役割整合（攻方ノードであることと手番が一致）＋ dn＝0 ＋ 合法王手手がゼロ」の終端のみ。伝播は実手を遅延検証する：AND ノードは実回避手で到達する認証済みの子が 1 つあれば認証、OR ノードは全ての合法王手手に認証済みの子が対応すれば認証。遷移は `parent.board.apply(mv) == child.board` で照合。したがって認証された集合は well-founded な導出を持ち、経路非依存な真の反証になる（循環だけの構造は基底に到達しないので永遠に認証されない＝名称の由来）。予算は専用 `seed_ctl`（既定 `(visit_budget/4).min(50_000)`）で隔離され、NodeBudget／MemoryBudget 停止はシード 0 件として処理し最短化本体を止めない。Cancelled／Deadline だけが全体を Unknown にする |
| 計算量・実測 | LFP は逆辺リスト＋キューで線形時間の構造（コードからの読み取り。明示記述なし）。**実測上の寄与はゼロ**：seed アブレーション（z076／z010／z206、off vs certified）で `seeded_disproofs = 0`、時間差も誤差範囲（z206 frontier 版 81,570 ms vs 81,779 ms）。正例シーディングが起きるのはテスト内の構成局面のみで、実問題コーパスでは発火していない |
| 未解決問題 | (a) 実問題で発火しない理由の切り分けが未実施（基底条件が厳しすぎるのか、初期アリーナに該当構造が無いのか不明）。(b) 認証範囲は well-founded な反証に限られ、循環を含む正しい反証は対象外。これは Muse 側が SCC／Req で扱ってきた領域と正確に相補的 |
| Muse 側との接続点 | **相補性が最も高い**。Muse の `dag_certify`／Certified も「再利用前に導出を認証する LFP 型認証器」であり、対象が抽象グラフの SCC 変化への耐性だったのに対し、AGY の認証器は本番将棋アリーナ上で動く代わりに循環を扱えない。H1 の研究課題は、この認証器の基底と伝播に Req（祖先仮定）を導入し、認証結果を「無条件の反証」から「仮定集合付きの反証」へ一般化できるか、に帰着する |

## 6. 反証シード（disproof seeds）

混同しやすい 2 機構を区別する。どちらも実装済み。

| 機構 | 実体 | 安全性の根拠 | 既定 |
|---|---|---|---|
| (a) 探索中のライブ登録 | `BoundedDfpn` が探索中に得た反証を `SharedBounds::record_disproof` へ即時登録し、後続の反復・兄弟探索で再利用 | 登録は `rep_deps.is_empty()` の反証のみ。経路依存の反証はその場の探索内だけで使い、テーブルには残さない | 常時有効（Phase S の一部） |
| (b) 初期 df-pn からの事前シード | `DisproofSeedPolicy::{Off, CertifiedAcyclic}`（`src/dfpn.rs::refine_mate`）。CertifiedAcyclic のときだけ §5 の認証器を通ったノードを `record_certified_unbounded_disproof` で SharedBounds へ投入 | 認証器が履歴情報に一切依存しないこと。旧方式（`!history_dependent && dn == 0` と `dom` の素朴なシード）は C5 型の FalseNoMate 崩壊を再現したため**削除済み**（負の実績として記録あり） | **Off** |

実測：(b) のアブレーションは §5 の通り寄与ゼロ（seeded 0 件）。(a) の寄与は `min_disproof_hits` として計測され、z206 guided で 4,279 件（default）／3,033 件（seed アブレーション実行時）と大きく、Phase S の高速化の主因の 1 つはこの反証再利用である。

Muse 側との接続点：(b) の設計史そのものが接続点。素朴シードの危険性は Muse の C5（StaleStopgap ≡ Unsafe）で予測され、AGY 側が再現して削除した。統合研究では「シードしてよい反証の条件」を、Muse 側の T2（再利用の必要十分条件、保存された導出族に対して）が与える候補になる。

## 7. 最短手数探索（depth-bounded df-pn+ / KH 式）

| 項目 | 内容 |
|---|---|
| 実体 | `minimize_strict_mate_with_bounds`（`src/shortest.rs`）。KH 式のトップダウン短縮ループ：検証済み上限 ub から始め、詰みが見つかるたびに `rem = best − 2`（攻方詰みは奇数手で終わるため 2 手ずつ）で再挑戦し、`rem = best − 2` が経路非依存に反証された時点で `ExactMinimal` を確定する。`MateLen`（len+1 符号化、UNBOUNDED は引き算の不動点）が KH の `FinalRange` 区間 `[disproven_len, proven_len]` を運ぶ。方針は `MinimizationPolicy::{ProofDagGuided（既定）, KhBoundedDfpn, LegacyAndOr}` で切替可能（アブレーション用に legacy も残置） |
| 成熟度 | 実装済み・main マージ済み。`tests/shortest_tests.rs` 15 件：oracle との差分一致、ProofDag 外の短い手順を剪定しないこと、GHI の有限／無制限分離と循環健全性、改竄された初期証明の拒否、予算・期限・取消時の Incomplete 化、モード遷移、グラフモデルの大量差分（**3,847 グラフ／19,235 クエリ、FalseMate／FalseNoMate とも 0、`ghi_repairs` 合計 16,850**） |
| 前提条件・安全性 | ProofDagGuided の誘導は 2 つだけ：(1) 索引された部分 DAG の `exact_plies <= rem` なら即証明として使う（その部分証明自体が検証済みのもの）、(2) `attack_move` を着手順の先頭に置く。**他の合法王手手は一切剪定しない**ので、初期証明の外にある短い手順を見落とさない。初期証明が改竄・被覆のみの場合は検証で落として誘導なしで探索する |
| 計算量・実測 | z206：**厳密最短 49 手を報告**（公称は無駄合抜きの 43 手。49／43 とも独立検証中につき本書では確定値として扱わない。導出された 43 手手順は作意と 42/43 手一致、相違は 11 手目の非一意な飛車捨て成り込みのみ）。所要 116.7 秒（default）／80.6 秒（frontier-witness）。KH 単独（誘導なし）は default では 118 秒タイムアウト、frontier では 105.9 秒で同じ結論。z010 は 2.41 倍高速化。z076 は小問題回帰あり（§2） |
| 未解決問題 | (a) 公称（無駄合抜き）最短の確定は Phase S の範囲外で、`filter_pv` 後の公称手順の提示に留まる。「厳密 49」と「公称 43」の二層の確定を 1 つの手続きで出す枠組みは未整備。(b) 59 手級（okamura-2004）では最短化以前に詰み発見が推定コストで止まる。(c) `SharedBounds` の proven 側に手駒優越を使わない非対称性が、長い問題で効くかは未計測 |
| Muse 側との接続点 | H3 の評価対象そのもの：z206 の「41 手以内は詰まない」側の証明がこのループの `rem = 47, 45, …` の反証反復であり、ここに Req 包含（T1）を入れると反証の再利用範囲が広がる可能性がある。逆に Muse 側の知見（包含再利用は認証失敗時に完全性を落とす、C11 の 3 反例）は、このループの反証再利用を広げる際の必須の回帰テストになる |

---

## 統合で最も有望な接続点トップ 3（要約）

1. **`rep_deps` ↔ Req 包含（C11 理論 T1/T2）**：AGY の本番実装は依存祖先の完全一致照合、Muse の理論は包含による受理の十分条件（T1）と必要十分条件（T2、保存導出族に対して）を与える。完全一致を包含受理へ緩和する H3 は、定理の適用先が既に本番コードに存在する唯一の仮説。
2. **`graph_model::GraphSharedBounds` を共通実験基盤にする**：AGY が既に Bounded df-pn+ を Muse の抽象グラフへ移植し、参照ソルバーと 19,235 クエリで差分検証済み。Phase 3 の同一条件比較（AGY 単独／Muse 単独／統合）は、この基盤の上でだけ追加実装なしに始められる。
3. **CertifiedAcyclic ↔ dag_certify／Req 認証**：本番アリーナで動くが循環を扱えない認証器と、循環を扱えるが抽象グラフに留まる認証器の相補関係。認証結果を「無条件の反証」から「Req 付き反証」へ一般化する H1 は、この 2 つの認証器の統合として定式化できる。あわせて CertifiedAcyclic が実問題で発火しない（seeded 0 件）理由の切り分けは、統合前に済ませるべき小さな検証課題である。

## 調査上の注意

- 「文書にあるがコードにない」ものとして確認したもの：本番 RSS ベースの `MemoryBudget` 強制（spec 自身が Phase F-2 として未実装と明記）、ProofDag の GC、永続的な `DisproofPieces`（Phase C-2／E-3 の将来項目のまま）。
- 本書の計算量に関する記述は、明示がない限りコード構造からの読み取りであり、著者らの主張ではない。その箇所にはその旨を書いた。
- Phase S の数値は全て同梱 CSV（`git_dirty=0`、Config F）からの引用で、今回の調査で再実行はしていない（再実行は Phase 3 の同一条件比較で行うべきもの）。
