# Neon R&D Report: shtsume (SH) Phase SH-0 ～ SH-4 調査・移植・比較検証

Date: 2026-12-05
Author: Neon (Principal Implementation Researcher, `attaka/rust-tsume`)
Base Commit (`origin/main`): `bb2294f` (`Merge pull request #165 from attaka/feat/pv-selection-modulo`)
Branch: `feat/sh-engine-phase0-3`

## 1. 移植元メタデータ・ライセンス・ビルド条件

- **Repository**: `https://github.com/hkijin/shtsume`
- **Target Version**: `v1.2.7e`（公開リポジトリの最新 `HEAD` と一致）
- **Commit SHA**: `c48a8fa` (`1.2.7e`)
- **License**: MIT License（原文を `third_party/shtsume/LICENSE` および `THIRD_PARTY_NOTICES.md` へ完全保持）
  - Copyright (c) 2022-2025 棋人(Hkijin)
- **Hardware / OS**: Apple M2 (8-core arm64), macOS, 8 GiB RAM
- **Compiler & Flags**:
  - C (`shtsume` / `sh-native`): `Apple clang version 21.0.0` (`cc -std=c11 -O3`, ARM64 NEON `__ARM_NEON__` 有効)
  - Rust (`rust-tsume` / `sh-rust`): `rustc 1.100.1` (`--release`, `opt-level = 3`)
- **Benchmark Conditions**: Single-threaded, TT = 64 MiB, timeout = 15s (Phase SH-1 CLI) / 5s (Phase SH-2/3 in-process 3-way), `bench/foundation/corpus.tsv` (18 works).

## 2. Phase SH-0: shtsume ソースコード完全分析と rt 対応表

`shtsume` v1.2.7e は全 16,363 行（C11、主要 13 ファイル）。モジュール・構造体・技術要素ごとに `rust-tsume` (`rt`) との対応と 5 分類を整理した。

分類凡例: (1) rtに既に存在 / (2) rtよりSHの実装が優れている / (3) rtに存在しない / (4) SHの健全性について追加検証が必要 / (5) 移植対象外

| 領域 | SH 実装（ファイル / 構造体 / 関数） | rt 対応箇所 | 分類 | 技術評価・差分 |
| :--- | :--- | :--- | :---: | :--- |
| **集約方式** | `shtsume.c`: `proof_number` / `disproof_number` (`max + count`) | `tt_dfpn.rs`: `agg_maxcount` | (1) | rt 側へ移植済み。ただし SH は子閾値も `th_pn - pcnt` / `th_dn - dcnt` を使用（rt は古典的スラック移譲） |
| **初訪プローブ** | `shtsume.c:470`: `list->search ? next->pn + 1 : 1` | なし | (3) | OR ノードの未探索子をまず `pn=1` で浅く探り、即詰み・単純不詰を安く回収 |
| **距離ベース初期 pn** | `shtsume.c:371`: `max(pn, g_distance[king][dest])` | `tt_dfpn.rs`: `static_eval_and_post` | (2) | SH は O(1) テーブル参照のみで近接王手優先。rt の静的評価より遥かに軽量 |
| **3階層TT＋スラブ管理** | `ntbase.c`: `zfolder_t`(24B) → `mcard_t`(24B) → `tlist_t`(16B) + `zpool`/`mpool`/`tpool` + GC (`protect`) | `tt_dfpn.rs`: 8-way 固定クラスタ `TtTable` | (2) | SH は盤面 `zkey` 配下に複数 `mkey`（優越・劣等）と深さ別 `tlist` を動的保持し、GC で玉方詰み・浅い不明を優先解放 |
| **O(1) キー前進参照** | `nbase.c`: `sdata_key_forward` | `tt_dfpn.rs`: `make_move`/`unmake_move` | (2) | TT 参照フェーズでは盤面・利きを更新せず `zkey`/`mkey`/`turn`/`count` のみ差分更新 |
| **盤面・利き表現** | `shogi.h`, `bitboard.c`: 4方向回転BB (`bb`/`vbb`/`rbb`/`lbb`, NEON `uint32x4_t`) + 常駐 `effect[2]`/`pinned[81]` | `board.rs`, `movegen.rs`: `u128` 占有BB + 都度利き計算 | (2) | SH は 128-bit NEON 演算と利き・ピン常駐により応手/王手生成が高速 |
| **合駒の直列縮退** | `nevasion.c`, `shtsume.c`: `mlist_t` 鎖（代表1手のみ展開し、詰み確定時に次を展開）、`ryuma_flag` 縮退 | `dfpn.rs`: `build_delayed_evasions` | (2) | SH は龍馬王手の利き無し中合や同筋合駒を `mlist` に畳み込み、展開ノード数を大幅削減 |
| **生成時無駄合除外** | `nevasion.c`, `ntbase.c`: `invalid_drops`, `valid_next`, `valid_long`, `cross_point_check` | なし（探索後 `mudaai.rs` フィルタ） | (3)(4) | `z147` で 120倍高速化の主因。ただし健全性未証明かつ下記バグあり、独立認証必須 |
| **GHI/ループ不詰** | `shtsume.c:616`: `pn >= PRE_PROOF_MAX-1 && dn == 1` → 即 `NoMate`；`pn > PRE_PROOF_MAX` / `dn > PRE_DISPROOF_MAX` 縮退 | `tt_dfpn.rs`: `META_HD` + `DisproofCertificate` | (4) | SH はヒューリスティックに不詰確定するため **不健全リスク**。rt では不詰を無条件採用不可 |
| **作意導出 (`make_tree`)** | `shtsume.c`: `make_tree_or/and` (2パス), `bns_plus_or/and`, `inc`/`nouse` 駒余り優先 | `shortest.rs` + `pv_clean.rs` | (2)(4) | SH は既存証明木上の浅い未探索枝 (`pn < 4`) のみ再探索して数msで作意手数を回収。rt の Phase S 厳密最小化は 5〜9秒を要する |
| **USI/GUI・KIF出力** | `usi.c`, `nusi.c`, `dtools.c`, `ndtools.c` | `usi.rs`, `kif.rs` | (5) | rt 既存モジュールを使用 |

### Phase SH-0 で発見した上流 `shtsume` v1.2.7e の実装バグ・健全性問題

1. **後手攻め時のコピーペーストバグ（4箇所）**:
   - `ntbase.c:553` (`invalid_drops` 先手玉番): `//GRY` ブロックで `EFFECT_TBL(dest, SUM, ...)` と `BB_GUM` を重複参照しており、後手龍の利きを見落とす。
   - `nevasion.c:1278` (`valid_next` 先手玉番): `//SHI,SRY` ブロックで `BB_SRH` でなく `BB_GRH` を参照。
   - `nevasion.c:1717` (`valid_long` 先手玉番): `//SHI` ブロックで `BB_SHI` でなく `BB_GHI` を参照。
   - `nevasion.c:838` (`move_to_dest_t` 先手玉番): `S_BOARD(sdata, src) == GTO`（正しくは `STO`）。
2. **ヒューリスティック不詰判定**: `shtsume.c:616` の `list->tdata.pn >= PRE_PROOF_MAX-1 && list->tdata.dn == 1` で無条件に `dn = 0`（不詰）を書き込むため、証明書なしの不詰判定は rt の健全性契約に違反する。
3. **非王手・双玉・異常局面**: `is_sdata_illegal` は相手玉に既に王手がかかっている局面（`edge_double_king`）をエラー終了する。

## 3. Phase SH-1: 同一条件ベースライン計測（foundation 18作品）

生データ: `bench/results/sh_phase1_foundation18.csv`（64 MiB TT / 15s 上限 / Apple M2）

| 作品 | SH v1.2.7e (ver/ply/nodes/ms/RSS) | rt-ProofOnly (ver/ply/ms/RSS) | rt-Full (ver/ply/ms/RSS) |
| :--- | :--- | :--- | :--- |
| `z076` | mate / 3p / 1,307n / 26ms / 74.9M | mate / 9p / 9ms / 43.5M | mate / 3p / 31ms / 140.1M |
| `z147` | mate / 7p / 28,352n / **38ms** / 74.9M | mate / 29p / **4,591ms** / 212.4M | mate / 7p / **9,054ms** / 509.3M |
| `z027` | mate / 11p / 683,256n / 548ms / 74.9M | mate / 11p / **203ms** / 43.9M | mate / 11p / 7,727ms / 323.6M |
| `z010` | mate / 19p / 7,623n / 24ms / 74.9M | mate / 21p / **12ms** / 43.6M | mate / 19p / 5,212ms / 188.6M |
| `muso_030` | mate / 7p / 1,276n / 20ms / 74.9M | mate / 29p / **11ms** / 43.5M | mate / 29p / 7,843ms / 186.1M |
| `z206` | mate / 43p / 108,048n / **95ms** / 74.9M | mate / 53p / 514ms / 45.8M | mate / 43p / **9,296ms** / 295.0M |
| `okamura-2004` | unknown / 15,048ms / 74.9M | unknown / 15,000ms / 43.6M | unknown / 15,000ms / 43.6M |
| **18作品合計（`okamura`除）** | **947 ms** (プロセス起動込) | **5,380 ms** | **39,864 ms** |

### 高速性要因の定量分離

1. **純粋詰み証明速度（合駒少）**: `rt-ProofOnly` は `z027` (203ms vs 548ms), `z010` (12ms vs 24ms), `muso_030` (11ms vs 20ms) で既に SH 同等以上。
2. **合駒多発局面（`z147`, `z206`）**: SH が `z147` で **120倍** 高速（38ms vs 4,591ms）。主因は `invalid_drops`＋`mlist` 縮退による探索空間削減。
3. **詰み後処理（`rt-Full` vs SH）**: `rt-Full` は `okamura` 除外合計で **39.9秒**（SH の **42倍**）。ボトルネックは Phase S 厳密最小化と `ProofDag` 膨張によるメモリ増（`z147` で 509 MiB）。

## 4. Phase SH-2 / SH-3 / SH-4: 3方式統一バックエンド実装と実測比較

`src/engine.rs` に統一バックエンド（`RtNative` / `ShNative` / `ShRust` / `Hybrid`）を実装し、既定エンジンを変更せず同一プロセス内で比較した（生データ: `bench/results/sh_phase2_3way_foundation18.txt`、64 MiB TT / 5s 上限 / 全詰み判定は独立リプレイ検証済み）。

| 作品 | `sh-native` (C FFI + 独立検証) | `sh-rust` (純Rust忠実移植 + 独立検証) | `rt-native-PO` (既存TT + 証明書検証) |
| :--- | :--- | :--- | :--- |
| `z076` | mate / 3p / 1,307n / 10.5ms | mate / 9p / 875n / **1.8ms** | mate / 9p / 279v / 9.2ms |
| `toybox_01` | mate / 3p / 553n / 4.2ms | mate / 3p / 174n / **0.3ms** | mate / 3p / 76v / 1.2ms |
| `z147` | mate / 7p / 28,352n / **22.9ms** | mate / 29p / 232,332n / **306.2ms** | mate / 29p / 65,422v / 4,529.4ms |
| `z027` | mate / 11p / 683,256n / 514.3ms | mate / 11p / 426,176n / 886.7ms | mate / 11p / 53,911v / **196.4ms** |
| `toybox_03` | mate / 11p / 2,451n / 4.8ms | mate / 11p / 445n / **0.8ms** | mate / 11p / 649v / 2.9ms |
| `z010` | mate / 19p / 7,623n / **8.6ms** | mate / 19p / 6,444n / **10.3ms** | mate / 21p / 1,890v / 9.0ms |
| `muso_030` | mate / 7p / 1,276n / 3.9ms | mate / 29p / 1,770n / **2.1ms** | mate / 29p / 920v / 8.9ms |
| `z206` | mate / 43p / 108,048n / **76.2ms** | mate / 53p / 934,449n / 1,643.4ms | mate / 53p / 163,869v / 508.3ms |
| `okamura-2004` | unknown / 5,936,679n / 5,003.6ms (**1.19M NPS**) | unknown / 2,782,208n / 5,000.1ms (**556k NPS**) | unknown / 1,834,112v / 5,000.1ms (367k v/s) |
| **検証済詰み / 合計時間（`okamura`除）** | **10/10 / 660 ms** | **10/10 / 2,851 ms** | **10/10 / 5,269 ms** |

### 方式比較と採用方針の現時点所見

- **方式A (`sh-native`)**: プロセス起動コスト除去後、10題合計 **660ms**（`rt-native-PO` 比 **8.0倍**、`rt-Full` 比 **60倍**）。対照群および高速候補生成器として極めて優秀。ただし C グローバル状態（`Mutex` 必須）・不詰ヒューリスティック・後手攻めバグがあるため、**独立認証ゲート配下の候補生成／研究対照群**として位置づけるのが最適。
- **方式B (`sh-rust`)**: 初期移植（安全 Rust のみ・ヒューリスティック無・`HashMap`/`Vec` 使用）の時点で既に **`rt-native-PO` 比 1.85倍高速**（`z147` は **14.8倍高速**）、`okamura-2004` で **556k NPS**（C 版の 47%）を達成。
- **残る性能差（`sh-rust` 2,851ms vs `sh-native` 660ms）の内訳**:
  1. **探索ノード数（約 8倍差 in `z147`/`z206`）**: 合駒の `mlist` 直列縮退＋健全な無駄合候補縮退（候補生成側で遅延展開し、証明時は全合法応手を検証）が未実装。
  2. **1局面あたり処理速度（2.1倍差: 556k vs 1.19M NPS）**: `HashMap` + `Vec` アロケーションをスラブプール／固定クラスタ化＋O(1) キー前進参照＋ビットボード最適化すれば C 版同等〜超えが現実的。
- **Phase SH-4 健全性担保**: `sh-native`・`sh-rust` ともに `verify_independently = true` 時は `verify_pv` / `verify_pv_excl` を通過した詰みのみ受理し、未証明の `NoMate` はすべて `Unknown` へ降格（誤判定 0 件）。

## 5. 次の実装タスク（Phase SH-4 深化 ～ SH-6）

1. **SH 証明木 → `ProofDag` 変換＋全応手独立認証（Phase SH-4）**: 現在は単一 PV リプレイ検証まで接続済み。次は `sh-native` / `sh-rust` の TT から完全 `ProofDag` を抽出し、`check_proof_dag_for_controlled` + `verify_proof_dag_covering` で全玉方応手を証明する経路を構築する。
2. **`sh-rust` への合駒直列縮退＋`make_tree` 移植＋スラブTT化（Phase SH-5）**: `z147` / `z206` のノード数を 8倍削減し、`okamura-2004` の NPS を 1.2M+ へ引き上げる。
3. **50作品・241作品コーパス（ローカル台帳）での正式計測（Muse 連携）**および REQ-008（`z147` 解説完走）への接続（Phase SH-6）。
