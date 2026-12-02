# 決定手の順序付け: パイロット結果

**採用しない。** 固定 visit の control z076 は F / FO / FOD とも 54 visits。固定 200 visits では z010 は全モード Unknown。時計条件では z010 の FOD は 344 visits、F は 345 visits で、削減は約 0.29% にとどまる。7 問を通じて新規 solve は 0 件。各結果は予算内の探索結果であり、PV、最短手数、作意の一致はここから主張しない。

## 条件と資料

事前登録は [README.md](README.md)。基点は `2db02d7`、実験実装は clean `cc5cbd5c970f928075f62ff518fc28429403cf4b`、同一 release runner SHA-256 先頭 `ed84b5231f35d9b4`。F は無効、FO は攻めのみ、FOD は攻守の順序付け。各 2 回、cold、推定 depth 3 / budget 1200 / lazy 0、dominance と proof retention 有効。元 CSV と env JSON、および問題初形 [problems.tsv](problems.tsv) を保存した。訪問数は外側 DFPN の値。全環境情報は各 env JSON を参照。

`proof.csv` は 42 行、固定 visit budget 200、外部 30 秒（内部 deadline 28 秒）、ProofOnly。全行の条件・provenance と 7 問 × 3 条件 × 2 反復の一意性を確認した。上限 200 の場合に 201 visits と記録される境界を含む。z076 は全モード mate、他の 6 問は全モード Unknown。463 手の保留作 `shichijo-1990` の FOD は各反復で promotion 1,119 回、201 visits で Unknown。順序変更が発動したことは分かるが、解決できたことにはならない。

`clock-proof.csv` は事前登録に沿う時計条件の 42 行で、外部 5 秒（内部 deadline 3 秒）、visit budget 100,000,000、ProofOnly。7 問 × 3 条件 × 2 反復の結果で、z076 は全モード 54 visits、z010 は F / FO が 345、FOD が 344 visits で mate（各 2 回同じ）。他の 5 問は全モード Unknown。既知作 z010 の差は 1 visit（約 0.29%）で、事前条件の 20% 減には届かない。新規保留作も Unknown であり、新規 solve はない。外部プロセスの `timed_out=0` は内部 deadline での打切りを否定しない。探索順と時間の揺れがあり、短時間・2 反復では未完了探索の visit 数から最終的な優劣を結論できない。

`reverse.csv` は時計条件を誤って Full mode で実行した追加 42 行であり、**探索的参考資料**である。事前登録の判定には使わない。時計 ProofOnly の再実行を `clock-proof.csv` として保存した。CSV の mate は runner の判定であり、この測定記録自体は独立チェッカーによる完全証明の検証を示さない。最短手数や作意一致も未検証。
## 再現

実験コミットを checkout して `cargo build --release --example bench_one --features research-probe-order` で同一機能のバイナリを構築し、出力先を別にして次を実行する。測定値はホストや負荷に依存する。

```sh
python3 bench/run_matrix.py --problems docs/research/codex/probe-order/problems.tsv --configs F,FO,FOD --out /tmp/proof.csv --timeout 30 --visit-budget 200 --reps 2 --proof-only --solve-mode proof_only
python3 bench/run_matrix.py --problems docs/research/codex/probe-order/problems.tsv --configs FOD,FO,F --out /tmp/clock-proof.csv --timeout 5 --visit-budget 100000000 --reps 2 --proof-only --solve-mode proof_only
# 探索的 Full mode（事前登録の判定には使わない）
python3 bench/run_matrix.py --problems docs/research/codex/probe-order/problems.tsv --configs FOD,FO,F --out /tmp/reverse-full.csv --timeout 5 --visit-budget 100000000 --reps 2 --solve-mode full
```
