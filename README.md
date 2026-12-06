# rust-tsume

Rustで書かれた詰将棋ソルバー。df-pn（proof-number / disproof-number）探索を中核に、長手数の詰将棋を「誤判定を出さない」ことを最優先で解く。

設計の中心は健全性にある。判定は詰み（Mate）／不詰（NoMate）／未証明（Unknown）の三値で、予算切れや証明できていない状態を不詰と偽ることは決してしない。性能の指標は探索ノード数ではなく、健全性を保ったままの壁時計時間と解題率である。

## 研究ミッション

本プロジェクトの正本は [`MISSION.md`](MISSION.md)。詰み手順の発見だけでなく、**正解の根拠を証明し、説明し、独立に検証できること**を求解完了とみなす。速度のために健全性を犠牲にしない。作意を一意に決定できない場合は曖昧性を明示する。実測・数学的証明・仮説・芸術的解釈を区別する。

## 特徴

- **df-pn探索**：局面グラフの共有、末端推定（限定探索による証明数・反証数の初期値）、遅延展開、優越関係による反証の移転
- **検証済みTTエンジン（既定）**：固定メモリ8-way TT の df-pn+ で、Mate/NoMate は独立リプレイ検証済みの証明書（`ProofDag` / `DisproofCertificate`）を伴う。`RT_TT_ENGINE=0` で legacy エンジンに切り替え
- **無駄合の意味論**（`SEMANTICS.md`）：無駄合排除／無駄合許容の2モード。合駒は、合駒とその捕獲の対が基準値を保存するかどうかで無駄合と有効合（中合）に分類し、有効合は手数に数えて手順に残す
- **証明書**：詰みの証明を全応手を列挙したAND/OR木として構築し、探索を使わない独立チェッカーで検証できる（`src/proof.rs`）。証明駒による証明の再利用にも対応（`src/proofpieces.rs`）
- **作意照合**（`--sakui`）：作意手順が無駄合込みで詰むこと、他の受けがすべて詰むこと、攻め方の別手に余詰がないことを照合する
- **独立オラクル**（`src/oracle.rs`）：最小不動点による小規模局面の判定。探索との差分テストで誤判定を探すために使う
- **USIエンジン**：将棋GUIから詰将棋エンジンとして利用できる
- **KIF対応**：KIFファイルから作意手順を読み、USI形式の手順へ変換できる

## ビルドとテスト

```sh
cargo build --release
cargo test
```

変更時の品質ゲート：

```sh
cargo fmt --check
cargo clippy -- -D warnings
cargo test            # debug
cargo test --release
```

## 使い方

### CLI

```sh
# AND/ORソルバーで解く（既定は無駄合排除モード、--max-plies の既定は9）
cargo run --release -- "<SFEN>" --max-plies 19

# df-pnで解く（--node-limit の既定は2,000,000）
cargo run --release -- "<SFEN>" --dfpn

# 証明のみ（最短化と無駄合除去を行わない。--dfpn を含む）
cargo run --release -- "<SFEN>" --proof-only

# 証明から説明を生成（全応手つきの木。--dfpn を含む）
cargo run --release -- "<SFEN>" --dfpn --explain

# 作意照合
cargo run --release -- "<SFEN>" --sakui "<USI形式の作意手順>"

# KIFの作意をUSI手順に変換
cargo run --release -- --kif-to-usi <KIFファイル>
```

### USIエンジン

引数なし（または `usi`）で起動するとUSIモードになる。

```
usi
isready
position sfen <SFEN>
go mate 60000
```

探索は `go mate`（ミリ秒）／`go depth`／`go nodes` に対応する。応答は `checkmate <手順>`、`checkmate nomate`（不詰の証明ができた場合のみ）、`checkmate timeout` のいずれかで、未証明を nomate と返すことはない。`USI_Hash`（MiB）は検証済みTTエンジンのテーブルサイズで、優先順位は **`USI_Hash` > `RT_TT_MB` > 既定 64MiB**。`USI_Hash` は `setoption` で設定する。

### 環境変数（実験・研究用）

既定挙動は環境変数で切り替えられる。いずれも未設定時の既定値で動くため、通常利用では不要。研究用の `RT_BENCH_*` / `RT_STAGE_*` はベンチ・examples 側の設定で、`bench/README.md` を参照。

| 変数 | 既定 | 意味 |
| --- | --- | --- |
| `RT_TT_ENGINE` | `1` | `0` / `false` で legacy エンジンに切り替え。既定は証明書検証付き TT |
| `RT_TT_MB` | `64` | TT サイズ（MiB）。USI では `USI_Hash` が優先 |
| `RT_EST_MODE` | `legacy` | 末端推定モード（`legacy` / `static` / `adaptive`） |
| `RT_EST_DEPTH` | `3` | 末端推定の深さ |
| `RT_EST_BUDGET` | `1200` | 末端推定のノード予算 |
| `RT_EST_LAZY` | `0` | `1` で末端推定を遅延実行 |
| `RT_DELAYED_INTER` | `1` | `0` / `false` で合駒の遅延展開を使わない |
| `RT_AGG_MAXCOUNT` | `1` | `0` / `false` で TT エンジンの pn/dn 集約を古典的な合計に戻す（既定は shtsume 型の max＋未確定子数−1） |
| `RT_KEEP_PROOFS` | `1` | `0` で証明 DAG を保持しない |
| `RT_ROOT_REBUILD_NODES` | `50000` | ルート再構築のノード上限 |
| `RT_ROOT_REBUILD_MS` | 無制限 | ルート再構築の時間上限（`none` で無制限） |
| `RT_DFPN_PROFILE` | 未設定 | 設定すると探索プロファイルを stderr に出力 |

## ベンチマーク

`bench/` に計測基盤（`run_matrix.py`）があり、コア作品 z076・z027・z147・z206・z010 を対象に推定設定などを再現可能な条件で比較する。使い方は `bench/README.md` を参照。

## ドキュメント

- `DESIGN.md` — 設計判断と計測記録
- `SEMANTICS.md` — 手数・無駄合・中合・余詰などの定義
- `ROADMAP.md` — 実装計画
- `LONG_MATE_ROADMAP.md` — 長手数解題の計画
- `GHI.md` — Graph History Interaction（履歴依存局面と千日手）の整理
- `AGENTS.md` — 開発の不変条件と進め方
- `docs/research/` — 各研究サイクルの記録

## 目標

共通の研究ゴールは GitHub Issue #7 が正本。健全性を保ったまま、公平な実測で KHO・shtsume を超える汎用エンジンを目指す。段階は、第1段階 z206（作意43手）の完全解題、『驚愕の曠野』59手詰、100手超、200手超と進む。

## 開発の進め方

変更は機能ブランチから `main` への Pull Request で入れる（`main` はブランチ保護の対象）。各作業は独立したコミットにし、テスト結果とともに記録する。具体的な不変条件は `AGENTS.md` に従う。

## ライセンス

- **ソースコード**（`src/`, `tests/`, `examples/`, ビルド設定）: MIT または Apache-2.0 のデュアルライセンス（[`LICENSE-MIT`](LICENSE-MIT), [`LICENSE-APACHE`](LICENSE-APACHE)）。利用時はいずれかを選択できる。ライセンスの選択は著作権者（Kotaro Ataka）による。
- **第三者作の詰将棋作品・局面データ**（`bench/`, `docs/research/`, `results_foundation/` の一部）: 本プロジェクトのライセンス対象外。権利は各作者・出典元に帰属する。詳細と出典は [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) を参照。
