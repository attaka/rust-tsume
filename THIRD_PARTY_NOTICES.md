# Third-party notices / 第三者由来データについて

本リポジトリの**ソースコード**（`src/`, `tests/`, `examples/`, および `Cargo.toml` などのビルド設定）は、
著作権者 Kotaro Ataka が選択した **MIT OR Apache-2.0** のデュアルライセンスで提供される
（`LICENSE-MIT`, `LICENSE-APACHE`）。利用時はいずれかを選択できる。

このライセンスは、以下に挙げる**第三者作の詰将棋作品・局面データには適用されない**。
それらの権利は各作者・出典元に帰属する。

## 第三者データの扱い

| パス | 内容 | 状態 |
| --- | --- | --- |
| `bench/corpus/corpus.csv` | 看寿賞作品などの書誌台帳（作品名・作者・出典 URL・計測記録） | 利用条件未確認の作品の SFEN は台帳から除外済み。書誌情報は事実の記録。 |
| `bench/*.tsv`, `bench/foundation/*` | ベンチマーク用の SFEN 局面 | 一部は第三者の詰将棋作品。本プロジェクトのライセンス対象外。 |
| `docs/research/**` | 研究ノート・実験ログ | ノートは本プロジェクトの著作。引用された作品・局面は各権利者に帰属する。 |
| `results_foundation/**`, `bench/results/**` | 計測結果とログ | 計測は本プロジェクトによるもの。埋め込まれた局面データは上記に準ずる。 |

## 出典と既知の状態

- **mate-engine-test 由来のテスト局面6件**: MIT License（再配布可）。
- **看寿賞受賞作品**（全詰連 <https://zentsumeren.web.fc2.com/> の作品別一覧表・公開 KIF）:
  サイトに明示的なライセンス表示がないため「利用条件未確認」。
  `bench/corpus/README.md` の方針に従い、配布用台帳からは SFEN を除外している。
  ベンチマーク用ファイルに残る局面は研究・評価目的で保持しているもので、
  再配布や商用利用の可否を本プロジェクトが保証するものではない。
- **KHO（KomoringHeights）fork**: GPLv3。本リポジトリには同梱していない（外部バイナリとして参照）。
- **shtsume** (`third_party/shtsume/`, `v1.2.7e`, commit `c48a8fa`, <https://github.com/hkijin/shtsume>):
  MIT License, Copyright (c) 2022-2025 棋人(Hkijin)。ライセンス原文は `third_party/shtsume/LICENSE` に保持。`--features sh-native` 有効時のみリンクされる研究・比較用バックエンドであり、crates.io 配布物には含めない。

## 削除依頼

第三者データの掲載に問題がある場合は、Issue またはリポジトリオーナーへの連絡で削除する。

## 配布物（crates.io パッケージ）

`Cargo.toml` の `include` により、`cargo package` が生成する配布物には
`src/`、`README.md`、ライセンスファイル、本通知のみを含める。
`bench/`, `docs/`, `results_foundation/` は配布物に含まれない。
