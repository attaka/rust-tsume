# Phase D: 打切り推定のパイロット結果

**選択結果: 不採用。** 新規 solve は 0 件。事前登録の「同じ完成証明に至る外側 visit を 20% 以上削減」または新規の独立検証済み証明という成功条件を満たさず、延長試験は行わない。ProofOnly の `mate` は探索結果であり、この記録だけでは独立した完全証明検証、最短手数、作意一致を主張できない。

## 条件と再現

事前登録は [README.md](README.md)。元データは同ディレクトリの `fixed.csv`, `clock.csv`, `holdout_fixed.csv`, `holdout_clock.csv`, `okamura_fixed.csv`, `okamura_clock.csv` と各 `.env.json`。計 84 行 = 7 問 × 3 モード × 2 回 × 2 条件を確認した。全行の provenance は clean commit `521829ebe1f9c018711455cf65cf729b4a407e31`、release runner SHA-256 先頭 `ad4fb6d8cea6447e`。同一バイナリの F は無効、FW は幅のみ、FP は完了 prefix を利用。推定 depth 3、budget 1200、lazy 0、dominance と proof retention 有効、cold、ProofOnly。外部 timeout 6 秒、内部 deadline 4 秒。固定条件は visit budget 200、時計条件は 100,000,000。各条件 2 回。環境詳細は元の env JSON に保存。

`core.tsv` と `holdout.tsv` の実行コマンドは元の [run.sh](run.sh) に保存した。Okamura は `docs/research/codex/okamura.tsv` を問題入力とし、他のオプションを同一にして fixed / clock の各コマンドを実行する。元スクリプトには Okamura のコマンドが含まれていないため、この補足は CSV と env から復元したもの。再実行時は上記 commit を checkout し、`cargo build --release --example bench_one --features research-truncated-probes` で構築後、出力先を変更して同一コマンドを使う。時間測定は CPU 状況に依存する。

## 観測

| 時計条件の完成 control | F visits | FW visits | FP visits | FP 対 F |
|---|---:|---:|---:|---:|
| z076 | 54 | 50 | 50 | -7.4% |
| z010 | 345 | 342 | 325 | -5.8% |

各値は両反復で同一。固定 200 条件では z076 は同じ visit で mate、z010 は全モード Unknown（201 visits）なので、その値を完成証明までの比較に使えない。その他 z027、z147、z206、okamura-2004、holdout symmetry-2010 は全条件・全モード Unknown。holdout の `truncated_cutoffs` と `prefix_refinements` は全 12 行で 0、したがって holdout は本変更の実効的な安全性テストになっていない。誤 verdict は観測されなかったが、安全性の証明ではない。

固定条件も厳密に同一 visit まで到達した比較ではない。okamura の FW は 180 / 186 visits で 4 秒 deadline に到達し、FP と F は 201 visits。visit 上限 200 でも観測値が 201 となる実装上の境界を含む。`timed_out=0` は外部プロセス timeout が起きなかった意味で、内部 deadline による打切りを否定しない。

コストの例として固定条件の okamura は F 1,990 / 2,002 ms、FP 3,662 / 3,680 ms、FW は上記の通り deadline で打切り。z027 は F 1,695 / 1,735 ms、FP 2,201 / 2,186 ms。探索軌道が変わるため単純な per-node overhead と解釈できない。時計条件の未解決問題の visit 数は打切り時点の進捗であり、解決時間や最終的な優劣ではない。少数反復、短い deadline、未検証の証明、限定された問題集合が結論の限界。

## 次の仮説

打切り後の部分値を採用するより前に、probe 内で完了しやすく情報量の高い子を先に探索する順序付けが、同じ局所予算内で有用な完了子を増やし外側の完成証明 visits を減らす可能性がある。盤面固有の調整を避け、先に順序規則・比較条件・成功基準を登録し、コストと holdout での発火を測る。

補足: defaults 探索 subprocess が親環境の `RT_TRUNCATED_PROBES` を継承する問題を修正した。これは上記記録を書き換えるものではない。
