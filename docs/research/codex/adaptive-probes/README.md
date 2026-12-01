# 分岐に応じて推定探索を途中で止めると、解ける作品は増えるか

PR #5 を含む main `2970866` から実験した。比較の基準（F5）は Config F の深さ3・予算1,200・子生成時の推定に、一手の再検査を有効にしたもの。実験機能は Cargo feature で選択する。結果の単位はすべて片側1手＝1 ply。

## 仮説と選定条件

1. 外側の arena は局面を共有するが、隣接した推定呼び出しの内部では同じ局面を再訪する。未確定の pn/dn だけを保存し、同じ局面・役割・残り深さで再帰を省く。費用は定数容量の表と盤面比較。
2. 従来は推定の予算を深さ優先に消費し、途中で尽きると根の評価が (1,1) に戻る。各兄弟に先に予算を分け、子を一巡する余裕のない局面では分岐数を手がかりに打ち切る。広い局面で大量の孫以下を読まずに外側の df-pn に制御を返せる。一方、強い応手を読まなければ外側の探索は膨らみ得る。

キャッシュのみと、予算配分を加えた方式を、同じ外側200 visits の予備実験で比較した。選定基準は難問で推定ノードが減り、対照 z076 の詰み発見を保持すること。優先指標は同一時間枠での新規解題。候補を2つに限定し、予備実験から先へ進める方式は1つに絞った。手数上下界による最短化は候補として保留した。

## 推定の規則

- `research-probe-cache` は PR #5 を有効にし、直接写像の16,384スロットを使う。solve ごとに空に戻す。ハッシュはスロット選択にのみ使い、盤上駒・両持駒・手番を含む Board と攻守・深さを照合する。ヒットでは推定内の再展開を1ノードで置き換える。探索の直前に残り時間・予算の通常の Control 処理と現在経路上の反復判定を行う。
- `research-adaptive-probes` は上に加え、現在節点の予算を q、合法手数を b として、q−1 ≥ b なら各子に floor((q−1)/b) を割り当てる。空の合法手集合と深さゼロは先に処理する。q−1 < b の非終端なら、各子の仮の pn/dn を (1,1) と置いた一段の評価を返す。OR は (1,b)、AND は (b,1)。b は既存上限 EST_CLAMP で飽和させる。余剰予算の兄弟への再配分は行わない。
- 根の q が正なら、再帰で訪問する推定節点数は q 以下。各子がその割当以下を使用すると、親を含めた合計は 1+b floor((q−1)/b) ≤ q。途中での終端、キャッシュヒット、証人による早期終了は必要量を減らす。この量は局面適用や着手生成の内部操作数とは異なる。
- 判定に使えるゼロ値、無限値、PV、反復由来の結果、中断した呼び出しの結果を保存しない。保存する正の組は着手順・閾値の案内に限る。再利用元と現在の祖先集合や子予算が違えば現在の推定値とは異なり得る。数学的な勝敗を表す値として再生しない。省略した子は未確定のまま残る。元のエンジンの GHI に関する制約は残る。

## 固定訪問予算での選抜

各条件1回、独立プロセス、cold、release、外側200 visits 上限、時間枠30秒、全処理モード。表中は推定ノードの実訪問回数（再訪を含む）。arena は外側に作った節点の件数であり、両者の和はユニーク局面の件数を表さない。

|局面|F5|キャッシュ|配分＋キャッシュ|外側arena F5 → 配分＋キャッシュ|
|---|---:|---:|---:|---:|
|z027|802,192|804,323|287,604|1,111 → 1,007|
|z147|193,084|180,207|114,936|633 → 668|
|z206|63,009|59,085|47,009|411 → 428|
|驚愕の曠野（59手改良図）|1,234,896|1,219,839|491,587|1,158 → 1,317|
|z076|62,768|56,341|40,603|276 → 258|
|z010|35,490|33,883|32,727|285 → 307|

キャッシュ単体は z027 の推定量を増やした。ヒット数が増えても、着手順や大域予算の尽き方が変わるので、全体では逆効果になり得る。配分との併用は4対象で推定量を25〜64%削減し、z076 は全方式が3手を返した。他5局面は全方式 Unknown。ここからは併用方式を選択。予算配分単独への寄与分解はこのマトリクスの対象外。[生データ](pilot.csv)・[環境とビルド識別子](pilot.csv.env.json)

## 固定実行時間の結果

左が F5、右が適応方式。初期対象4作の最終解題率は両方0/4、対照を含む Mate 返却は両方2/6。z076 の3手と z010 の19手は公称手数に一致した。公称手数の厳密な最適性や、作意手順との全手一致をこの表からは判定できない。

|局面|arena節点|推定ノード|推定呼出回数|ピークRSS MB|最終判定|
|---|---:|---:|---:|---:|---|
|z027|8,936 → 16,178|8,079,993 → 4,249,208|8,922 → 16,151|4.4 → 10.2|unknown / unknown|
|z147|40,554 → 49,352|6,724,185 → 5,744,992|40,359 → 49,174|14.5 → 20.6|unknown / unknown|
|z206|50,527 → 49,615|6,229,990 → 4,998,252|50,189 → 49,306|91.4 → 94.4|unknown / unknown|
|okamura-2004|8,659 → 10,701|8,868,509 → 4,084,713|8,639 → 10,682|4.3 → 8.3|unknown / unknown|
|z076|276 → 258|62,768 → 40,603|275 → 257|3.6 → 7.1|mate / mate|
|z010|573 → 543|96,128 → 61,041|571 → 541|12.2 → 16.1|mate / mate|

z206 では探索上の上限が両方式で53手。詰み発見は47.703秒から42.599秒、最短化に使えた時間は38.850秒から44.006秒になった。公称43手の導出は依然として期限内に終わらなかった。ほかの難問では時間いっぱいに外側をさらに展開した結果、arenaとRSSが増加。59手作の最大深度は両方10であり、推定内部の訪問数減少が長編の核心への到達を必ず早めるという仮説は支持されない。z076 と z010 は解けた時点で終了しているので、そこでの外側節点の減少は同一の解題目標に到達するまでの比較になる。[生データ](clock.csv)・[環境](clock.csv.env.json)

### 推定の実行頻度

選んだ方式の頻度だけを既存 Config G の遅延方式に切り替え、200 visits で小さく検証した。z027 の推定ノードは287,604から63,478に減ったが判定は両方 Unknown。z076 は40,603から29,422に減った一方、50 visits の Mate から上限到達の Unknown に後退した。推定を後回しにしすぎると有効な枝を案内できないため、この方式の長時間試験は打ち切った。[測定](frequency.csv)・[環境](frequency.csv.env.json)

### 独立検証

独立の証明木を z076 の報告上限9手から21,268ノードで構築し、全応手チェッカーが受理した。z010 の19手と z206 の53手は、同じ検証予算を使い切った。証明木を得られず、これらは独立検証済みに数えない。同じ初形・報告上限の組を一度だけ検証しており、独立検証成功は、Mate を返した2作品中1作、途中の z206 上限を含めると3作中1作。初期対象で実証された厳密最短・公称手数・作意一致は0件。[判定記録](verified.tsv)・[独立検証コード](check_bound.rs)

## 再現条件

ソース `cd5c877`、rustc 1.100.1、CPU 上の単一プロセス。作品名・公称手数・正解手順を探索へ渡していない。メインの固定時間試験は4対象と2対照をすべて含み、z206 は詰み発見後の最短化に入れるよう90秒、他は20秒を両方式に等しく設定した。内部期限はそれぞれ88秒、18秒。計測中の時刻に依存する結果は各1回である。

### 再実行

同じ clean checkout で既存ドライバを使用する。出力ディレクトリ d をリポジトリ外に置くと dirty フラグを保てる。列 `est_nodes` は推定の Control 課金回数（従来方式では予算を超過した最後の1回を含み得る）、`visits` は外側の再訪を含む回数、`nodes` は arena 節点数。推定の呼び出し回数と内訳は `est_calls` と `note` にある。

```bash
d=$(mktemp -d)
cat bench/problems_core.tsv docs/research/codex/okamura.tsv > "$d/all.tsv"
rg '^z206' "$d/all.tsv" > "$d/long.tsv"
rg -v '^z206' "$d/all.tsv" > "$d/short.tsv"
for spec in 'F5 research-frontier-witness' 'cache research-probe-cache' 'adaptive research-adaptive-probes'; do
  read -r label feature <<< "$spec"
  cargo build --release --example bench_one --features "$feature"
  cp target/release/examples/bench_one "$d/$label"
  python3 bench/run_matrix.py --problems "$d/all.tsv" --configs F --visit-budget 200 \
    --timeout 30 --policy-label "$label" --out "$d/pilot.csv"
done
for job in 'adaptive long 90' 'F5 long 90' 'F5 short 20' 'adaptive short 20'; do
  read -r label group seconds <<< "$job"
  cp "$d/$label" target/release/examples/bench_one
  python3 bench/run_matrix.py --problems "$d/$group.tsv" --configs F \
    --timeout "$seconds" --policy-label "$label" --out "$d/clock.csv"
done
```

独立の有界ビルダーとチェッカーを実験ソルバーの外で呼ぶ。引数はエンジンが実測で得た上限と元の初形。上限を得られなかった作品は対象外。ノード予算250,000、構築期限30秒。証明を再構築できなければ未検証と記録する。

```bash
cargo build --release --lib
rustc --edition 2021 -O docs/research/codex/adaptive-probes/check_bound.rs \
  --extern rust_tsume=target/release/librust_tsume.rlib -o "$d/check_bound"
# 例: clock.csv で z076 に報告された上限を抽出する
bound=$(python3 -c 'import csv,sys; print(next(r["proven_bound"] for r in csv.DictReader(open(sys.argv[1])) if r["problem"]=="z076" and r["policy"]=="adaptive"))' "$d/clock.csv")
"$d/check_bound" "$bound" "$(awk -F '\t' '$1=="z076" {print $3}' "$d/all.tsv")"
```

頻度の比較は上の d を使い、予備実験の adaptive/F に対して以下の G を比較する。

```bash
rg '^(z076|z027)' "$d/all.tsv" > "$d/frequency.tsv"
cp "$d/adaptive" target/release/examples/bench_one
python3 bench/run_matrix.py --problems "$d/frequency.tsv" --configs G --visit-budget 200 \
  --timeout 30 --policy-label adaptive --out "$d/frequency.csv"
```

### テスト

同一盤面でも深さ・役割の異なる場合、ハッシュを強制的に衝突させた異なる持駒、ゼロ・無限値の拒否、キャンセル・経路反復の優先、割当の上限、広い分岐の非終端扱いをユニットテストで確認。z076 の独立証明テストでは実際のキャッシュヒットと幅による打ち切りも要求した。既存の最小不動点オラクル差分テストには白黒の1手詰・金一枚の不詰・循環ありの局面を含む。

|コマンド|成功|失敗|既定の ignore|
|---|---:|---:|---:|
|`cargo test --release`|103|0|1|
|`cargo test --release --features research-probe-cache`|104|0|1|
|`cargo test --release --features research-adaptive-probes`|105|0|1|

`cargo clippy --all-targets --all-features` は終了コード0。変更箇所への警告はなく、既存の箇所に警告がある。
