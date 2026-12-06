# REQ-008 Phase 2 設計書：決定器3段カスケードと Phase 1 永続 Solver 独立監査

- 作成日: 2026-12-07
- 対象ブランチ: `feat/req008-z086-causal-phase1`（基準コミット `792330e`）
- 重点研究・回帰対象: `z086`（若島正作・平成5年9月号『詰将棋パラダイス』・双玉・作意15手詰）

---

## 1. Phase 1 永続 Solver 共有の独立監査（Soundness Audit）

`verify_sakui` 内で単一の `Solver` インスタンスを代替手横断で再利用する際、既存キャッシュをそのまま永続化するだけでは健全性が保証されない。以下5観点について監査し、実装レベルで修正・固定した。

### 1.1 キャッシュキーの完全性
- **監査結果（既存実装の欠陥）**: 従来の `mate_memo` / `fail_memo` / `futile_cache` は 64-bit Zobrist ハッシュ `u64` のみをキーとしていた。単一クエリ内でも理論上ハッシュ衝突リスクがあり、多数代替手を跨ぐ永続化では衝突確率が増大し、誤詰み・誤不詰を引き起こす恐れがある。
- **対策**: すべてのキャッシュキーを `(ExactBoardKey, ...)` へ格上げ（盤面 81 升・手番・先後持駒を完全比較する `ExactBoardKey`）。64-bit 衝突への依存を完全に排除した。

### 1.2 探索履歴依存性（千日手・経路サイクル）
- **監査結果**: `Solver` の `search_attacker` / `search_defender` は `path: &mut Vec<u64>` で現在経路の千日手を検出する。`fail_memo` は `rep_events == rep_before` かつ `undecided_events == undecided_before` の条件でのみ書き込まれるため、千日手・予算超過に依存した不詰はキャッシュされない。一方、`mate_memo` からの PV 再構成（`reconstruct_pv`）では、別クエリで記録された最善応手鎖が現クエリの `path` と衝突する可能性を排除する必要がある。
- **対策**:
  1. `reconstruct_pv` に `path.contains(&cur.key())` チェックを追加し、現経路と衝突する PV 再構成を拒否。
  2. `note_mate` は既登録エントリより短い証明済み `pv.len()` のみを保持するよう強化。
  3. 永続呼び出し後の `Mate` 返却でも既存の独立検証器（`verify_pv_excl` / `verify_defender_pv_excl`）を省略せず維持。

### 1.3 予算管理の独立性
- **監査結果**: 代替手 A の予算超過（`aborted = true`）が代替手 B に漏洩してはならない。また、`fail_memo` に予算超過の未決定結果が混入してはならない。
- **対策**: `solve_persistent` / `solve_defender_persistent` の各呼び出し冒頭で `node_limit`, `nodes`, `aborted`, `rep_events`, `undecided_events` を必ずリセットする。未決定（`aborted` / `undecided_events` 増加）サブツリーは一切キャッシュに書き込まない。

### 1.4 設定依存性
- **監査結果**: `exclude_mudaai`・`futile_guard`・`use_futile_cache`・`attacker`（先手攻め／後手攻め）のいずれかが変化すると、キャッシュされた詰み／不詰・無駄合判定の意味論が変わる。
- **対策**: `cached_attacker: Option<Color>` を保持し、上記 4 設定のいずれかが前回から変化した場合は自動的に `clear_caches()` を実行し、`cache_stats.cache_clears` を記録する。

### 1.5 候補評価順序による影響
- **監査結果**: 代替手 A・B の評価順序を変えても、`ExactBoardKey`・履歴非汚染・予算リセット・設定一致のもとでは、確定結果（`Yes` / `No`）の意味論は不変である（予算境界付近でキャッシュヒットにより `Unknown` が確定へ改善することは単調改善であり、確定結果の反転は起こらない）。
- **検証**: `tests/req008_z086_causal_tests.rs::phase1a_persistent_solver_is_order_independent_on_z086_tail` にて正順・逆順評価の一致を回帰テスト化。

---

## 2. Phase 2 設計：決定器 3 段カスケード

### 2.1 目的と基本原則
`verify_sakui` における各代替手判定（作意手数 $N$ 以内に詰むか否か）を、健全性を一切損なわずに高速化するため、以下の **3 段カスケード** を導入する。

1. **Stage 1（KH / 有界厳密詰み証明器）**: `ShortestEngine`（または既存の有界厳密探索）により、厳密手数 $N$ 以内の詰みを高速に証明する。
2. **Stage 2（SH / Cooperative 無制限不詰証明器）**: `ShRustEngine` / `CooperativeEngine` により、手数無制限での不詰（詰み自体が存在しないこと）を証明する。
3. **Stage 3（既存作意手数決定器）**: 永続 `Solver`（`exclude_mudaai = true`, `futile_guard = true`）により、作意手数 $N$ 以内の詰み／不詰を最終決定する。予算超過時は `Unknown` を維持。

---

### 2.2 各エンジンが証明する述語と変換条件

局面 $s$、攻方 $A$、作意残り手数上限 $N \ge 0$ に対し、求める目標述語を次で定義する：

$$\mathrm{NominalMate}(s, N) \iff \text{局面 } s \text{ は REQ-002 運用定義のもとで公称 } N \text{ 手以内に必至詰みがある}$$

#### 述語一覧

| Stage | エンジン | 出力結果 | 証明する厳密述語 | $\mathrm{NominalMate}(s, N)$ への変換 | 許可／禁止 |
|---|---|---|---|---|---|
| 1 | KH（有界厳密） | `Mate(pv)` with $\|pv\| \le N$ | $\mathrm{StrictMate}(s, N)$（独立検証済み厳密詰み） | $\mathrm{NominalMate}(s, N) = \mathbf{Yes}$ | **許可（健全）** |
| 1 | KH（有界厳密） | `NoMateWithin(N)` | $\neg \mathrm{StrictMate}(s, N)$ | **変換禁止**（Stage 2 へフォールスルー） | **厳禁** |
| 2 | SH / Cooperative | `NoMate`（不詰証明ゲート通過） | $\forall k \in \mathbb{N},\; \neg \mathrm{StrictMate}(s, k)$（無制限不詰） | $\mathrm{NominalMate}(s, N) = \mathbf{No}$ | **許可（下記定理1による）** |
| 2 | SH / Cooperative | `Mate(pv)` with $\mathrm{nominal}(pv) \le N$ | 独立検証済み詰みかつ `filter_pv` 後の作意長 $\le N$ | $\mathrm{NominalMate}(s, N) = \mathbf{Yes}$ | **許可（健全）** |
| 2 | SH / Cooperative | `Mate(pv)` with $\mathrm{nominal}(pv) > N$ | 詰みは存在するが公称 $N$ 手以内かは未確定 | 変換不可（Stage 3 へフォールスルー） | **フォールスルー** |
| 3 | 既存永続 `Solver` | `Mate` / `NoMateWithinDepth` / `Unknown` | $\mathrm{NominalMate}(s, N)$ 直接判定 | そのまま採用（予算超過は `Unknown`） | **最終決定器** |

---

### 2.3 健全性証明（勝敗保存性と禁止変換）

#### 定理 1（無制限厳密不詰 $\implies$ 公称不詰：勝敗保存性）
任意の詰将棋ルール合法局面 $s$ において、玉方に「手数無制限で詰みを逃れる戦略 $\sigma_D$」が存在するならば、任意の $N \ge 0$ に対して $\neg \mathrm{NominalMate}(s, N)$ が成立する。

**証明の概略**:
1. REQ-002 における無駄合除外（`filter_pv` / 運用定義 `exclude_mudaai`）は、**詰み手順の作意手数カウントのみを短縮**する操作であり、詰みでない終端（逃げ・千日手・非王手）を詰みに変換しない。
2. 具体的には、公称詰み証明木 $T$ は必ず有限の厳密深さ $K \ge N$ を持つ合法詰み証明木（すべての葉が厳密詰み `is_mated` または `is_mate_modulo` で有限手展開可能）である。
3. したがって $\mathrm{NominalMate}(s, N) \implies \exists K \ge N,\; \mathrm{StrictMate}(s, K)$ が成立する。
4. 対偶をとると、$\left(\forall K \in \mathbb{N},\; \neg \mathrm{StrictMate}(s, K)\right) \implies \neg \mathrm{NominalMate}(s, N)$。
5. なお、千日手・連続王手の千日手は詰将棋ルール上「攻方負け（不詰）」であり、SH / Cooperative の不詰証明ゲート（`verify_disproof_certificate` + 履歴依存汚染除外）を通過した無制限不詰のみを本定理の前提として採用する。$\square$

#### 定理 2（有界厳密詰み $\implies$ 公称詰み）
厳密手数 $N$ 以内の証明木 $T$ は、任意の無駄合畳み込みによって作意手数が単調非増加（$\mathrm{nominal}(T) \le \mathrm{strict}(T) \le N$）となるため、$\mathrm{StrictMate}(s, N) \implies \mathrm{NominalMate}(s, N)$ が成立する。$\square$

#### 禁止変換（有界厳密不詰 $\not\implies$ 公称不詰）
$$\neg \mathrm{StrictMate}(s, N) \quad \not\Longrightarrow \quad \neg \mathrm{NominalMate}(s, N)$$

**反例（`z086` 14手目）**:
- 14手目（残り公称2手）で玉方が `2e`・`2f`・`2g` に無駄合を打つと、厳密手数は 4 手（合駒＋同香＋3四玉＋3五香打）となり、厳密 2 手以内では不詰（$\neg \mathrm{StrictMate}(s, 2)$）である。
- しかし REQ-002 の無駄合畳み込みにより作意手数は 2 手となり、$\mathrm{NominalMate}(s, 2) = \mathbf{Yes}$ である。
- よって **Stage 1 の `NoMateWithin(N)` を公称不詰へ転用することは厳格に禁止**し、必ず Stage 2 / Stage 3 へ引き継ぐ。

---

### 2.4 双玉局面における持駒優越制約（Exact Constraint）

- `board.king_sq(attacker).is_some()` が真となる双玉局面（`z086` を含む）では、攻方の余分な持駒が王手回避・逆王手回避・打ち歩詰め回避の合法性を非単調に変化させ得るため、**持駒優越（dominance）による共有・一般化は全面禁止し、既存の `exact` 制約を維持する**。
- Stage 1（KH）・Stage 2（SH / Cooperative）・Stage 3（永続 `Solver`）のすべてで以下を不変条件とする：
  - `StrictHandEnvelope` および TT 優越ルックアップは `king_sq(attacker).is_some()` のとき厳密一致（`exact`）へフォールバック（既存監査テスト `audit_p1_attacker_king_forces_exact_envelope` を維持）。
  - 永続 `Solver` は `ExactBoardKey`（完全盤面＋先後持駒一致）のみをキーとするため、双玉局面でも優越による誤共有は構造的に発生しない。

---

### 2.5 カスケード予算配分と `Unknown` 契約

- 各代替手の予算プール `decider_pool` は Stage 1 → Stage 2 → Stage 3 の順で明示的に上限配分する（例：Stage 1 に最大 10%、Stage 2 に最大 25%、残余 65% 以上を Stage 3 の永続 `Solver` へ）。
- Stage 1・Stage 2 が `Unknown`（または Stage 1 が `NoMateWithin(N)`、Stage 2 が `Mate` で作意長 $> N$）の場合は、決定を行わず Stage 3 へフォールスルーする。
- Stage 3 も予算超過した場合は必ず `Verdict::Unknown` を返し、決して `No` へ丸めない。
- 本設計に基づく実装は Phase 2 実装ステップで行い、`z086` 1手目・2手目・4手目・5手目の未決定代替手削減効果と独立検証器照合を定量評価する。
