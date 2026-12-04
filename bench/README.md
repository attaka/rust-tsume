# bench/ — Phase 1-1 計測基盤

df-pn の末端推定（初期証明数推定）の設定を、再現可能な条件で比較する
ための計測基盤。旧来の計測は /tmp 上のハーネスで行われ、ドライバ
喪失により `est_matrix.csv` の計測が中断した（DESIGN.md「推定マトリ
クスの状態」）。本基盤はドライバをリポジトリ内に置き、結果の逐次
保存と中断後の再開を保証する。再計測はすべてここから行うこと。

## 構成

| ファイル | 役割 |
|----------|------|
| `run_matrix.py` | 計測ドライバ（Python 3、標準ライブラリのみ、ストリーミング逐次保存） |
| `summarize.py` | CSV 結果から中央値ベースの Markdown 比較表を生成 |
| `../examples/bench_one.rs` | 1局面専用ランナー。1プロセス＝1（作品, 設定, ポリシー, rep）。環境変数で設定を受け取り、機械可読な1行を解ごとに stdout へ出す |
| `problems_smoke.tsv` | スモーク用作品リスト（z076・z010） |
| `problems_core.tsv` | コア作品リスト（z076・z027・z147・z206・z010） |
| `results/` | 実行結果（CSV）と環境記録（`<結果名>.env.json`） |
| `est_matrix.csv` | 旧計測の参考値（下記の注意を参照） |

作品リストは TSV（`id <TAB> 作意手数 <TAB> SFEN`）。看寿賞の作品は
`~/workspace/kanju-database/works.json` から生成できる。

## 使い方

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release --examples   # bench_one をビルド

python3 bench/run_matrix.py \
  --problems bench/problems_smoke.tsv \
  --configs F,G \
  --out bench/results/smoke.csv \
  --timeout 120 --repeat
```

- `--configs` は方式 A〜G のカンマ区切り（既定は全方式）。
- `--timeout` は解1回あたりの秒数。ランナーには（タイムアウト −
  2秒）のソルバー期限が渡され、通常は kill ではなく Unknown で
  返る。ドライバが kill した場合は `timed_out=1` と
  `verdict=timeout` を記録する。
- `--repeat` を付けると同一プロセスで2回解き、2回目を
  `cache_phase=warm` として記録する（下記「コールド／ウォーム」）。
- `--reps N` を付けると各（作品, 設定）について独立プロセスを `N` 回実行する（`rep=1..N`）。
- `--proof-only` は ProofOnly モード（最短化・無駄合除去なし）。
- `--dominance 0|1`（既定 `1`）で反証方向持駒優越枝刈りの ON/OFF、
  `--visit-budget`（既定 `100000000`）で探索ノード上限を指定できる。
- `--root-rebuild-nodes`（既定 `50000`、`0` でルート再構築無効化）、
  `--root-rebuild-ms`（既定 `none`、ミリ秒整数で壁時計上限）、
  `--keep-proofs 0|1`（既定 `1`、探索中の推定証明 DAG 保持の ON/OFF）、
  `--min-policy guided,kh,legacy`（既定 `guided`、最短化手法：`ProofDagGuided` / `KhBoundedDfpn` / 旧 AND/OR `Solver::solve`）、
  `--policy-label` で比較ラベルを指定できる。
- `bench_one` 単独実行時は `RT_BENCH_SOLVE_MODE=full|proof_only|proof_dag_only`、
  `RT_BENCH_MIN_POLICY=guided|kh|legacy`、`RT_BENCH_PRINT_PV=1`（生 PV と無駄合除去済み PV 出力）を利用できる。

### 再開と来歴管理

- 全行・`env.json` に `git_sha` / `git_dirty`（`bench/results/` 配下の出力ファイルを除いた作業ツリー汚れ状態）/ `runner_sha256`（実行バイナリの SHA-256 先頭16桁）を記録する。
- `Popen` で `stdout` を行単位ストリーミング受信し、`cold` / `warm` の各完了時点で直ちに CSV 追記・`flush`・`os.fsync()` を行う。
- 結果 CSV に既にある
  `(git_sha, git_dirty, runner_sha256, problem, sfen_hash, config, policy, est_depth, est_budget, est_lazy, proof_only, dominance, keep_proofs, visit_budget, timeout_s, mem_limit_mb, root_rebuild_nodes, root_rebuild_ms_cap, cache_phase, rep)`
  の組はスキップされる（`--ignore-sha` 時のみ先頭3要素を無視）。中断・タイムアウト行も含め安全に再開できる。
- `summarize.py` は条件列（`problem, config, policy, proof_only, dominance, keep_proofs, root_rebuild_nodes, root_rebuild_ms_cap, cache_phase`）ごとに集計し、異なる条件の行を混在させない。

## 推定方式 A〜G の定義

現行コードのノブ（`RT_EST_DEPTH` = 推定の深さ〔手数〕、
`RT_EST_BUDGET` = 推定1回のノード予算、`RT_EST_LAZY` = 遅延推定）
の組み合わせだけで定義する。新方式は発明しない。

| 方式 | 深さ | 予算 | 遅延 | 内容 |
|------|------|------|------|------|
| A | 3 | 0 | 切 | 推定なし。予算0では `estimate()` が即座に frontier 値 (1, 1) を返すため、推定コストはゼロで案内もない |
| B | 1 | 300 | 切 | 最も浅い推定 |
| C | 2 | 300 | 切 | 深さ2・小予算 |
| D | 2 | 1200 | 切 | 深さ2・標準予算 |
| E | 3 | 300 | 切 | 深さ3・小予算 |
| F | 3 | 1200 | 切 | **現行既定**（`EST_DEPTH` / `EST_BUDGET` のコンパイル時既定と一致） |
| G | 3 | 1200 | 入 | 遅延推定：子は pn = dn = 1 で生成し、初回訪問時に推定する |

### 旧 est_matrix.csv との関係（重要）

旧 CSV の方式 A〜G の**定義はリポジトリ内に残っておらず喪失した**。
本基盤の定義は再定義であり、旧値との対応は保証しない。参考までに
観測上の整合：旧 A は `est_nodes=0`（推定なし＝本定義の A と整合）、
旧 B の z177 は visits=477,119 / nodes=727,418 で、深さ1・予算300
の独立計測と完全一致する（本定義の B と整合する可能性が高い）。
旧 C〜G については検証手段がなく、旧 CSV の値は参考値としてのみ
保持する。

## 記録される項目と意味

結果 CSV の主な列：

- `git_sha` / `sfen_hash` / `rep`：実行時点の HEAD、SFEN 先頭 SHA-256（12桁）、独立反復番号。`run_id`：実行バッチ（UTC）。
- `est_depth` / `est_budget` / `est_lazy` / `proof_only` / `dominance` / `visit_budget`：設定値そのもの。
- `verdict` / `pvlen_line` / `proven_bound_strict` / `nominal_certified` / `pv_minimal`：判定結果、出力 PV の手順長（Full モードでは無駄合フィルタ後の modulo 計数、ProofOnly 系では厳密計数の witness 手順長。いずれも1手順の長さであり認証されたゲーム値ではない）、冗長手数の認証済み上限である `DfpnSolver::last_proven_upper_bound()`（未知時は `-1`。`pv_minimal=1` のとき全合法手基準のゲーム値そのもの）、作品評価値の両側認証の結果（認証を実施していない計測では常に `uncertified`＝未認証。手順長を作品評価値として記録しない）、厳密最短・無駄合除外確認済みフラグ。
- `proof_ms`：ソルバー内部の証明フェーズ時間（`DfpnSolver::last_proof_ms`）。
- `total_ms` / `post_ms`：`solve()` 呼び出し全体の壁時計と `total_ms − proof_ms`。
- Phase B 内訳列（ms、`DfpnSolver::last_timings()` 由来）：
  - `root_pp_ms`：ルートでの `ProofPieces` 照合＋検証時間
  - `harvest_extract_ms`：`populate_proof_pieces` でのアリーナ部分木抽出時間
  - `harvest_verify_ms`：抽出した証明木の `check_proof_for_controlled`＋`ppt.insert_controlled` 時間
  - `root_rebuild_ms`：ルート木欠落時の `build_proof_for_with_control` 網羅的再構築時間
  - `root_verify_ms`：再構築されたルート証明木の検証＋登録時間
  - `pv_extract_ms`：`extract_pv`＋`verify_pv`＋`proven_upper_bound` 時間
  - `refine_andor_ms`：`refine_mate` 内の `Solver::solve(board, ub)` 最短化再探索時間
  - `mudaai_filter_ms`：`filter_pv_controlled`＋`verify_line_modulo_controlled` 時間
  - `pp_harvested` / `pp_root_rebuilt` / `root_extracted_direct`：収穫件数、フォールバック再構築登録の成否、アリーナ直接 DAG 抽出の成否
  - `proof_dag_nodes` / `proof_dag_bytes` / `est_proofs_stored`：ソルバー証明 DAG と登録済みルート証明 DAG の合計ノード数・推定バイト数・推定保存件数
  - `warm_pp_hit`：`pp_hits > 0 && visits == 0` となるウォーム再利用ヒットの識別フラグ
  - `keep_proofs`：`RT_BENCH_KEEP_PROOFS`（`1` / `0`）
- `wall_s`：ドライバから見たプロセス全体の壁時計（起動・終了処理を含むため `total_ms` より大きい）。
- `est_nodes` / `est_calls` / `est_time_s`：推定が消費したノード数と、`RT_DFPN_PROFILE` からフェーズ順に1対1対応させた呼び出し回数・推定時間（`visits=0` のキャッシュヒット行は空欄）。
- `visits` / `nodes` / `max_depth` / `dom_hits` / `pp_hits`：df-pn 探索量、優越枝刈りヒット数、証明駒キャッシュヒット差分。
- `peak_rss_mb`：ランナープロセスのピーク RSS（Linux は `/proc/self/status` `VmHWM`、macOS は `getrusage(RUSAGE_SELF).ru_maxrss`）。warm 行では同一プロセスの累積ピーク。
- `timeout_s` / `timed_out`：設定タイムアウトと kill の事実。

環境記録 `<結果名>.env.json` には実行ごとに CPU モデル（Linux `/proc/cpuinfo`、macOS `sysctl`）、メモリ量、OS・カーネル・アーキテクチャ、ホスト名、git SHA、方式表、制限設定を追記する。

## コールド／ウォーム

証明駒キャッシュは同一ソルバー（同一プロセス）内でのみ生きる。
したがって分離はプロセス構造で担保する：

- `cold`：新規プロセス・新規ソルバーの初回解。証明駒キャッシュは空。
- `warm`：`--repeat` 時、同一ソルバーの2回目の解。証明駒キャッシュ
  が効いた状態を測る。

バイナリや OS ページキャッシュの暖気はここでは分離対象としない
（全行が新規プロセスのため、そちらは全行ほぼ均一に cold 寄り）。

## 注意：visits=0 / proof_ms=0 はコストゼロではない

証明駒がルートでヒットすると `visits=0`・`proof_ms=0` で即答する
が、これは探索コストがゼロという意味ではない。保存した証明木の
検証（独立チェッカーによる全検証）と、通常モードでは手順の精錬
（最短再探索＋無駄合除去）が別途走り、その時間は `total_ms` /
`post_ms` に現れる。該当行にはドライバが note 列へその旨を自動で
記す。方式比較では proof_ms だけでなく total_ms を見ること。

## Phase B / B-2 計測結果と制約（`z010` 後処理最適化・内部内訳）

### 1. `z010` ルート再構築内部の真因内訳（`phase_b2_rebuild_sweep.csv`, Apple M2）

`legacy_2m`（予算 2,000,000 ノード、時間制限なし）で `root_rebuild_ms = 29,456.13 ms` を費やした際の内訳は、`clone_proof_controlled` ではなく `Builder::build_uncached` 内の盤面生成・SFEN キー操作だった：

- `rebuild_movegen_ms = 27,232.33 ms`（**92.4%**、`checking_moves` / `legal_moves` / `in_check`）
- `rebuild_sfen_ms = 1,817.71 ms`（6.2%、1,779,231 回の `to_sfen()`＋`HashMap` 操作、RSS **317.3 MB**）
- `rebuild_clone_ms = 5.02 ms`（<0.02%、`clone_calls = 69,052`, `clone_nodes = 220,769`）

### 2. 8ポリシー比較（Config F, 独立3反復中央値, `phase_b2_rebuild_sweep.csv`）

| 作品 | ポリシー | `cold total_ms` | `warm total_ms` | `cold rebuild_ms` | `cold rss_mb` | `warm pp_root_rebuilt` |
|---|---|---:|---:|---:|---:|---|
| z010 | `legacy_2m` (2M) | 31,804 | 31,732 | 29,456.13 | 317.3 | 0/3 (失敗) |
| z010 | `disabled` (0) | 2,364 | 2,257 | 0.00 | 11.8 | 0/3 |
| z010 | `nodes_10k` | 2,437 | 2,348 | 83.04 | 12.6 | 0/3 |
| z010 | **`nodes_50k` (既定)** | **2,912** | **2,826** | **551.94** | **17.3** | 0/3 |
| z010 | `nodes_100k` | 3,749 | 3,659 | 1,388.05 | 22.8 | 0/3 |
| z010 | `nodes_500k` | 10,369 | 10,273 | 8,013.64 | 85.6 | 0/3 |
| z010 | `time_50ms` | 2,400 | 2,324 | 50.32 | 12.4 | 0/3 |
| z010 | `time_250ms` | 2,607 | 2,503 | 254.87 | 14.8 | 0/3 |
| z010 | `time_500ms` | 2,861 | 2,785 | 501.39 | 17.1 | 0/3 |
| z076 | `disabled` (0) | 324 | 314 | 0.00 | 3.5 | 0/3 (warm 退行) |
| z076 | `nodes_10k` / `time_50ms` | 371–419 | 362–412 | 52.12–100.35 | 4.0–4.6 | 0/3 (warm 退行) |
| z076 | **`nodes_50k` (既定)** | **528** | **69** | **204.94** | **6.0** | **3/3 (warm 有効)** |
| z076 | `nodes_100k` / `nodes_500k` / `time_250ms` / `time_500ms` / `legacy_2m` | 526–528 | 68–70 | 203.19–204.58 | 6.0–6.1 | **3/3 (warm 有効)** |

`max_ms: Some(500)` を既定にした場合、未最適化デバッグテスト（`proofpieces_tests::proof_pieces_reuse_z076_second_solve_is_free`）では 21,268 ノードの再構築が 500 ms を超えて失敗するため、`DfpnSolver::new()` の既定値は CPU 速度・ビルド種別に非依存で決定的な **`RootRebuildBudget { max_nodes: 50_000, max_ms: None }`** とした。`z076`（必要予算 21,268 ノード）の warm 再利用を保ちつつ、`z010` の所要時間を **31,804 ms → 2,912 ms（`~10.9x` 高速化）**、ピーク RSS を **317.3 MB → 17.3 MB（約 94.5% 削減）** へ改善している。`max_ms` は壁時計制限が必要な呼び出し元・実験向けのオプションとして保持する。

### 3. コア問題群ベースライン（`bench/results/phase_b2_core.csv`, Config F, 60s）

- `z076`: `mate` (3), `total_ms = 538 ms` (`rebuilt = 1`, `6.0 MB`)
- `z010`: `mate` (19), `total_ms = 2,919 ms` (`proof_ms = 500`, `rebuild_ms = 551.69`, `refine_andor_ms = 1,823.49`, `17.3 MB`)
- `z027` / `z147`: `unknown`（58s solver deadline で探索中に打ち切り）
- `z206`: `unknown`（48,150 ms で df-pn 自体は詰み発見・`proven_bound = 53`、`rebuild_ms = 564.61` で 50k ノード予算打ち切り後、`refine_andor_ms = 9,007.44 ms` 中に 58s deadline 到達）
- なお、ピーク RSS（`peak_rss_mb`）と `--mem-limit-mb`（Linux `RLIMIT_AS` のみ）については、warm 行は同一プロセスの累積値であり、macOS ではメモリ上限制御は未実装（Phase F-2 対象）。

## Phase C-1 計測結果（`ProofDag`＋証明保持型 df-pn、`bench/results/phase_c1_smoke.csv`）

PR #5（`research-frontier-witness`）マージ後のクリーン状態（`git_dirty=0`、Config F、独立3反復中央値、120s 制限）における計測結果：

| 作品 | ポリシー | `po` | `kp` | phase | `med_total_ms` | `med_proof_ms` | `med_rebuild_ms` | `dag_nodes` (`KB`) | `med_rss_mb` | `direct_rate` | `warm_hit_rate` |
|---|---|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|
| z076 | `b2_keep0` (前) | 0 | 0 | cold | 476 | 213 | 194.57 | 474 (15.7) | 9.8 | 0/3 | 0/3 |
| z076 | `c1_keep1` (後) | 0 | 1 | cold | **286** | 212 | **0.00** | 457 (15.6) | **3.9** | **3/3** | 0/3 |
| z076 | `c1_keep1` (後) | 0 | 1 | warm | **68** | 0 | 0.00 | 231 (8.3) | 3.9 | 0/3 | **3/3** |
| z076 | `b2_keep0_po` | 1 | 0 | cold | 212 | 212 | 0.00 | 1 (0.0) | 2.7 | 0/3 | 0/3 |
| z076 | `c1_keep1_po` | 1 | 1 | cold | 213 | 213 | 0.00 | 227 (7.4) | 2.9 | 0/3 | 0/3 |
| z010 | `b2_keep0` (前) | 0 | 0 | cold | 2,928 | 498 | 616.72 | 1 (0.0) | 29.7 | 0/3 | 0/3 |
| z010 | `b2_keep0` (前) | 0 | 0 | warm | 2,932 | 498 | 615.45 | 1 (0.0) | 29.8 | 0/3 | 0/3 |
| z010 | `c1_keep1` (後) | 0 | 1 | cold | **2,316** | 498 | **0.00** | 192 (7.2) | **12.1** | **3/3** | 0/3 |
| z010 | `c1_keep1` (後) | 0 | 1 | warm | **1,819** | **0** | 0.00 | 79 (3.6) | 12.2 | 0/3 | **3/3** |
| z010 | `b2_keep0_po` | 1 | 0 | cold | 500 | 500 | 0.00 | 1 (0.0) | 2.9 | 0/3 | 0/3 |
| z010 | `c1_keep1_po` | 1 | 1 | cold | 498 | 498 | 0.00 | 114 (3.6) | 3.2 | 0/3 | 0/3 |

- `z010` では推定部分証明の DAG 保持により、フォールバック網羅再構築（616.72 ms）が完全ゼロ化し、従来不可だった `z010` の warm 証明駒再利用（`proof_ms=0`、`warm_hit_rate=3/3`）も成立した。
- `ProofOnly` での `keep_proofs=1` 追加メモリは `z010` で `114` DAG ノード（`3.6 KB`、ピーク RSS `2.9 → 3.2 MB`）、`z076` で `227` DAG ノード（`7.4 KB`、RSS `2.7 → 2.9 MB`）。
- `--features research-frontier-witness` 併用単発確認（`RT_BENCH_REPEAT=1`, `RT_BENCH_KEEP_PROOFS=1`, Config F）：
  - `z076`: cold `total_ms=199`（`proof_ms=129`, `frontier_hits=31,767`, `root_extracted_direct=1`, RSS `3.8 MB`）／warm `total_ms=68`（`proof_ms=0`, `warm_pp_hit=1`）
  - `z010`: cold `total_ms=2,127`（`proof_ms=306`, `frontier_hits=41,887`, `root_extracted_direct=1`, RSS `12.1 MB`）／warm `total_ms=1,830`（`proof_ms=0`, `warm_pp_hit=1`）

## Phase S 計測結果（手数制限付き df-pn+ 最短化と `ProofDag` 誘導、`bench/results/phase_s_ablation.csv`）

KomoringHeights v1.1.0+ 型の手数制限付き df-pn+（`rem = best_plies - 2`、有限／無制限反証分離、GHI `rep_deps` 検査）と `ProofDag` 内部シード・指し手順序付け（`guided` vs `kh` vs `legacy`）のクリーン計測（Config F, `git_dirty=0`, timeout 120s, release）：

| 作品 | 構成 | `min_policy` | phase | `verdict` (`pvlen`/`bound`) | `total_ms` | `proof_ms` | `refine_andor_ms` | `min_iters` | `min_visits` | `proof_hits` | `disproof_hits` | `peak_rss_mb` |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| z076 (3 reps) | default | `legacy` | cold / warm | `mate` (3 / 9) | 281 / 70 | 211 / 0 | 64.51 / 64.10 | - | - | - | - | 4.0 / 4.1 |
| z076 (3 reps) | default | `kh` | cold / warm | `mate` (3 / 9) | 341 / 130 | 211 / 0 | 124.22 / 124.44 | 1 | 72 | - | 5 / 0 | 4.0 / 4.1 |
| z076 (3 reps) | default | `guided` | cold / warm | `mate` (3 / 9) | 342 / 131 | 211 / 0 | 125.06 / 125.27 | 1 | 72 | - | 5 / 0 | 4.3 / 4.5 |
| z010 (3 reps) | default | `legacy` | cold / warm | `mate` (19 / 19) | 2,335 / 1,832 | 498 / 0 | 1,828.53 / 1,827.73 | - | - | - | - | 12.1 / 12.2 |
| z010 (3 reps) | default | `kh` | cold / warm | `mate` (19 / 19) | 1,351 / 854 | 500 / 0 | 844.73 / 849.80 | 1 | 2,415 / 2,417 | - | 43 / 26 | 9.1 / 9.2 |
| z010 (3 reps) | default | **`guided`** | cold / warm | `mate` (19 / 19) | **1,262 / 770** | 496 / 0 | **759.48 / 765.65** | 1 | 2,367 / 2,359 | - | 44 / 26 | **8.2 / 8.5** |
| z206 | default | `kh` | cold | `unknown` (-1 / 53) | 118,003 | 48,158 | 69,743.36 | 2 | 103,785 | 79 | 5,369 | 109.5 |
| z206 | default | **`guided`** | cold | **`mate` (43 / 49, min=1)** | **116,667** | 48,323 | **68,234.21** | 2 | 120,126 | **177** | 4,279 | 138.7 |
| z206 | frontier-witness | `kh` | cold | `mate` (43 / 49, min=1) | 105,934 | 29,927 | 75,900.10 | 2 | 175,083 | 79 | 6,418 | 158.1 |
| z206 | **frontier-witness** | **`guided`** | cold | **`mate` (43 / 49, min=1)** | **80,638** | **29,798** | **50,731.31** | 2 | **120,126** | **177** | **4,279** | 155.1 |

- **`z076` における性能退行の記録（PR #10 Item 5）**: 3手（冗長9手）の極小問題 `z076` では、`guided` は `legacy` 比で cold `281 -> 345 ms`（+64 ms）・warm `70 -> 131 ms`（+61 ms, `1.87x`）退行した。`Solver::solve` が 1 回の深さ9反復深化（`64.5 ms`）で終了するのに対し、`BoundedDfpn` の `rem = 7` 反復＋推定＋`ProofDag` インデックス構築の固定オーバーヘッド（約 +61 ms）が相対的に大きく出るためである。
- **`z206`（43手・冗長49手）の従来壁を突破**: 従来の全再探索（`legacy`）は 90s / 300s でも最短化未完だったが、`guided` は default 有効化なしで `116.67s`〜`116.97s`（`disproof_seed=off` 時 `116.97s`）で完全最短化（`kh` は 118s で未完）、`--features research-frontier-witness` 併用時は **`80.64s`**（`off`: **`81.57s`**, `certified`: **`81.78s`**、`kh` の `105.93s` に対し最短化時間 `-33.2%`・探索訪数 `-31.4%`）で完全最短証明を達成した。
- **反証シード ON/OFF アブレーション（`bench/results/phase_s_seed_ablation.csv`, `9c47cba`, `git_dirty=0`, Config F, `guided`）**:
  - 初期 df-pn の `(!history_dependent && dn == 0)` / `self.dom` 無条件流用を廃止し、`disproof_seed=off`（既定）vs `certified`（無王手終端 LFP 認定のみ）を比較した結果、`z076` / `z010` / `z206` の全てで `seeded_disproofs = 0`、`z206` default `off` `116,966 ms`（`min_visits = 120,740`, `min_disproof_hits = 3,033`）、`frontier-witness` `off` `81,570 ms` / `certified` `81,779 ms` となり、C5 型汚染リスクなしに `off` でも <1% 差で最短化を完走することを確認した。
- **作意照合（`z206` `FILTERED_PV` len=43, `verified=1`, `removed=0`）**: `tests/mudaai_tests.rs:40` の 43 手作意手順と比較し、42/43 手が完全一致（11手目のみ `9h9b` vs `9h9b+`、同手数で即座に `9a9b` と取られる成／不成の非一意性）。
- **`okamura-2004`（59手）同一条件推定パラメータ比較（`bench/results/okamura_est_compare.csv`, `ProofDagOnly`, 30s 探索上限）**:

| 構成 | 設定 (`d`/`b`/`lazy`) | `ms` | `visits` (`visits/s`) | `nodes` (`nodes/s`) | `max_depth` | `est_nodes/visit` | `est_proofs` (`proofs/s`, `/1k_v`) | `dag_nodes` | `rss_mb` |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| default | `A` (3/0/0) | 2,941 | 976,448 (**332,012**) | 3,000,002 (`arena_cap`) | 54 | 3.1 | 0 (`0.0`, `0.0`) | 1 | 893.1 |
| default | `B` (1/300/0) | 30,000 | 423,534 (**14,118**) | 944,193 (31,473) | 53 | 20.6 | **15,668 (`522.3`, `37.0`)** | 15,669 | 294.0 |
| default | `D` (2/1200/0) | 30,000 | 40,252 (1,342) | 101,756 (3,392) | 14 | 265.0 | 5,859 (`195.3`, `145.6`) | 6,669 | 32.9 |
| default | `E` (3/300/0) | 30,000 | 11,660 (389) | 52,906 (1,764) | 12 | 1,325.3 | 1,601 (`53.4`, `137.3`) | 4,230 | 18.9 |
| default | `F` (3/1200/0) | 30,000 | 2,847 (**94.9**) | 13,356 (445) | 10 | 4,691.7 | 782 (**`26.1`**, `274.7`) | 2,822 | 8.2 |
| default | `G` (3/1200/1) | 30,000 | 16,081 (**536.0**) | 66,780 (2,226) | 13 | 566.8 | 426 (`14.2`, `26.5`) | 1,436 | 24.1 |
| frontier-witness | `E` (3/300/0) | 30,000 | 18,280 (609) | 81,396 (2,713) | 16 | 1,295.8 | 2,329 (`77.6`, `127.4`) | 6,433 | 26.7 |
| frontier-witness | `F` (3/1200/0) | 30,000 | 5,479 (182.6) | 22,309 (744) | 10 | 4,060.1 | 1,236 (`41.2`, `225.6`) | 4,503 | 12.1 |
| frontier-witness | `G` (3/1200/1) | 30,000 | 26,759 (**891.9**) | 105,184 (3,506) | **26** | 517.3 | 664 (`22.1`, `24.8`) | 2,290 | 34.4 |

  - `frontier_hits` が `12.56M`（F）出ても `max_depth=10` で停滞する一方、深さ・予算の縮小（`B`: `14,118 visits/s`, `max_depth=53`, `522.3 proofs/s`）や遅延推定（`G`: default `5.65x` / frontier `4.88x` 進行速度、`max_depth=26`）が本探索進行速度・証明獲得率を支配していることを確認した（118s 単独プローブでも `frontier-witness` F は `max_depth=16`, `visits=26,605` 止まり）。
