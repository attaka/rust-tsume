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
| `../examples/bench_one.rs` | 1局面専用ランナー。1プロセス＝1（作品, 設定）。環境変数で設定を受け取り、機械可読な1行を解ごとに stdout へ出す |
| `problems_smoke.tsv` | スモーク用作品リスト（z076・z010） |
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
- `--proof-only` は ProofOnly モード（最短化・無駄合除去なし）。

### 再開

結果 CSV に既にある（作品, 方式, cache_phase, proof_only）の行は
スキップされる。中断したら同じコマンドを再実行すればよい。条件を
変えて測り直す場合は別の `--out` を使うこと。行には実行時点の
`git_sha` が記録されるため、異なるコミットの結果が混在した場合は
列で判別できる。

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

- `git_sha`：実行時点の HEAD。`run_id`：実行バッチ（UTC）。
- `est_depth` / `est_budget` / `est_lazy` / `proof_only`：設定値そのもの。
- `verdict`：mate / nomate / unknown / timeout（kill 時）。
- `proof_ms`：ソルバー内部の証明フェーズ時間
  （`DfpnSolver::last_proof_ms`）。
- `total_ms`：`solve()` 呼び出し全体の壁時計。`post_ms = total_ms
  − proof_ms` が後処理（手順の精錬・無駄合除去・証明駒再利用時の
  検証と精錬）の時間。
- `wall_s`：ドライバから見たプロセス全体の壁時計（起動・終了処理
  を含むため total_ms より大きい）。
- `est_nodes`：推定が消費した予算の合計。`est_calls` / `est_time_s`
  は `RT_DFPN_PROFILE` の stderr 行から取得（プロファイルは証明
  フェーズ分のみ。warm 行では cold と合算された値になるため、
  warm の `est_calls` / `est_time_s` は解釈に注意）。
- `visits` / `nodes` / `max_depth`：df-pn の探索量。
- `pp_hits`：その解における証明駒再利用ヒット数（差分）。
- `peak_rss_mb`：ランナープロセスのピーク RSS（/proc/self/status
  の VmHWM）。warm 行では同一プロセスの累積ピーク。
- `timeout_s` / `timed_out`：設定タイムアウトと kill の事実。

環境記録 `<結果名>.env.json` には実行ごとに CPU モデル
（/proc/cpuinfo）、メモリ量（/proc/meminfo）、OS・カーネル、
ホスト名、git SHA、方式表、タイムアウト設定を追記する。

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

## 計測できないもの（捏造しない）

- **証明駒の検証時間と再構築（収穫）時間の分離**：現行の出力では
  分離できない。検証はルートヒット時に `solve()` 内で、収穫
  （`populate_proof_pieces`）は証明後に走り、どちらも post_ms に
  混ざる。分離するには dfpn.rs への計装追加が必要：案として、
  `RT_DFPN_PROFILE` 配下に (1) ルート lookup＋`check_proof_for`
  検証の累積時間、(2) `populate_proof_pieces` の累積時間と収穫
  件数を追加し、bench_one の出力列に載せる。本基盤では計装追加は
  せず、post_ms を上限値として扱う。
- warm 行の `est_calls` / `est_time_s` はプロセス累積（上記）。
- ピーク RSS はプロセス単位であり、warm 行は cold と分離できない。
