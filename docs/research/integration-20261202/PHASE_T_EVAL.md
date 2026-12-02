# Phase T 評価：推定方式の公平比較と TT エンジン健全性レビュー

- 作成: 2026-12-02、Phase T 評価担当
- 対象: 従来の深い推定（Legacy）／Codex適応型推定（PR #11）／推定なし／Phase T静的推定（PR #12）
- 作業場: `~/workspace/shogi/phase-t-eval/rt`（新規 clone。他エージェントのツリーは変更なし）

## 1. 公平比較の設計（計測前に固定）

- 同一マシン（本VM、共有1.5 CPU）、release ビルド、各実行は別プロセス cold start、1回計測。
- 共通条件: 期限60秒、訪問予算 100,000,000、ProofOnly モード（詰み発見＋証明取得で打ち切り、最短化フェーズは分離して除外）。
  - 理由: PR #11 のベース（5cb8e4e）には Phase S がなく、Full モードでは最短化の実装差が混ざるため。最短確定時間は proven_bound の到達値として記録し、Full の最短化時間そのものは Phase S の既存実測（別途引用）に委ねる。
- 問題: z076（3手）／z010（19手）／z147（7手・合駒連鎖）／z206（公称43手）。
- 構成:
  - Phase T ブランチ（0ec5ff7）: legacy / none（est_budget=0）/ static / static+delayed / adaptive+delayed / TT（tt_engine+static+delayed, 256MB）
  - Codex ブランチ（7d79d39, PR #11）: legacy（feature無効ビルド）/ none / adaptive_probes（frontier+probe_cache+幅比例配分）/ probe_cache_only（z147・z206のみ）
- 因子分離: 静的推定の有無（static vs none）× 遅延合駒の有無（static vs static_delay）を Phase T ブランチ内で分離した。
- 限界（先に明記）: (1) 2ブランチはベースが異なる（PR #11 は Phase S 以前の 5cb8e4e 系、Phase T は現 main 系＋Stage 4 の高速化を含む）。したがってブランチをまたぐ絶対時間の比較は参考値で、主証拠は各ブランチ内の比率である。(2) 本VMは Phase T 記録の計測機より約10倍遅い（static_delay の z206 が 6.28秒 vs 記録0.55秒）。並行ジョブの競合もあり、絶対値ではなく比率と判定で読むこと。(3) 各1回計測で分散は未評価。

## 2. 実測結果（ProofOnly、60秒期限）

### 2.1 Phase T ブランチ

| 構成 | z076 | z010 | z147 | z206 | 推定時間率 |
|---|---|---|---|---|---|
| legacy（深い推定） | mate 594ms | mate 1,098ms | **unknown 60s** | **unknown 60s** | 94〜99% |
| none（推定なし） | mate 402ms | mate 111ms | unknown 30.6s（arena上限） | mate 16,695ms | 0〜1% |
| static | mate 124ms | mate 87ms | unknown 34.8s（arena上限） | mate 10,124ms | 0% |
| static+delayed | mate 8ms | mate 12ms | **mate 18,607ms** | **mate 6,282ms** | 0% |
| adaptive+delayed | mate 8ms | mate 72ms | mate 17,484ms | mate 7,412ms | 0% |
| TT（static+delayed） | mate 494ms | mate 588ms | mate 21,629ms | mate 16,501ms | （別経路） |

- z206 の proven_bound: none=63、static=55、static/adaptive+delayed=51、**TT=49（厳密最短に一致）**。ProofOnly でも TT は49手の証明上限を返した。
- z147 は static 単独では解けず、**遅延合駒が決定的因子**（static 34.8s unknown → static+delayed 18.6s mate）。推定方式の差ではない。
- adaptive+delayed は static+delayed と visits が完全一致（z147・z206 とも 749,359／146,201）。時間差（17.5 vs 18.6秒、7.4 vs 6.3秒）は計測ノイズの範囲で、適応の腕はこの問題群でも発動していない（全問で初期持駒合計>=8 のため Static に倒れる、という Phase T 文書の記述と整合）。
- TT は全問解けたが本ブランチ内では static+delayed より遅い（z206 16.5 vs 6.3秒、小問題では 494/588ms vs 8/12ms と初期化・TT経路の固定費が支配的）。TT の価値は速度ではなくメモリ上限のある長時間実行（okamura で 163.5MB 持続の記録）にある、という位置づけが本計測でも裏付けられた。

### 2.2 Codex ブランチ（PR #11）

| 構成 | z076 | z010 | z147 | z206 | 推定時間率 |
|---|---|---|---|---|---|
| legacy | mate 1,209ms | mate 3,601ms | unknown 60s | unknown 60s | 94〜99.7% |
| none | mate 387ms | mate 209ms | unknown 42.8s | **mate 24,682ms** | 0〜1% |
| adaptive_probes | mate 397ms | mate 2,281ms | unknown 60s | **unknown 60s** | 96〜100.8% |
| probe_cache_only | — | — | unknown 60s | unknown 60s | 98.6% |

- **最重要の結果**: adaptive_probes は z206 を60秒で解けなかったのに対し、同じブランチの「推定なし」が 24.7秒で解いた。適応配分は推定ノード数を減らすが、推定時間率が依然 96〜100% で律速の構造が変わっていない。
- 本人が挙げた報告値「Codex適応 42.6秒」は本条件（ProofOnly・本VM）では再現しなかった。報告値は Full モード・別マシン・frontier 併用の発見時間であり、条件が違えば結論が変わる好例である。鵜呑みにしなかったのは正しかった。
- probe_cache 単体も z147／z206 とも unknown で、著者記録の「キャッシュ単体は逆効果になりうる」と整合する。

### 2.3 本人の報告値との照合

| 報告値（異条件） | 本計測（ProofOnly・本VM） | 判定 |
|---|---|---|
| 深い推定 z206 47.7秒 | legacy 両ブランチとも60秒 unknown | 方向は一致（発見すら届かない） |
| Codex適応 42.6秒 | adaptive_probes 60秒 unknown | **再現せず** |
| Phase T推定なし 3.15秒 | none: Phase T系 16.7秒／Codex系 24.7秒（mate） | 順序は一致、絶対値はマシン差 |
| Phase T静的+遅延 0.55秒 | static+delayed 6.28秒（mate） | 最速構成であることは再現 |

## 3. TT エンジンの独立健全性レビュー（敵対的レビュー、精読ベース）

レビュアーは新規文脈の独立サブエージェント。ただしレビュアー側で実行（cargo test・ハーネス）が遮断されたため、**本レビューは精読のみで、再現ケースは0件試行**である。「破れなかった」は精読範囲の所見であり、実行による裏付けは未了として扱うこと。

### 3.1 最も重い指摘（2件）

1. **NoMate が無検証で利用者向け判定になる。** `DfpnSolver::solve_inner_tt` は Mate の場合に限り抽出→DAG検証→PV検証を通すが、NoMate は `TtVerdict::NoMate` をそのまま返す。反証方向の持駒優越は Theorem 2 の Caveat（GHI応急策下では条件付き健全性）を抱える経路であり、検証の安全網がない分、Mate 側より危険な面である。
2. **`TtSolver` 単体 API の Mate は証明木なしの証明方向優越転用を含む。** 旧エンジンの方針（証明方向の優越は検証付き ProofPieces 経由でのみ転用）と異なり、TT は pn=0 エントリだけで Mate を返す。DfpnSolver 経由では後段の DAG 検証で救済されるが、直接の消費者は無検証の Mate を受け取る。公開 API 境界としての穴。

### 3.2 その他の所見

- `reprove_blocked` 修正（TT参照より前に循環排除を判定）は精読で確認でき、周辺の反証 store 抑制も整合していた。ただし**再証明中の証明方向 store は抑制されておらず**、非対称が残る（最終 DAG は構造検証されるため FalseMate には直結しないが、抽出の完全性・再現性の観点で要実行確認）。
- 履歴依存性: 千日手リーフは hd=true で作られ、反証の TT store は経路非依存な3経路のみ、という設計は精読で一貫していた。ただし `TtEntry` に履歴依存フラグがなく、経路非依存性は「store 時点の不変条件」であって記録ではない。閾値超過で保存される Exact（非終端）エントリは千日手リーフを含む集計値を別経路で再利用しうる（終端判定は直接作らないことを確認）。GHI モデル反例型を将棋レイヤ＋TT 経由で試す作業は未実施。
- 境界またぎ: TT に深さ・残り手数の概念はなく、手数制限付き探索（Phase S）とは別実装のため、現状では対象機構が存在しない。将来 `TtTable` を bounded 探索と共用すると構造的に不健全になるため、共用禁止を型かコメントで固定すべき。
- 追い出し: キーは128ビット完全比較＋hand bound で、混線経路は衝突以外に見つからなかった。世代管理は実質デッドコード（clear が全消去も行うため）。未検証ケースとして「小容量 TT での NoMate 判定の oracle 照合」が残る。

### 3.3 レビューの限界と残作業

実行が許可される環境での優先攻撃順はレビュアー提示の通り：(i) 既存 tt_dfpn_tests＋dominance_tests の実行、(ii) 小容量 TT での NoMate 系の oracle 照合、(iii) GHI 反例型の将棋レイヤ構成と TT 照合、(iv) 再証明中の pn=0 store の計装テスト。本評価では (i) の一部として、Phase T ブランチの通常テストが通ることは別途確認していない（bench ビルドと実行のみ）。統合前に (i)(ii) は必須。

## 4. 結論

1. **適応型推定の複雑さは、現時点では不要（N2 は着手見送りが妥当）。** 根拠は3つ。(a) Phase T の Adaptive は全問題で Static と visits が完全一致し、適応の腕が発動していない。(b) Codex の適応配分（PR #11）は、同じブランチの「推定なし」に z206 で敗れた（60秒 unknown vs 24.7秒 mate）。(c) 律速は推定の「賢さ」ではなく推定の「重さ」そのもので、推定時間率 94〜100% の構造を適応配分は変えられなかった。
2. **静的推定で十分な範囲**: 初期持駒が多い通常の詰将棋コーパス（今回の4問を含む）では、Static＋遅延合駒が最速構成であり、適応を足す利益は計測できなかった。静的で不十分なのは (a) 合駒連鎖が支配的な局面での分岐制御（これは推定ではなく遅延合駒の担当）、(b) 低持駒局面での Static の汎化（未検証のまま残る）、(c) okamura 級のメモリ・スループット問題（TT の担当）。
3. **Phase T 構成を統合の既定候補にする条件**:
   - 推定層: Static＋遅延合駒を既定候補にしてよい（本計測で最速・全問 DAG 検証付きの記録と整合）。ただし低持駒コーパスでの Static 汎化検証を1回行うこと。
   - TT 層: 既定化はまだ不可。条件は (i) NoMate 側にも検証の安全網を設けるか、TtSolver 単体 API を内部限定にすること、(ii) §3.3 の実行攻撃 (i)(ii) を独立に実施して誤判定ゼロを確認すること、(iii) TtTable と bounded 探索の共用禁止を明記すること。
   - Adaptive（Phase T／Codex 双方）: 「低持駒など Static が使えない局面で、深い推定の律速を部分的にでも緩和する」という限定用途でのみ再評価する。N2（認証コスト込みの適応制御）は、Phase T で推定コストが消えた後の世界では前提が変わるため、着手するなら「推定＋認証の総コスト」を対象に再設計してからにすべきである。
4. 副次的な確認: 「推定をやめる」だけでも z206 は解ける（両ブランチ）。深い推定は現行コーパスでは純粋な負債であり、Legacy を既定に残す理由は後方互換以外に計測上の根拠がない。

生データ: `~/workspace/shogi/phase-t-eval/results.tsv`（38実行分）
