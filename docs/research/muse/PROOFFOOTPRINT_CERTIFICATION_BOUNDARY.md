# ProofFootprint 独立認証境界適合：棚卸しと移植・差分検証の結果

- 対応課題： Issue #36（統合管理）の後続候補「ProofFootprint の研究継続（独立認証境界適合）」。旧優先順位の第4項。
- 位置づけ： 本書は棚卸しと、最も小さい確実な一歩（現行 main への移植＋検証済み境界経由の差分検証）の記録である。footprint を solver へ配線する作業は含まない。
- 基点： main `e81b0d10`。

## 1. 棚卸し

### 1.1 ProofFootprint の定義（PR #15 Step 5.2、`src/footprint.rs`）

部分盤面の詰み証明の依存記述子と、その再利用機構である。

- `Footprint`： 証明が依存する盤面マスク（`mask: u128`）、攻め方の必要持駒の下限（`proof_hand`）、受け方の持駒の上限（`max_and_hand`）、受け方の歩の筋に関する要求（`req_and_pawn_files`）、攻め方の歩の筋の禁止（`no_or_pawn_files`）からなる記述子。
- `extract_footprint_from_dag`： 検証済みの `ProofDag` を走査し、詰み葉（`Mated`）での閉包マスク計算（`and_node_closure_mask`： 王手の射線、玉の逃げ道の封鎖、受け方の到達可能性、ピンの健全性）と、OR／AND ノードでの逆伝播によって `Footprint` を抽出する。
- `ProofLemma`： `Footprint` を特定局面の実駒へ束縛したもの。`matches(board)` は「マスク内の盤面が完全一致し、持駒条件と歩の筋条件を満たすか」を判定する純粋な局面述語である。
- `LemmaTable`： `(攻め方の色, 受け方玉の位置)` でバケット化した lemma のキャッシュ。

設計上の保守性として、次が組み込まれている： 攻め方に玉がある局面（双玉）は抽出・束縛とも拒否、歩を打つ手は逆伝播で拒否（打歩詰め回避）、マスク占有が上限（48マス／36駒）を超える証明は `invalid` を返す。

### 1.2 実装状態

- 実装は Draft PR #15 のブランチにのみ存在し、**main には未収載**である。PR #15 内ではライブラリとテストのみで、solver 本体への配線はない。
- Stage 6 ツリーには `TtSolver` への配線版が存在する（`RT_TT_LEMMAS`／`RT_TT_LEMMAS_ADAPTIVE`、既定 OFF）。OR ノードで lemma がヒットすると、TT へ `Proven` エントリを直接ストアし、そのノードを証明済みとして返す（Stage 6 `tt_dfpn.rs`）。また抽出には TT の `Proven` エントリを辿る `extract_footprint_from_tt` を使う。
- 評価の経緯： 統合研究では「Muse C9–C11 条件を満たす検証済みプリミティブとして保持」とされた（`docs/integration/architecture_target.md`）。一方で L1 計測では Footprint の性能前提は支持されず（Issue #36 コメント 7342624342）、Stage 6／L2 評価では「LemmaTable／ProofFootprint は優先順位4の研究トラック（独立認証境界への適合が先）」と判定された（同 7353921195）。
- 過去の統合試行では、ライブラリ自体は統合 main へコンパイル可能だったが、検証テストが旧 API（`tt_dfpn::TtVerdict` と private な `solve`）に依存してコンパイルできず、テストの境界適合が後続候補になっていた（同 7344081125）。

### 1.3 現行 main の独立認証境界

- 生の TT 探索の判定は `TtRawVerdict` と改名され「未検証」と明示された。既定ビルドでは公開入口から生判定を確定判定として取得できず、`solve_unverified` は feature `research-tt-raw` でゲートされる（finding F5）。
- 確定判定の唯一の入口は `TtSolver::solve_verified` で、`TtVerifiedVerdict::Mate` は独立検証（`check_proof_dag_for_controlled` ＋ `verify_proof_dag_covering`）を通過した `ProofDag` を同梱し、`NoMate` は TT を参照しない独立検証 `verify_disproof_certificate` を通過した `DisproofCertificate` を同梱する。認証に失敗した確定主張は `Unknown` へ降格される。

### 1.4 Stage 6 配線が境界と衝突する点

Stage 6 の配線は、lemma ヒットした部分木について `ProofDag` を構築せずに「証明済み」を伝播させる。これは現行境界の原則（確定判定は独立検証済みの証明書を伴う）とは両立しない。さらに抽出源が TT エントリである点も、証明書ではないものを証明の根拠に使う形になっている。したがって Stage 6 配線をそのまま main へ移植することは適合にならない。

## 2. 適合条件（何を満たせば「独立認証境界に適合」と言えるか）

- **F1（結論の経路）**： footprint 由来の結論が確定判定になるのは、独立検証器が受け入れた証明書（`ProofDag`／`DisproofCertificate`）を伴う場合に限る。lemma ヒット単独で `Proven` を TT へ刻む、あるいは探索ノードを証明済みとして打ち切る配線は不適合。
- **F2（抽出源）**： lemma は独立検証を通過した `ProofDag` からのみ抽出する。TT エントリを辿る抽出は、そのエントリの証明自体が認証されていない限り抽出源にしない。
- **F3（適合方式の選択）**： 適合は次のいずれかで達成する。(a) ヒューリスティクス専用化（ヒットは手の順序付けや推定への利用に限り、証明済みの伝播には使わない）。(b) 認証時の再証明（lemma で得た候補を、lemma を無効化した再探索で本物の `ProofDag` 化し、通常の認証を通す）。(c) lemma 対応の証明書形式と検証器の拡張。**(c) は健全性に関わる設計判断であり、独立レビューなしに進めない。**
- **F4（適用判定の再現可能性）**： `matches()` は TT・探索履歴に依存しない純粋な局面述語であること（現行実装は満たす）。経路依存の証明からは抽出しないこと。検証済み `ProofDag` は局面ベースで独立検証されるため、そこからの抽出はこの条件を満たす。
- **F5（適用範囲の明示と保守性）**： 双玉の拒否、打歩の拒否、マスク上限超過時の `invalid` など、扱わない範囲では使わない側に倒れる現行の挙動を維持し、範囲を文書に明示すること。

## 3. 未解決の健全性論点

- **U1**： マスク閉包（`and_node_closure_mask` 等）の正しさは工学的主張であり、裏付けは変異ファジングによる実験的支持であって数学的証明ではない（§4 の結果もこの範囲）。
- **U2**： `no_or_pawn_files` は現行の抽出では常に 0 で、生成側が未配線である。`matches()` は非ゼロ時に強制するが、その分岐は現状では到達しない。使う場合は生成側の実装と検証が別途必要。
- **U3**： `LemmaTable::store` の優越による棄却と追い出しは、残る lemma の集合（＝性能）にのみ影響し、`matches()` の健全性には影響しない。ただし性能優位そのものは未確認である（§1.2 の L1 計測の経緯）。
- **U4**： Stage 6 の `extract_footprint_from_tt` は訪問済み判定に `board.hash`（ハッシュのみの同一性）を使う。再訪時に `invalid` を返すため方向は保守的だが、F2 の観点で抽出源として不適である。
- **U5**： 双玉局面は全面的に拒否される。これは不健全性ではなく適用範囲の制限だが、実戦型局面への適用を議論する際の前提になる。

## 4. 今回の一手：現行 main への移植と検証済み境界経由の差分検証

### 4.1 実施内容

- `src/footprint.rs`（PR #15 のもの）を main `e81b0d10` へ**無修正で移植**し、新 feature `research-footprint` でゲートした（`pub mod footprint` は feature 有効時のみ）。既定ビルドへの影響はない。
- `tests/footprint_tests.rs` を現行境界へ適合させた。PR #15 原版は生判定（`TtSolver::solve`／`TtVerdict::Mate`）で転用主張を検査していたが、適合版は次を要求する：
  - ファザー： lemma にマッチした変異局面について、`solve_verified` が `TtVerifiedVerdict::Mate` を返し、同梱された `ProofDag` が `check_proof_dag_for_controlled` を再通過すること。
  - 二歩の負対照： 歩を取り除いた局面について `TtVerifiedVerdict::NoMate` を返し、同梱の `DisproofCertificate` が `verify_disproof_certificate` を再通過すること。
  - その他の負対照（マスク内の駒の除去、`max_and_hand` 違反、打歩の拒否、双玉の拒否）は原版どおり。

### 4.2 結果（実測）

- ライブラリは現行 main に対して無修正でコンパイルできた。clippy 警告なし、追加・変更ファイルに fmt 差分なし。既定 feature の全ターゲットもコンパイル成功（feature ゲートの隔離を確認）。
- テスト 3 件合格（`cargo test --release --features research-footprint --test footprint_tests`）：
  - `footprint_soundness_fuzzer_positive_240_plus_mutations`： **変異 270 件全て**が検証済み境界を通過した（`FOOTPRINT_FUZZ_PASSED total_mutations=270`）。対象は toybox 3 件・z027・z010・muso_030・pin_and_nifu。
  - `footprint_negative_controls_and_guards`： 全ての負対照が期待どおり（マッチ拒否／検証済み NoMate）。
  - `footprint_extraction_metrics_report`： OR ノード 64 サンプルあたりの有効 lemma 数と平均値 ― toybox_01: 3件（mask 27.7／駒 4.3）、toybox_02: 6件（26.7／5.7）、toybox_03: 15件（13.1／6.8）、z027: 32件（28.1／6.4）、z010: 26件（25.8／9.8）、muso_030: 49件（27.2／5.5）。（z147 は原版どおり本テストの対象外。）

### 4.3 結果の解釈（主張範囲）

これは「footprint の転用主張が、小規模局面と 270 件のマスク外変異の範囲で、独立検証器の結論と一致した」という**実験的支持**である。footprint 自体が認証済みになったわけではなく、本テストでも確定判定は全て証明書の独立検証を経て得られている。実験で誤判定ゼロだったことと数学的証明は混同しない。

## 5. 次に必要な作業

1. 適合方式 (a)／(b)／(c) の選択（設計判断）。検証器を触らない (a)＋(b) の併用が当面の推奨であり、(c) は独立レビューを前提とする。
2. solver へ配線する場合、Stage 6 の「ヒットで `Proven` を刻む」方式は持ち込まず、F1・F2 を満たす形に作り替えること。
3. 配線に先立ち、性能優位の小規模な再計測を行うこと（L1 計測で前提が支持されなかった経緯がある）。
4. `no_or_pawn_files` 生成側の要否判断（U2）。
