# rust-tsume 全PR・研究ブランチ・Issue 棚卸し台帳

- 調査基準日: 2026-12-02（JST）
- 参照リポジトリ: `https://github.com/attaka/rust-tsume`
- 最新 `origin/main`: `00dc7c1`（PR #13 `bb8084b`・PR #22 `00dc7c1` 統合後。旧起点 `2db02d7`）
- 集計サマリ: 既存17 PR のうち **PR #13・#22 を Merged、PR #11 を Closed（ブランチ保全）、PR #14 を研究保存（コード不採用確定）** とし、残る統合対象を `CI+Docs` -> `#12+#16` -> `#15` -> `#24a` -> `#24b` -> `#24c` として段階整備中（RuleBench/TSRB は対象外として保留）。
- 注記: `.github/workflows/ci.yml` および `.github/workflows/bench-corpus.yml` を `integration/ci-and-research-baseline` で新設。

---

## 1. 全PR一覧表（PR #1 〜 #24）

> 注: GitHub の Issue/PR 連番上、`#7`, `#17`, `#18`, `#19`, `#20`, `#21`, `#23` は Issue であり PR 番号としては欠番である。

| PR# | タイトル | 担当 | 状態 | Base -> Head | 最新SHA | 規模 (`+add/-del`, files) | `main` 競合 / mergeable | 分類 |
|---:|---|---|---|---|---|---:|---:|:---:|
| #1 | Phase A: Soundness fixes (A-1..A-5) and AGENTS.md | Gemini | Merged | `main` <- `phase-a-soundness` | `c9fb63b` | `+2130/-629` (12) | 済 | — |
| #2 | Phase B: Extend benchmark harness, fix ProofOnly bound tracking... | Gemini | Merged | `main` <- `phase-b-bench` | `16f2b4a` | `+686/-270` (11) | 済 | — |
| #3 | Phase B-2: Decouple RootRebuildBudget, instrument proof rebuilds... | Gemini | Merged | `main` <- `phase-b2-root-rebuild-budget` | `eac08e7` | `+1200/-189` (13) | 済 | — |
| #4 | Phase E-1: O(V+E) reverse-edge oracle v2 and integrated research roadmap | Muse | Merged | `main` <- `phase-e1-oracle-v2` | `656de12` | `+491/-133` (4) | 済 | — |
| #5 | 独立研究: 類似局面の一手再検査で末端推定を高速化 | Codex | Merged | `main` <- `research/codex-frontier-witness` | `f53d307` | `+496/-4` (11) | 済 | — |
| #6 | Phase C-1: ProofDag & Proof-Preserving df-pn (PR #5 frontier_witness integrated) | Gemini | Merged | `main` <- `phase-c1-proof-dag` | `c6d32ee` | `+2504/-353` (13) | 済 | — |
| #8 | Independent verification: counterexample-driven soundness testbed... | Muse | Merged | `main` <- `research/soundness-counterexamples` | `c3cb110` | `+5617/-0` (20) | 済 | — |
| #9 | z206 stage-separated benchmark at 85bed7c (Cycle 4) | Muse | Merged | `main` <- `research/z206-stage-bench` | `5afddef` | `+324/-0` (3) | 済 | — |
| #10 | Phase S: KH-style depth-bounded df-pn+ shortest-mate search with ProofDag guidance | Gemini | Merged | `main` <- `phase-s-shortest-mate` | `9fedde7` | `+5457/-368` (18) | 済 | — |
| **#11** | 独立研究: 分岐に応じた推定予算と未確定値の再利用 | Codex | Open | `main` <- `research/codex-adaptive-probes` | `7d79d39` | `+829/-3` (23) | **CONFLICTING / DIRTY** | **F** |
| **#12** | Phase T Stages 1–4: Static/Adaptive df-pn+, Delayed Interpositions, Bi-Directional TT Dominance, and Bitboard Make/Unmake | Gemini | Open | `main` <- `phase-t-adaptive-estimation` | `0ec5ff7` | `+4553/-166` (21) | CLEAN | **B** |
| **#13** | 浅い推定探索の2実験を記録し、次の研究へ引き継ぐ | Codex | Open (Draft) | `main` <- `research/codex-probe-findings` | `0edba49` | `+24/-0` (1) | CLEAN | **A** |
| **#14** | 停滞認識型 df-pn の事前計測と探索順変更の見送り | Codex | Open (Draft) | `main` <- `research/codex-stagnation` | `c727308` | `+1211/-18` (25) | CLEAN | **E** |
| **#15** | Phase T Stage 5: Independent Ablations, ProofFootprint, Parallel SharedTt & Full+sakui Verification | Gemini | Open (Draft) | `phase-t-adaptive-estimation` <- `phase-t-stage5` | `588d45e` | `+4655/-262` (34) | CLEAN vs base (#12) | **C** |
| **#16** | Phase T TT engine + TT soundness fix + adversarial review (draft — do not merge) | Muse | Open (Draft) | `main` <- `fix/tt-soundness` | `25db16b` | `+7404/-166` (29) | CLEAN vs main（※実態は #12 含む2層） | **C** |
| **#22** | ベンチマークコーパス台帳の整備（Issue #18、Draft） | Muse | Open (Draft) | `main` <- `research/muse/issue-18-benchmark-corpus` | `0219311` | `+426/-0` (4) | CLEAN (GitHub表記 `UNKNOWN`・`git merge-tree` で無競合確認済) | **A** |
| **#24** | Phase T Stage 6: Throughput, BoundedTtDfpn Phase S, shtsume Analysis & Cycle/Adaptive Ablations | Gemini | Open (Draft) | `phase-t-stage5` <- `phase-t-stage6` | `b9afe67` | `+6433/-2306` (31) | CLEAN vs base (#15) | **D** |

---

## 2. 6分類（A〜F）と採用根拠

| 分類 | 定義 | 対象PR | 根拠 |
|---|---|---|---|
| **A. 即時マージ推奨** | 既存コードへ悪影響・競合がなく、Draft解除のみで直ちに `main` へ統合可能 | **#13**, **#22** | `#13` は研究引継ぎ文書1ファイル（+24行）のみ、`#22` はベンチマーク台帳4ファイル（+426行・SFEN配慮済）のみで、コード挙動を一切変更せず基準整備に不可欠。 |
| **B. 軽微な修正後にマージ推奨** | 核心価値が高く `main` と無競合だが、単独残置すると既知健全性課題が残るため同時ペア統合または注記調整を要する | **#12** | Phase T Stage 1–4（静的推定・遅延合駒・8-way TT・ビットボード make/unmake）。既定挙動不変・`main` と CLEAN。ただし単独で TT を有効化すると Issue #17（未認証 `NoMate`/raw `Mate`・`META_HD` 欠落）が露出するため、**直後に PR #16 健全性層を連続適用すること**（または PR #12 文面へ制限注記確認）を条件にマージ推奨。 |
| **C. 他PRのマージ後に統合・再レビュー** | 前段PRの統合後に載せ替え（リベース）および健全性適合の再レビューが必須 | **#16**, **#15** | **#16** は実質 `PR #12 (0ec5ff7)` + 健全性層 (`0ec5ff7..25db16b`, 12ファイル `+2900/-49`) の2層構成。PR #12 の直後に健全性層を載せ替えて統合し Issue #17 を閉じる。<br>**#15** は `SharedTt` 並列探索・`ProofFootprint`・Stage 5 実測が有益だが PR #16 未反映のため、#16 上へリベースし `SharedTt` を `solve_verified`＋`META_HD`＋矛盾時 `Unknown` へ修正した上で再レビューする。 |
| **D. 分割して有効な部分だけ採用** | 有効な高速化群と、仕様変更・未検証機構・負実験コードが同一PRに混在するため分割必須 | **#24** | Stage 6 は 6.1/6.2（>1M vps・`make_move`/`unmake_move`・64B `ChildState`・cache-line `Cluster`）/6.3 (`proof.rs`/`sakui.rs` 高速化)/6.4 (`shtsume` 比較) が極めて有効。一方、`BoundedTtDfpn` が既定 `Full` 経路の `BoundedDfpn` を置換し `BMETA_HD` を欠く点、`RT_TT_CYCLE_RESOLVE` が `META_HD`/`solve_verified` 境界外にある点、Adaptive DCE/Lemmas が負/横ばい結果である点から、**`24a`（純粋高速化/調査）・`24b`（`BoundedTtDfpn` 独立検証後opt-in化）・`24c`（`RT_TT_CYCLE_RESOLVE` 分離検証）の3分割**とする。 |
| **E. 研究成果として保存するが本体には採用しない** | 事前登録した採否基準で棄却が確定した負実験であり、計測基盤・結論の保全に留める | **#14** | 停滞再訪率は長編で 0.00〜0.90%（基準20%未達）、新規詰み 0。テレメトリ自体は `src/dfpn.rs` に +158 行入り PR #12/#24 と競合するため本体へは入れず研究ブランチで保全（必要に応じドキュメントのみ抽出）。 |
| **F. 重複・旧式化・重大な問題によりClose推奨** | `main` と競合し、研究目的・効果が後継PRに包含または棄却された | **#11** | `main` との merge-base が PR #10 以前の `5cb8e4e` で 3ファイル競合（DIRTY）。PR #5 統合後の推定予算適応でも新規解題差 0作・z027 作意不一致。Stage 2 の静的推定・TT により優先度喪失。**オーナー承認後に Close（ブランチ `research/codex-adaptive-probes` は削除せず保全）**。 |

---

## 3. Open / Draft PR 詳細監査（全14項目）

### PR #11: `独立研究: 分岐に応じた推定予算と未確定値の再利用`
- **基本情報**: Codex / Open（Ready） / `main` <- `research/codex-adaptive-probes` (`7d79d39`, merge-base `5cb8e4e`, `main` から 8 commits behind / 5 commits ahead)
- **研究目的と主要成果**: `research-probe-cache` と `research-adaptive-probes`（Cargo feature）により、推定探索の未確定 `(pn, dn)` 再利用と分岐幅配分を検証。z027 の推定ノードを 38.0M -> 13.7M（-63.9%）、時間を 93.4s -> 67.2s に短縮した一方、120s 枠での新規解題差は 0作、z027 返却手順は 5手目 `▲3三飛不成` で作意（`▲3三飛成`）と不一致。
- **変更ファイル・規模**: 23ファイル (`+829/-3`)。コードは `Cargo.toml`, `examples/bench_one.rs`, `src/dfpn.rs`, `src/dfpn/frontier_witness.rs`, `src/dfpn/probe_cache.rs`（`+174/-3` vs `5cb8e4e`）、ほか `docs/research/codex/adaptive-probes/` に CSV/記録。
- **性能改善の実測値**: z027 11手上限は 93.437s -> 67.231s、ただし同一予算での新規解題 0。遅延推定（Config G）は z076 で Mate 喪失のため見送り。
- **健全性・完全性の検証状況**: release テスト（既定 103 / cache 104 / adaptive 105）合格、最小不動点オラクル照合・ハッシュ衝突・反復優先・予算打切検査を実施。z076(9手)・z027(11手) の全応手証明木を独立検証（z010・z206 は 250k 検証予算では未検証）。
- **独立レビュー・CI**: GitHub上レビュー 0件・CI 0件。自己チェック＋Clippy 警告 0。
- **`main` との競合・依存関係・重複**: **CONFLICTING / DIRTY**（`bench/run_matrix.py`, `examples/bench_one.rs`, `src/dfpn.rs` の 3ファイルで競合）。PR #5 後継かつ PR #12 `EstMode::Static`（推定全廃に近い O(1) 静的推定）と課題設定が重複・旧式化。
- **既定挙動への影響**: 新規 feature（`research-probe-cache`, `research-adaptive-probes`）は既定 OFF で、既定挙動不変設計。
- **未解決Issue・技術的負債**: PR #10 以前の分岐、新規解題 0、既定エンジンで推定自体を置き換える Phase T と方向が競合。

### PR #12: `Phase T Stages 1–4: Static/Adaptive df-pn+, Delayed Interpositions, Bi-Directional TT Dominance, and Bitboard Make/Unmake`
- **基本情報**: Gemini / Open（Ready） / `main` <- `phase-t-adaptive-estimation` (`0ec5ff7`, 9 commits, merge-base `2db02d7`)
- **研究目的と主要成果**: 外部ソルバー（KHO / shtsume / FootprintTsume / YaneuraOu）調査を踏まえ、Stage 1〜4 で (1) `EstMode::{Legacy, Static, Adaptive}` による推定ボトルネック解消、(2) 遅延合駒（`z147` 解決）、(3) 128-bit 盤面ハッシュ＋固定メモリ 8-way `TtTable`＋双方向持駒優越・水平対称枝刈り、(4) `Board::occ` ビットボード＋`make_move`/`unmake_move`＋`def_cap`/`atk_cap` 拡張を実装。
- **変更ファイル・規模**: 21ファイル (`+4553/-166`)。コアは `src/board.rs`, `src/movegen.rs`, `src/dfpn.rs`, `src/tt_dfpn.rs`（新規 1,803行）, `src/lib.rs`, `examples/bench_one.rs`, `tests/{dfpn_tests,fastpath_tests,tt_dfpn_tests}.rs`。
- **性能改善の実測値**: `ProofDagOnly` (30s): `z027` 10,694ms (Config B) -> 886ms、`z147` unknown -> 214ms（全体 2,358ms）、`z206` 13,634ms -> 437ms、`z010` 165ms -> 5ms、`muso_030` 136ms -> 2ms、`okamura-2004` は 30s で 14.32M visits (478k v/s)・180s で 77.09M visits (428.9k v/s) ながら Unknown。
- **健全性・完全性の検証状況**: `dfpn_default_configuration_is_unchanged` 含むテスト合格。自己敵対的レビューで `reprove_blocked` 事前検査修正、`pn_n == 0` の楽観 `[0;7]` フォールバック修正を実施。**ただし `DfpnSolver::solve_inner_tt` が `TtVerdict::NoMate` を無検証で返し、`TtSolver::solve` が raw `Mate` を返し、`Exact` エントリに `META_HD` が無い（Issue #17）**。
- **独立レビュー・CI**: GitHub上レビュー 0件・CI 0件。ただし **Muse の独立レビュー（Issue #17 / PR #16）により、上記 TT 経路健全性ギャップ P-A〜P-D が特定済み**。
- **`main` との競合・依存関係・重複**: `main` と CLEAN。**PR #15 / PR #16 / PR #24 の直接または実質的な前提基盤**。
- **既定挙動への影響**: `EstMode::Legacy`, `delayed_interpositions=false`, `use_tt_engine=false` により既定 `DfpnSolver` の探索ロジックは不変（ただし `Board::make_move` や `movegen` の低レベル基盤は共通化され高速化される）。
- **未解決Issue・技術的負債**: Issue #17（PR #16 で修正済みの P-A〜P-D）、`okamura-2004` 未解決。

### PR #13: `浅い推定探索の2実験を記録し、次の研究へ引き継ぐ`
- **基本情報**: Codex / Open (Draft) / `main` <- `research/codex-probe-findings` (`0edba49`, 1 commit)
- **研究目的と主要成果**: 浅い推定探索の 2実験（予算到達時の完了済み子反映、過去決定手優先）各 84件の事前登録実験結果を記録し、両方式とも新規詰み 0作のため本体採用見送り・再現コードを各研究ブランチ（`codex-selective-lookahead`, `codex-probe-order`）へ保全した引継ぎ文書。
- **変更ファイル・規模**: 1ファイル (`docs/research/codex/probe-experiments.md`, `+24/-0`)。
- **性能・健全性・レビュー・競合・既定影響**: コード変更 0、テスト/CI 影響 0、`main` と CLEAN、競合・技術的負債なし。

### PR #14: `停滞認識型 df-pn の事前計測と探索順変更の見送り`
- **基本情報**: Codex / Open (Draft) / `main` <- `research/codex-stagnation` (`c727308`, 14 commits)
- **研究目的と主要成果**: 探索順変更前に停滞再訪率を計測するための明示的テレメトリ (`research-stagnation` feature + `src/dfpn/telemetry.rs`) を実装し、長編含む 11+2 局面（岡村 59手・田島「乱」451手 30s）を実測。結果、pn/dn と子孫展開が変化しない僅差再訪は最大 0.90%（30s 枠 0/3,474、0/90,826）、新規詰み 0作で事前条件（20%削減）未達のため探索順変更を正式見送り。
- **変更ファイル・規模**: 25ファイル (`+1211/-18`)。コードは `Cargo.toml`, `examples/bench_one.rs`, `src/dfpn.rs` (+158/-18), `src/dfpn/telemetry.rs` (+113)。残りは `docs/research/codex/stagnation/` の CSV/tar.gz/設計記録。
- **性能・健全性・レビュー**: 既定 ON/OFF 完全一致（固定 2,000 visits 11局面）。z076/z010 独立検証通過。PR 内ドキュメントに独立レビュー結果を含む。
- **競合・依存関係・重複・既定影響**: `main` とは CLEAN だが PR #12 / PR #24 とは `src/dfpn.rs` と `examples/bench_one.rs` で競合。新規 feature 既定 OFF。
- **未解決Issue・負債**: 本実験は「負の知見を保存する」段階であり、計測コード (`src/dfpn/telemetry.rs`) を将来の `main` に抱え込む保守コストに対するメリットが薄い。

### PR #15: `Phase T Stage 5: Independent Ablations, ProofFootprint, Parallel SharedTt & Full+sakui Verification`
- **基本情報**: Gemini / Open (Draft) / `phase-t-adaptive-estimation` <- `phase-t-stage5` (`588d45e`, PR #12 から +9 commits)
- **研究目的と主要成果**: (Step 2) 解決済7問の Full + `sakui` 検証（`z206` strict=49 -> nominal=43 達成、当時 `post_ms` 約42.2s）、(5.1) `DoubleCountElimination`（負結果・既定 OFF）、(5.2) `ProofFootprint`（Muse C9–C11 準拠部分盤面証明、270件変異テスト合格）、(5.3) `LemmaTable`（負結果・既定 OFF）、(5.4) 4096-shard `SharedTt` 並列 df-pn+（4T/8T）、(5.5) 長時間 1024MiB 8T で `zuko_100_kotobuki`（`pvlen=611`, `ProofDag` 検証済）を 17,421ms で解決。
- **変更ファイル・規模**: PR #12 からの差分は 34ファイル (`+4655/-262`)。コードは `src/footprint.rs`, `src/tt_dfpn.rs`, `src/dfpn.rs`, `src/lib.rs`, `examples/{bench_one,verify_full_sakui}.rs`, `tests/{footprint_tests,tt_dfpn_tests}.rs`。
- **性能改善の実測値**: `okamura-2004` (30s): 15.10M (1T) -> 49.13M (4T) -> 66.31M visits (8T, 4.39x); held-out `floodgate_01..10`: 75.8s (1T) -> 26.2s (8T); `hard_fg02_minusB` 273ms `nomate`; `zuko_100_kotobuki` 17.4s `mate`。DCE は `floodgate` 解決率 11/11 -> 7/11 へ低下（負結果）。Lemma は `okamura` -3.2% NPS。
- **健全性・完全性の検証状況**: `ProofFootprint` 270/270 外部変異テスト・`cargo test --all-targets`（既定 / `research-frontier-witness`）・`rustfmt`/`clippy` 合格。**重大な欠落**: PR #12 (`0ec5ff7`) の上に直接積まれており PR #16 の健全性層を持たないため、(1) `solve_inner_tt` が `NoMate` を無検証返却、(2) `SharedTt` 並列経路が `TtSolver::solve` を生使用しスレッド間判定矛盾（`Mate` と `NoMate` 同時出現）時に `Mate` を無検証優先（`src/tt_dfpn.rs:L1637-1642`）、(3) `META_HD` 欠落。
- **独立レビュー・CI**: GitHub上レビュー 0件・CI 0件。
- **競合・依存関係・重複・既定影響**: `phase-t-adaptive-estimation` (PR #12) 依存。隔離模擬では PR #16 健全性層入り基盤に対して `src/dfpn.rs`, `src/tt_dfpn.rs` で 2ファイル競合（および `tests/tt_dfpn_tests.rs` の意味的調整が必要）。既定設定自体は不変。

### PR #16: `Phase T TT engine + TT soundness fix + adversarial review (draft — do not merge)`
- **基本情報**: Muse / Open (Draft) / `main` <- `fix/tt-soundness` (`25db16b`, 4 commits on `2db02d7`)
- **研究目的と主要成果**: Issue #17 対応。Phase T TT エンジン（`0ec5ff7`）の 4大健全性問題（P-A: `solve_inner_tt` の無検証 `NoMate`、P-B: `TtSolver::solve` の生 `Mate` 公開、P-C: 非終端 `Exact` エントリの `META_HD` 欠落、P-D: `TtTable` 公開による境界付き探索との混用リスク）を解消。`solve_verified` 認証境界、`DisproofCertificate`＋独立再生検証器 `verify_disproof_certificate`、F1（抽出再帰上限 `MAX_EXTRACT_DEPTH=2048`）、F3（合駒局面 strict=5/nominal=3 修正）、F5（`TtSolver::solve` 非公開化・`research-tt-raw` 分離）、故障注入スイートを構築。
- **変更ファイル・規模**: GitHub 上 `main` 比 29ファイル (`+7404/-166`) だが、実体は **Layer 1: Phase T (`2db02d7..0ec5ff7`, 21ファイル `+4553/-166`)** ＋ **Layer 2: 健全性層 (`0ec5ff7..25db16b`, 12ファイル `+2900/-49`)** の 2層構造（ドキュメント `docs/tt_pr16_followup.md` で著者自ら明記・修正済み）。
- **性能改善の実測値**: 性能改変なし。認証境界オーバーヘッド（競合下参考値）: `z076` raw 1.2–1.9ms -> verified 7.5–12.6ms、`z010` raw 12–20ms -> verified 72–74ms（非 TT `DfpnSolver` 比でなお 11x〜42x 高速）。z206/okamura を含む専有条件再計測は未実施（`PHASE_T_EVAL` / Phase T 評価系残件）。
- **健全性・完全性の検証状況**: `tt_soundness_fix_tests` 7/7、`tt_adversarial_review_tests` 11/11（差分行列96回＋220ランダムファズ含む）、`tt_dfpn_tests` 6/6、`dfpn_tests` 22/22、`tt_fault_injection_tests` 5/5（偽 Mate / 偽 NoMate 漏れ 0件）全合格。
- **独立レビュー・CI**: Muse 系統内の独立敵対的レビュー（`docs/tt_adversarial_review.md`）および再レビュー・F1〜F5 追加対応実施済み。GitHub CI 0件。
- **競合・依存関係・重複・既定影響**: 論理的には PR #12 上に立つ（`diff PR#12..PR#16` が純健全性層）。GitHub 上の base が `main` のままのため、PR #12 先行マージ時は健全性層を載せ替える（または PR #16 統合時に PR #12 と重複解消する）必要あり。既定挙動不変。
- **未解決Issue・技術的負債**: F1 残存リスク（1MiB スタック環境での異常終了・`reprove` 内 `search_node` 無制限再帰・超長手数反復抽出）、F4（認証処理の独立 `MemoryBudget` 実効制限は設計のみ）、設計書 §3 未証明事項（reprove 時 `pn=0` store、GHI 条件付き健全性）。

### PR #22: `ベンチマークコーパス台帳の整備（Issue #18、Draft）`
- **基本情報**: Muse / Open (Draft) / `main` <- `research/muse/issue-18-benchmark-corpus` (`0219311`, 2 commits)
- **研究目的と主要成果**: Issue #18 成果物。看寿賞 234件＋okamura-2004＋mate-engine-test 6件＝計 241件のコーパス台帳を整備し、dev 155 / validation 52 / holdout 34 へ決定論的分割。公称手数を主指標、厳密手数を補助指標として統一比較計画（rt / KHO / shtsume）を固定。著作権未確認の看寿賞 SFEN は配布物に含めないコンプライアンス対応済み。
- **変更ファイル・規模**: 4ファイル (`+426/-0`: `bench/corpus/{corpus.csv,README.md,COMPARISON_PLAN.md,REPORT.md}`)。
- **性能・健全性・レビュー・競合・既定影響**: コード変更 0、`main` と無競合（`git merge-tree` で CLEAN 確認; GitHub 上 `mergeable=UNKNOWN` は Draft 作成直後の未再計算による）、blob SHA 照合済み。
- **未解決Issue・負債**: 統一条件での 3ソルバー比較実行（Step 2 以降）、看寿賞利用条件確認（なお GitHub Issue #18 本文側に Issue #21 テキスト混入の貼付ミスがあるが、PR #22 成果物・Issue #18 コメントは正常）。

### PR #24: `Phase T Stage 6: Throughput, BoundedTtDfpn Phase S, shtsume Analysis & Cycle/Adaptive Ablations`
- **基本情報**: Gemini / Open (Draft) / `phase-t-stage5` <- `phase-t-stage6` (`b9afe67`, PR #15 から +7 commits / `main` から +25 commits)
- **研究目的と主要成果**: Stage 6.1〜6.6 実装。(6.1) KHO が `z206` を `nomate` 判定する原因が `RootIsAndNodeIfChecked=true` 既定値であることを実証し、設定変更で 43手一致を確認。(6.2) `kind_bb`, compile-time LUT, stack `MoveList`, 64B `Copy ChildState`, cache-line 分割 `Cluster`, ARM64 `prfm`, thin LTO により `okamura-2004` 1T で **1.09–1.13M visits/s** 達成。(6.3) 新規 `BoundedTtDfpn` (`src/shortest_tt.rs`) と `proof.rs`/`sakui.rs` `make_move` 化で `z206 post_ms` を **42,238ms (8T Stage 5) -> 1,673ms (1T)** へ 25.2倍高速化。(6.4) `shtsume v1.2.6` と 23局面 3者一致検証（矛盾 0）。(6.5) 適応 DCE/Lemmas（効果薄・負結果・既定 OFF）と opt-in `RT_TT_CYCLE_RESOLVE=1`（`hard_fg01/02/04` 解消）を検証。(6.6) 長手数ストレス試験。
- **変更ファイル・規模**: PR #15 からの差分 31ファイル (`+6433/-2306`)。`Cargo.toml`, `src/{board,movegen,dfpn,tt_dfpn,shortest,proof,sakui}.rs`, 新規 `src/shortest_tt.rs` (2,021行), `examples/bench_one.rs`, `tests/{fastpath_tests,tt_dfpn_tests}.rs` 等。
- **健全性・完全性の検証状況**: Stage 6 全テスト・`rustfmt --check`・23局面 3者比較合格。**重大な健全性・設計問題**:
  1. PR #16 の健全性層（`solve_verified`, `META_HD`, `DisproofCertificate`, `TtTable` 非公開化, `research-tt-raw`）を**すべて未保持**。
  2. `src/shortest.rs` を大きく改変（`-1,389` 行相当で旧 `BoundedDfpn` 探索実装を置換）し、**既定の `SolveMode::Full` の最短化基盤を検証実績の浅い `BoundedTtDfpn` に無条件で切り替えている**。
  3. **`BoundedTtDfpn` の `BTtSlot::meta` に `BMETA_HD` ビットが無く**（`src/shortest_tt.rs:L4-49`）、PR #16 が指摘した P-C と同型の経路依存汚染リスクを `shortest_tt.rs` 側に再生産している（固定メモリ TT 追出し・優越下での独立敵対的検証および bounded disproof 独立検証器も未整備）。
  4. `RT_TT_CYCLE_RESOLVE=1`（`src/tt_dfpn.rs:L3003-3074`）は経路上の `hd` 循環を「深さ条件のみで」非経路依存の永続 `NoMate` として `TtTable` へ昇格格納する仕組みであり、PR #16 の `META_HD` や `verify_disproof_certificate` 境界・Muse の不変条件と未統合かつ独立敵対的レビュー未実施。
- **独立レビュー・CI**: GitHub上レビュー 0件・CI 0件。
- **既定挙動への影響**: `DfpnSolver` の初回探索設定は不変だが、`SolveMode::Full` の後段（最短化）と `Cargo.toml` `[profile.release]` (`lto = "thin"`, `codegen-units = 1`)、`board`/`movegen`/`proof`/`sakui` が広く変更される。

---

## 4. マージ済み PR（#1〜#10）・Issue（#7〜#23）・未PR研究ブランチの整理

### 4.1 直近の Merged PR サマリ（すべて `origin/main` `2db02d7` に統合済み）
- **PR #1** (`phase-a-soundness`, Gemini): 健全性修正 A-1〜A-5 と `AGENTS.md` 整備。
- **PR #2** (`phase-b-bench`, Gemini): ベンチ基盤拡張・`ProofOnly` バウンド記録修正。
- **PR #3** (`phase-b2-root-rebuild-budget`, Gemini): `RootRebuildBudget` 分離と再構成プロファイル。
- **PR #4** (`phase-e1-oracle-v2`, Muse): O(V+E) 逆辺最小不動点オラクル v2。
- **PR #5** (`research/codex-frontier-witness`, Codex): 類似局面一手再検査（既定 OFF・後に PR #6 へ統合）。
- **PR #6** (`phase-c1-proof-dag`, Gemini): `ProofDag` と証明保持 `dfpn`（PR #5 統合）。
- **PR #8** (`research/soundness-counterexamples`, Muse): グラフモデル・オラクル・GHI 反例テストベッド。
- **PR #9** (`research/z206-stage-bench`, Muse): `z206` 段階分離ベンチ（53手到達、Full 300s 未完）。
- **PR #10** (`phase-s-shortest-mate`, Gemini): KH 式深さ制限 df-pn+ 最短化・`SharedBounds`・`CertifiedAcyclic`・`GraphSharedBounds` 同一性固定。

### 4.2 関連 Issue 一覧
| Issue# | 状態 | タイトル・要点 | 関連 PR / ブランチ |
|---:|---|---|---|
| #7 | OPEN | 3エージェント共通研究目標（作意準拠・KHO/shtsume 超え・z206 -> 59手 -> 100-200手+） | 全PR |
| **#17** | OPEN | **Phase T TT 経路の未認証 `NoMate` 問題と検証境界（PR #16）** | **PR #16**（#12/#15/#24 のゲート） |
| #18 | OPEN | ベンチマークコーパスの整備（台帳・利用条件・holdout・比較枠組み） | **PR #22** |
| #19 | OPEN | L2: bookkeeping / フロンティア膨張 / Board 表現 / TT 再導出コストの因子分離計測 | `research/muse/issue-19-l2-factorization` |
| #20 | CLOSED | C11 終了記録（P1-P5 再レビュー、C11-5 ban 方式は H1 未達で棄却確定） | `research/muse/issue-20-c11-closure` |
| #21 | OPEN | Rust-tsume とやねうら王の探索基盤性能比較（Issue #7 関連） | `research/foundation-bench`（ローカル作業中） |
| #23 | OPEN | 無駄合（mudaai）の探索中処理 vs 探索後除去（公称手数を主指標、探索中処理の健全性条件検証） | Issue #19 派生、`src/solver.rs` / `src/sakui.rs` |

### 4.3 PR 未作成のリモート研究ブランチ（12系統、すべて保全対象）
| ブランチ (`origin/...`) | 先端SHA | 基点 | 性格・扱い |
|---|---|---|---|
| `phase-t` | `c8cbe0d` | `0ec5ff7` (#12) | 2x2 要因計画（推定 x 遅延合駒）計測ブランチ（研究保全） |
| `research/codex-probe-order` | `cf6f58d` | `main` | PR #13 言及の過去決定手優先実験（負結果・保全） |
| `research/codex-selective-lookahead` | `255fc88` | `5cb8e4e` | PR #13 言及の短縮推定レビュー・保存（負結果・保全） |
| `research/int1-z206-main` | `7ad818c` | `main` | `main` (`2db02d7`) 上の z206 独立検証ハーネス・生データ |
| `research/integration-phase1` | `04455d6` | `main` | 統合研究記録・INT-1/INT-2・TT要因データ・C11 記録群 |
| `research/l1-measurement` | `a80db18` | `phase-t` | L1 ボトルネック計測（bookkeeping 86.8%、フロンティア 80% 特定） |
| `research/muse/issue-19-l2-factorization` | `0193d74` | `l1-measurement` | Issue #19 L2 因子分離計測（`example/l2_board_bench.rs` 等、現在進行中） |
| `research/muse/issue-20-c11-closure` | `1eaf58c` | `c3cb110` | Issue #20 終了済み C11-5 棄却記録・Lean 形式化含む（保全） |
| `research/n1-disproof-dag` | `84c85bc` | `c3cb110` | N1 認証付き DisproofDag（graph_model・性能仮説棄却・保全） |
| `research/soundness-counterexamples` | `d4d5119` | `c3cb110` | PR #8 後の P1-P5 / Lean 定理 / C11-5 設計（Muse 研究基盤・保全） |
| `research/autonomous-c9plus-20261202` | `0c059da` | `5cb8e4e` | Cycle 9–10 自律研究ラインスナップショット（保全） |
| `research/review-c9-autonomous` | `1b0356c` | `5cb8e4e` | Cycle 9–10 敵対的レビューハーネス保全 |
