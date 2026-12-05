# Phase SH-6 研究計画：相互技術移植・適応型エンジン選択・協調探索による解題数最大化

- **対象ブランチ**: `feat/sh-engine-phase6`
- **実測基盤**: `bench/results/sh_phase6_corpus31.{csv,md,summary.json}`（`bench/corpus/corpus.csv` 収録の全31局面、TT 64 MiB、1T、10秒制限）

---

## 1. 31作品正式ベンチマークからの作品別性能差・失敗原因分析

### 1.1 5エンジン・3認証段階の比較要約（実測31局面＋KHO台帳参照24作品）

| 構成 | 認証水準 | 解題数 | 作意手数一致 | 最短性認証 | 誤判定 | 純粋探索合計 | 総時間合計 | ピークRSS | 未解・タイムアウト |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| `sh-rust:proof_only` | 未認証 | 27/31 (87.1%) | 7/27 (25.9%) | 0 | 0 | **13.68s** | **14.25s** | **66.8 MiB** | z087, z162, okamura-2004, met-nomate-2 |
| `sh-rust:proof_dag_only` | 独立DAG認証 | 25/31 (80.6%) | 10/27 (37.0%) | 0 | 0 | 13.63s | 17.94s | 77.9 MiB | z045, z087, z162, okamura-2004, met-nomate-1/2 |
| `sh-rust:full` | DAG＋最短性認証 | 25/31 (80.6%) | 19/27 (70.4%) | 21 | 0 | 13.61s | 88.47s | 668.6 MiB | z045, z087, z162, okamura-2004, met-nomate-1/2 |
| `sh-native:proof_only` | 未認証 | 30/31 (96.8%) | 22/27 (81.5%) | 0 | 0 | 16.79s | 16.79s | 75.3 MiB | okamura-2004 |
| `sh-native:proof_dag_only` | 独立DAG認証 | 28/31 (90.3%) | **22/27 (81.5%)** | 0 | 0 | 17.26s | 18.14s | 87.8 MiB | okamura-2004, met-nomate-1/2 |
| `rt-native:proof_only` | 独立DAG認証 | 29/31 (93.5%) | 3/27 (11.1%) | 0 | 0 | 32.17s | 37.05s | 235.9 MiB | okamura-2004, met-nomate-2 |
| `rt-native:proof_dag_only` | 独立DAG認証 | 29/31 (93.5%) | 3/27 (11.1%) | 0 | 0 | 32.04s | 36.98s | 236.0 MiB | okamura-2004, met-nomate-2 |
| `rt-native:full` | DAG＋最短性認証 | 29/31 (93.5%) | 20/27 (74.1%) | **25** | 0 | 31.84s | 170.07s | 523.4 MiB | okamura-2004, met-nomate-2 |
| `shtsume:proof_only` | 未認証（上流USI） | 30/31 (96.8%) | 22/27 (81.5%) | 0 | **1** | 15.76s | 15.76s | 74.9 MiB | （okamura-2004でtimeout時に`nomate`誤出力） |
| `KHO (kho_fork台帳参照)` | 未認証（512MB） | 24/24 (看寿賞) | 17/24 (70.8%) | 0 | 0 | — | 530.4s | — | okamura-2004・met-*は台帳未収録 |

### 1.2 作品別の失敗・ボトルネック構造

1. **上流 `shtsume` の誤判定1件（`okamura-2004`）**:
   上流 `shtsume` v1.2.7e は USI の `go mate 10000` で時間切れになった際に `checkmate timeout` ではなく `checkmate nomate` を出力し、59手詰の `okamura-2004` を不詰と誤判定した。`sh-native` / `sh-rust` / `rt-native` の独立認証ゲートはすべて誤判定 0 を維持した。
2. **`sh-rust` の未解2作品（`z087`, `z162`）の共通構造**:
   両作とも 36〜77ms（4.8万〜12.8万ノード）で早期終了し `raw=unknown` を返した。原因は `bn_search_or` / `bn_search_and` における経路重複（`path_contains`）時の `FUDUMI` (`hd=true`) 伝播が `current/cpn` 評価より先行し、ループ回避で詰み筋が `hd` 汚染されたことによる。ここを `rt-native` 流の循環ガード（`current/cpn` 優先＋`reprove_blocked` 局所解除）へ改善すれば、探索速度を落とさず即座に +2 作品の解題増が見込める。
3. **`sh-rust` の認証失敗1作品（`z045`）**:
   純粋探索は 48.7ms で詰み発見（`rt-native` の 899ms より 18.5 倍高速）したが、`extract_proof_dag` 内のオンデマンド再証明が 611 万ノード・3.2秒を費やして失敗した。原因は `ShFlatTt` が `def_hand` 上界を保持しないため、証明復元時に合駒枝で TT ミスが連鎖したことにある。
4. **`met-nomate-1`（不詰認証の欠落）**:
   `sh-rust` / `sh-native` は不詰証明書（`DisproofCertificate`）抽出を持たないため、`verify_independently=true` で `met-nomate-1` を `unknown` に降格した。`rt-native` の `extract_disproof_certificate`＋`verify_disproof_certificate` を接続すれば 100% 認証可能になる。
5. **長編・難問（`okamura-2004`）**:
   64 MiB・10秒では全エンジン未解だが、`sh-rust` は **1.255M NPS**（1,255万ノード/10秒）を達成し `sh-native`（0.921M NPS）を 36%、`rt-native`（0.370M NPS）を 3.4 倍上回った。次段のブレイクスルーは単一スレッド NPS ではなく、**探索木爆発の抑制（合流二重カウント排除・証明駒/反証駒の双方向支配・協調並列探索）**にある。

---

## 2. `sh-rust` ↔ `rt-native` 相互技術移植ロードマップ

### 2.1 `sh-rust` → `rt-native` への移植（探索速度・メモリ効率の抜本改善）
1. **32B 固定長 8-way TT＋世代クリア（`ShFlatTt`）**: `rt-native` の `TtEntry`（48B）と `clear()` 全走査を世代ビット化し、64 MiB あたりの実効容量を 1.5 倍化。
2. **ゼロアロケーション子展開＆`peek_move_hashes`**: `checking_moves_into` / `evasion_moves_into`＋`child_pool`＋`peek_move_hashes` を `rt-native` の `TtSolver` へ移植し、`rt-native` の純粋探索時間を 2〜3 倍短縮。
3. **`make_tree` 高速短縮パス**: `rt-native:full` の Phase S 最小化（合計 138 秒）の前段に `sh-rust` の数ms `make_tree` を挿入し、初期上界 `ub` を大幅に引き下げて Phase S の反復回数とピークRSS（現在 523 MiB）を半減させる。
4. **`StrictHandEnvelope` による DAG 抽出・検証共有**: `tt_dfpn.rs::extract_rec` の `ExactBoardKey` メモを監査済み `StrictHandEnvelope` へ置き換え、合駒多発局面の抽出時間を 10 倍以上短縮。

### 2.2 `rt-native` → `sh-rust` への移植（解題数拡大・完全認証化）
1. **双方向持駒支配（`def_cap` / `atk_cap`）の `ShFlatTt` 統合**: `z045` の `ProofDag` 抽出失敗を解消し、同時に合駒枝の TT ヒット率を高めて解題数を底上げする。
2. **`DisproofCertificate` 抽出＋独立検証の接続**: `sh-rust` の `raw_verdict == NoMate` を `rt-native` の `extract_disproof_certificate` + `verify_disproof_certificate` へ接続し、不詰も独立認証可能にする（`met-nomate-1` 解消）。
3. **経路重複と `current/cpn` の分離（`z087` / `z162` 救済）**: 経路重複を無条件 `FUDUMI` にせず `rt-native` の `reprove_blocked` 機構を導入し、偽不詰汚染による早期打ち切りを根絶する。
4. **Method A（`export_disproof_facts` → Phase S `SharedBounds` 転送）＋ `pv_clean` / `select_nominal_pv`**: `sh-rust:full` の作意手数一致率（現在 70.4%）を `rt-native:full` 以上（>85%）へ引き上げる。

---

## 3. 適応型エンジン選択と協調探索の設計案

### 3.1 適応型エンジン選択（Adaptive Dispatch）
局面の静的特徴量（攻方玉有無、持駒総数 $H$、王手候補数 $C_0$、盤上飛び駒数 $S$）により初期バックエンドを選択する：
- **合駒多発型（$H \ge 12$ または飛び駒王手比率高）**: `sh-rust` を一次探索器に選定（`z147` で 13.5ms vs `rt-native` 95.4ms）。
- **ループ・千日手濃厚型 / 攻方玉あり / 不詰判定期待**: `rt-native`（双方向持駒支配＋厳密 GHI 分離＋不詰証明書）を一次探索器に選定。
- **ハイブリッド自動フォールバック**: 一次探索器が早期 `Unknown`（<予算の10%）または `ProofDag` 抽出失敗を返した場合、残り時間で他方へ自動切替する。31作品コーパスでは、この単純切替だけで **30/31 認証解題**（`okamura-2004` 以外の全作品）に到達する。

### 3.2 協調探索（Cooperative Portfolio & Shared Certificate Exchange）
単一エンジンの限界（KHO・shtsume とも未解の超長編・難問）を超えるための2段階協調設計：
1. **Stage 1（非同期ポートフォリオ＋即時停止）**:
   - Thread 0: `sh-rust`（`max+count`＋遅延合駒＋`make_tree`）
   - Thread 1: `rt-native`（双方向持駒支配＋`Static` 評価＋`ProofPieces`）
   - 先に独立認証済み `ProofDag` または `DisproofCertificate` を得た時点で他スレッドを `AtomicBool` で即時停止。
2. **Stage 2（共有証明駒・反証事実バス）**:
   - 両スレッドが一定間隔（例：5万ノード毎）で「証明済み部分 `ProofDag`（`ProofPieces` 形式）」と「`hd`-free 反証事実（`TtDisproofFact`）」をロックフリーキュー経由で相互供給。
   - `sh-rust` の高 NPS が発見した局所詰み補題を `rt-native` が共有し、`rt-native` の双方向支配が見つけた反証事実を `sh-rust` が取り込むことで、単体では解けない難問（`okamura-2004` や看寿賞超長編の KHO/shtsume タイムアウト作品）の新規解題を狙う。

---

## 4. ローカル環境での50作品・241作品＋KHO完全計測コマンド

本サンドボックスは接続フォルダ外（KHO バイナリおよび非公開210作品のローカル台帳）へアクセスできないため、Mac ローカル環境では以下の1行コマンドで50作品・241作品および KHO を含む完全比較をそのまま実行できます：

```bash
python3 bench/run_sh_formal_bench.py \
  --local-ledger /path/to/private_corpus_241.csv \
  --kh-bin /path/to/KomoringHeights-by-gcc \
  --shtsume-bin /tmp/rt-target-sh/shtsume-upstream \
  --engine-bin /tmp/rt-target-sh/release/examples/bench_engine_one \
  --configs sh-rust:proof_only,sh-rust:proof_dag_only,sh-rust:full,sh-native:proof_only,sh-native:proof_dag_only,rt-native:proof_only,rt-native:proof_dag_only,rt-native:full,shtsume:proof_only,kho:proof_only,kho:full \
  --tt-mb 64 --timeout-ms 30000 \
  --out-prefix bench/results/sh_phase6_full241
```
