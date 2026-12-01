# bench/ — Phase 1-1 計測基盤

df-pn の末端推定（初期証明数推定）の設定を、再現可能な条件で比較する
ための計測基盤。旧来の計測は /tmp 上のハーネスで行われ、ドライバ
喪失により `est_matrix.csv` の計測が中断した（DESIGN.md「推定マトリ
クスの状態」）。本基盤はドライバをリポジトリ内に置き、結果の逐次
保存と中断後の再開を保証する。再計測はすべてここから行うこと。

## 構成

| ファイル | 役割 |
|----------|------|
| `run_matrix.py` | 計測ドライバ（Python 3、標準ライブラリのみ） |
| `../examples/bench_one.rs` | 1局面専用ランナー。1プロセス＝1（作品, 設定, rep）。環境変数で設定を受け取り、機械可読な1行を解ごとに stdout へ出す |
| `problems_smoke.tsv` | スモーク用作品リスト（z076・z010） |
| `problems_core.tsv` | コア作品リスト（z076・z027・z147・z206・z010） |
| `results/` | 実行結果（CSV）と環境記録（`<結果名>.env.json`） |
| `est_matrix.csv` | 旧計測の参考値（下記の注意を参照） |

作品リストは TSV（`id <TAB> 公称手数 <TAB> SFEN`）。看寿賞の作品は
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

### 再開

結果 CSV に既にある
`(git_sha, problem, sfen_hash, config, est_depth, est_budget, est_lazy, proof_only, dominance, cache_phase, rep)`
の組はスキップされる（`--ignore-sha` を付けた場合のみ `git_sha` を無視）。
中断したら同じコマンドを再実行すればよく、コード変更や SFEN 変更があった場合は
別キーとして再計測される。条件を変えて測り直す場合は別の `--out` を使うことも推奨する。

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
- `verdict` / `pvlen` / `proven_bound` / `pv_minimal`：判定結果、出力 PV 長、`DfpnSolver::last_proven_upper_bound()`（未知時は `-1`）、厳密最短・無駄合除外確認済みフラグ。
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
  - `pp_harvested` / `pp_root_rebuilt`：収穫件数、ルート再構築登録の成否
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

## Phase B 計測結果と制約（z010 `post_ms` ボトルネック診断）

Phase B では `DfpnSolver::last_timings()` により後処理内訳が取得できるようになった（Apple M2 / macOS 計測：`bench/results/phase_b_smoke.csv`, `bench/results/phase_b_smoke_proofonly.csv`）。

- **`z010`（Config F cold）での実測内訳**：
  - `ProofOnly` モード：`proof_ms = 496 ms` / `post_ms = 1 ms` / `proven_bound = 19` / `peak_rss_mb = 2.9 MB`
  - 通常モード：`proof_ms = 496 ms` / `post_ms = 31,042 ms` / `total_ms = 31,538 ms` / `peak_rss_mb = 296.7 MB`
  - `post_ms` 内訳：
    - **`root_rebuild_ms = 29,191.21 ms`（94.0%）** — `populate_proof_pieces()` のアリーナ抽出がルートを網羅できずフォールバックの `build_proof_for_with_control(..., bound=19)` を起動、`Builder::memo` による `Proof` 木クローンで予算（2,000,000 ノード相当）と RSS 約 294 MB を消費したうえ失敗（`pp_root_rebuilt = 0`）。その結果 `warm` でもルート再利用が効かず再度 `29,052.31 ms` 費やす。
    - `refine_andor_ms = 1,807.93 ms`（5.8%） — `Solver::solve` による最短化再探索。
    - `harvest_extract_ms = 38.44 ms` / `harvest_verify_ms = 3.38 ms` / `pv_extract_ms = 0.44 ms` / `mudaai_filter_ms = 0.41 ms`。
- 以上より、`z010` 後処理遅延の真因は無駄合処理や最短化ではなく、**Phase C-1（アリーナ `ProofDag`）および Phase C-2（アリーナ→DAG 直接変換・探索中登録）で解消すべき `Proof` 列挙型の指数クローン再構築**にある。
- なお、ピーク RSS（`peak_rss_mb`）と `--mem-limit-mb`（Linux `RLIMIT_AS` のみ）については、warm 行は同一プロセスの累積値であり、macOS ではメモリ上限制御は未実装（Phase F-2 対象）。
