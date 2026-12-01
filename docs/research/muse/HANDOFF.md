# HANDOFF — research/soundness-counterexamples

第3の独立研究開発エージェント（テーマ：反例駆動による探索アルゴリズムの
健全性検証）の引き継ぎファイル。利用枠切れ・セッション交代に備え、
**各コミットのたびに現状をここへ反映する**。

## 担当範囲と競合回避

- 基準点：`main` = `85bed7c`（PR #6 ProofDag マージ済み）。
  調査時点（2026-12-01 22:17 JST）でオープン PR は **0件**。
- 既存ブランチ：`phase-a-soundness`, `phase-b-bench`,
  `phase-b2-root-rebuild-budget`, `phase-c1-proof-dag`,
  `phase-e1-oracle-v2`, `research/codex-frontier-witness`。
- Codex 担当（探索効率・推定再利用）／Antigravity 担当（ProofDag・
  証明再利用・最短化＝Phase C/S）とは対象が重ならない。
  本ブランチは AGENTS.md §5-5 / ROADMAP Phase E-2・E-3 のうち
  **検証基盤（抽象 AND/OR グラフの反例探索）** のみを担当する。
- 本体アルゴリズム（`src/dfpn.rs`, `src/solver.rs`, `src/proof.rs` 等）は
  **変更しない**。追加は新規ファイル＋`src/lib.rs` へのモジュール登録
  1行のみ。不具合が本体で確認できた場合は、修正せず最小反例と
  回帰テスト（本体修正後に通るべきテストは `#[ignore]` 明記）で報告する。

## 作業状態

- [x] 調査：最新 main・オープン PR・AGENTS.md・ROADMAP・
      LONG_MATE_ROADMAP・GHI.md・SEMANTICS.md を確認
- [x] 独立ブランチ `research/soundness-counterexamples` 作成
- [ ] コミット1：本ファイル＋`SOUNDNESS.md`（仮説・設計・数学的根拠）
- [x] コミット2：`src/soundness.rs` 生成器＋独立参照ソルバー＋戦略検証器
- [x] コミット3：グラフ版 df-pn モデル＋比較ハーネス
- [x] コミット4：縮約器＋`examples/hunt_soundness.rs`
- [x] コミット5：将棋レイヤ不変条件テスト（予算単調性・再利用・手数制限）
- [x] コミット6：ハント実行・結果を `SOUNDNESS.md` へ記録・回帰テスト化
- [ ] 最終：全テスト＋clippy（新規コード分）＋PR 提出（10点報告）

## 再開手順

```sh
git checkout research/soundness-counterexamples
cargo test --release soundness   # 検証基盤のテスト
cargo run --release --example hunt_soundness -- --seeds 0..2000
```

## 未解決・注意

- グラフ版 df-pn は rt 本体の**モデル**であり、本体そのものではない。
  モデルで見つけた反例は「本体でも再現するか」を将棋レイヤで
  確認して初めて本体の不具合と呼ぶ（`SOUNDNESS.md` §5 の区別）。
- `oracle::solve_graph` は既存の参照実装（Phase E-1 で検証済み）。
  本研究の参照ソルバーはそれと**別アルゴリズム**（上限付きトップダウン
  再帰）で実装し、既存オラクルとも三者比較する。

## 追記（2026-12-01 22:40 JST）

- Issue #7（共有ゴール正本）を確認し、本作業が Muse 担当
  （反例駆動の独立検証＋ベンチマーク用オラクル）と一致することを
  確認した。ハンドオフ置き場は本ファイル（`docs/research/muse/`）。
- 結果：層B 三者一致 600 件／Phase S 不変条件／層A ハント
  15,000 比較で不一致 0 件＋手作業構成の GHI 反例 1 件
  （モデル限り、本体不具合ではない）／層C 不変条件は全て保持。
  詳細は `SOUNDNESS.md` §6、未解決は §7。
- 次の作業：z206 段階分離ベンチ（Issue #7 後続マイルストーン）。

## 追記（2026-12-01 22:52 JST）— PR提出済み

- PR #8: https://github.com/attaka/rust-tsume/pull/8
  （head `2cf0509`、スナップショットpush 4コミット：
  `f6b5537` / `817f22a` / `43c71ea` / `2cf0509`、基準 `85bed7c`）
- 全テスト 126 passed / 0 failed / 1 ignored、clippy新規分 0 件。
- ローカル作業ツリー：`~/workspace/shogi/rust-tsume-soundness`
  （ブランチ `research/soundness-counterexamples`、ローカル
  コミット履歴はスナップショットpushのためGitHub側と別系統）。

## 追記（2026-12-01 23:05 JST）— レビュー修正

- PR #8 レビュー（P1×2・P2）に対応：`check_distances` の
  Or 最小距離検査、`check_nomate_region` の詰み終端拒否、
  negative テスト 3 件追加、z076 上限テスト強化、集計表の
  転記誤り（2,413→2,418）と 68% の対象範囲の明記を修正。
- 次の研究課題（本人指示）：GHI 応急策で失われた正しい反証の
  安全な回復（TCA／経路依存反証の分離／履歴条件付き反証
  キャッシュ／SCC 循環解決の比較）。z206 段階分離ベンチと
  並行し、本体実装とは競合させない。

## 追記（2026-12-01 23:15 JST）— 自己改善サイクル開始

- 本人の指示で最低5回の自己改善サイクルを開始。研究状態は
  `docs/research/muse/` の6ファイル（HANDOFF／HYPOTHESES／
  EXPERIMENTS／FAILURES／NEXT／METRICS）で維持する。
- サイクル1（検証器の健全性）実装・計測まで完了：
  証明書全列挙（n=5で746万割当て、異常受理0）と
  ミューテーション85,500件（全件拒否）。C1-H2は当初の
  全域形が列挙自身により反証され、領域局所の契約へ精密化
  （FAILURES.md F5）。独立サブエージェントによる敵対的
  レビューを実施中。結果を受けて修正コミットを追加する。
- z206段階分離ベンチは別worktreeで実行中（結果待ち）。

## 追記（2026-12-01 23:32 JST）— GitHub承認停止中の運用

本人の伝達：しばらくGitHub周りの承認ができないため、push／
PR作成でサイクルを止めない。節目ではローカルコミットで
保全し、承認再開後にまとめて送る。

### GitHub送信済み（保全済み）
- PR #8（research/soundness-counterexamples）：head e7a8d7d
  まで送信済み。サイクル1・サイクル2の内容を含む。
- PR #9（research/z206-stage-bench）：head c6e24e2 まで
  送信済み（ハーネスv1＋結果TSV v1＋Z206_BENCH.md v1）。

### GitHub未送信のローカルコミット一覧（承認再開後に送るもの）
- 健全性ツリー：現時点で未送信分なし（e7a8d7d = ローカル
  HEAD の内容まで送信済み）。以降のサイクル3以降の
  コミットはここへ追記する。
- z206ツリー：PR #9レビュー対応が未送信。
  - z206_stages.rs の修正（独立ソルバーを
    set_exclude_mudaai(false) に是正＝P1、内部タイムアウト
    でもTSV行を出すよう改修＝P3）
  - disproof41／strict43 の再測定結果（実行中）
  - Z206_BENCH.md の解釈訂正（「DAG取得コスト54秒」の
    誤解釈の撤回、「厳密手数43〜53」を「53手以内が証明済み、
    下限43は公称値で未証明」へ訂正＝P2、作意導出は未計測と
    明記）
  承認再開後：z206ブランチへpushし、PR #9へ対応コメント。

### 追記（2026-12-01 23:4x JST）— サイクル3完了（ローカルのみ）
- サイクル3（反証回復比較）完了・ローカルコミット ac7fb5d。
  SCC条件付き共有が全コーパスで誤判定ゼロ・不詰確定率
  100%（応急策31.8%）。詳細は EXPERIMENTS.md E3。
  敵対的レビュー実施中（結果は次サイクルで反映）。
- 健全性ツリー未送信コミット：c2168d4（運用モード記録）、
  本コミット ac7fb5d、およびこの後の記録コミット。
  承認再開後：research/soundness-counterexamples へ
  スナップショットpushし、PR #8へサイクル2・3の要約
  コメントを追加する。

### 追記（2026-12-01 23:47 JST）— PR #9レビュー対応完了（ローカルのみ）
- z206ツリーにコミット 68330bf（research/z206-stage-bench
  のローカルHEAD）。内容：P1是正＋厳密条件で再測定（両段階
  とも300秒タイムアウト、TSV行あり）、P2解釈訂正（54秒説と
  「43〜53」説を撤回）、P3再現性記録（全実験・設定・SHA、
  ルートDAG単体 2,445ノード／121,032バイト、作意導出は
  未計測と明記）。
- 承認再開後：z206ブランチへpushし、PR #9へ対応コメント
  （マージはしない。本人の判断待ち）。
- 健全性ツリー側の未送信コミット：c2168d4、ac7fb5d、
  e9511e9、サイクル2レビュー対応の2コミット、本記録
  コミット。承認再開後：PR #8ブランチへpush＋要約コメント。

### 追記（2026-12-01 23:56 JST）— 承認再開・全成果push完了
- 本人の許可によりpush再開。未送信分は全て送信済み：
  - PR #8ブランチ head 5977a929（サイクル2R・3・5を含む）。
    要約コメント #7314922518 を投稿。
  - PR #9ブランチ head f5aefc19（レビュー対応 68330bf の
    内容）。対応コメント #7314928650 を投稿。マージは
    していない（本人の判断待ち）。
- 以後の運用は通常どおり：節目でpush、PRは本人の判断待ち。
- 残件：サイクル5の敵対的レビュー（インスタンス集合の
  一致確認）が実施中。結果は次回追記する。

### 追記（2026-12-01 23:52 JST）— 全5サイクル完了
- サイクル5の敵対的レビュー完了：主張は破られず、
  「件数一致」から「39,744件で判定が完全一致（FalseNoMate
  集合・Unknown集合とも同一）」へ強化された（E5追記）。
- これで自己改善ループの最低5サイクル（C1〜C5）を完遂。
  未完の将来候補は NEXT.md 末尾（SFEN化、推定・遅延展開の
  モデル拡張、TCA、C3完全性天井の解消）。
- PR #8／#9 とも未マージで本人の判断待ち。

## Night run 2026-12-02 (owner instruction via relay)

Autonomous loop continues overnight: Cycle 7 review ->
Cycle 8 (signature compression) -> Cycle 9 (shogi layer)
-> Cycle 10 (production integration, feature-flagged PR).
Night protocol: local commit at each cycle end; pushes
attempted but never blocking; unpushed items listed here.
mate_within guard: DONE this evening (see PR #8 comment
7315587321). Morning summary due in this file and in the
chat's final report: cycles run, results, rejected
hypotheses, remaining items.

### Unpushed (night run)
- (none as of 2026-12-02 ~01:00 JST: night-plan and
  Cycle 8 partial commits pushed, remote 833ed9e.)

## PR #8 MERGED (2026-12-02, owner approval at HEAD c3cb110)

Merge commit 5cb8e4eecca1ed02144f46a2e887673459c94876;
main now contains the Cycles 1-7 research foundation.
Approval scope: research foundation only, NOT production
adoption. Cycle 7's results remain provisional until its
adversarial review returns. Owner's Cycle 8 additions:
remove the scc_exact_solve dependence in certification,
localize SCC recomputation, validate only affected
certificates, DAG-ify disproof certificates (ProofDag
commonality), and measure wall time / validation counts /
SCC update time / peak memory, not just visits.

## 2026-12-02 Cycle 8 status
- Local commit ade2ebb, pushed (remote 117e707). Tests: 154 passed.
- F15 fixed (canonical member-set diff); regression suite tests/cycle8_regression.rs includes the F15 case explicitly.
- Re-baseline done post-F15 (examples/rebaseline.rs); E7 generation verdict was partly an F15 artifact (see EXPERIMENTS E8 part 3).
- Profiling: certification walks are 88% of Certified time on dense graphs (43M calls); SCC recompute 0.009%, exact solves ~0. Memoization tried and REVERTED (F16).
- Adopted: two-phase validation, hd-gate. Flag-only: cone differential (tail benefit only), no-exact. 2x target NOT met (~7-8x remains); the identified route is DAG certification (design in NEXT.md).
- Adversarial review of Cycle 8 changes: spawned 2026-12-02, verdict pending. Unpushed: none.

## 2026-12-02 Cycle 8 formally complete
- Adversarial review: all 6 claims survive (27,120 Certified solves, controls 1,928 FN). Recorded in EXPERIMENTS.md E8 review addendum. Reviewer harness: examples/rev8_hunt.rs.
- Cycle 9 in progress: 9-1 ProofDag comparison done (PROOFDAG_COMPARISON.md), 9-2 pre-measurement done (share potential 99.6% on dense), 9-3 DAG prototype (dag_certify, Req-set fixpoint, cert_dag flag, walk fallback) implemented; three-way comparison + performance evaluation next.

## Autonomous night run 2026-12-02 (coordinator: subagent, branch research/autonomous-c9plus-20261202)
- Worktree: ~/workspace/shogi/rust-tsume-autonomous, base 442c46e
  (canonical tree untouched; its untracked examples/dag_eval.rs
  belongs to the parallel chat and was NOT touched).
- Commits so far: 2bf0344 (C9 hypotheses pre-registered).
- Baseline: release test suite at 442c46e = 154 passed / 0
  failed / 1 ignored (known z010 slow test).
- C9 structured corpora DONE: GHI 800 / mutations 196 /
  random14 500 — zero false verdicts in all modes, zero
  walk-vs-DAG verdict divergences, Unknown unchanged.
  DAG cuts walk calls -75% on random14 but does not improve
  wall time on small graphs (fixpoint overhead dominates),
  as E9 pre-measurement predicted. Dense + hold-out running.
- prod_audit (C9-H5) running.
- Unpushed: all commits on this branch (push not yet tried).

## Autonomous night run — status update (2026-12-02, later)
- PUSH: attempted `git push -u origin research/autonomous-c9plus-20261202`
  -> FAILED (fatal: could not read Username for https://github.com;
  no credentials in VM, as before). All work is preserved as
  local commits on the branch; PR creation needs the usual
  connector snapshot route or a credentialed push by the owner.
- Unpushed commits (442c46e..HEAD): 2bf0344 (C9 hypotheses),
  6ff30c3 (dag_compare + C9 results), C10 pre-registration,
  202c746 (worklist), ecf9779 (term_open), clippy fix,
  2f1fc47 (holdout completions), 901b4b0 (fresh-band +
  tests). See `git log --oneline 442c46e..HEAD` for the
  authoritative list.
- Results summary: DAG certification verdict-equivalent to
  walk on ~2,900 graphs incl. hold-out and fresh bands;
  walk_calls -99.999% on dense; worklist cuts dag_us -59%;
  term_open closes the Theorem-A gap (cert share up on all
  corpora); dense p95 vs oracle improved 8.1x -> ~4.0x
  (sweep DAG, uncontended run) with worklist expected to
  narrow it further (contention-free re-measurement is the
  main leftover). 2x target: NOT yet certified as met.
- prod_audit: still running at last check (no FALSE-SAFE /
  FALSE-UNSAFE lines emitted; it prints those immediately
  when found). Log: /tmp/prod_audit.log (ephemeral) — the
  final summary must be re-run or recovered from the
  process output if the session ends first.
- Adversarial review of C9/C10 claims: dispatched to an
  independent subagent (own worktree
  ~/workspace/shogi/rust-tsume-review-c9); verdicts pending
  at the time of this note.
- Incident: a service restart killed the first prod_audit
  run (~44 min elapsed, ~16 min CPU) before it printed its
  summary; its tee'd log was lost and NO FALSE lines had
  been observed in the log while it ran (weak signal only —
  the run is NOT evidence of completion). prod_audit was
  re-run with direct file output (/tmp/prod_audit2.log).
- Note: the parallel chat committed its own Cycle 9 to the
  canonical tree meanwhile (15ae8fd: Req-set DAG verifier,
  worklist fixpoint, adaptive threshold, 157 tests) —
  independent convergence on the worklist design; the two
  branches will need reconciliation by the owner (this
  branch additionally has term_open, THEOREMS.md,
  LITERATURE.md, hold-out/fresh-band protocol).
- In-flight at coordinator wrap-up (2026-12-02 night):
  (1) prod_audit re-run still executing (log
  /tmp/prod_audit2.log, empty until the final summary —
  the harness prints FALSE-* lines immediately if any
  occur; none seen so far in either run). Recovery:
  `cat /tmp/prod_audit2.log` after completion, or re-run
  `./target/release/examples/prod_audit` uncontended
  (~15-45 min depending on contention).
  (2) Adversarial review (worktree
  ~/workspace/shogi/rust-tsume-review-c9, harness
  examples/adversarial_c9.rs + probe_c9.rs, branched from
  202c746 — i.e. review coverage predates cert_dag_term_open
  ecf9779) still executing its budget-ladder corpora.
  Recovery: read the reviewer's report / its worktree log;
  term_open still needs independent review coverage.
- Adversarial review COMPLETE (see EXPERIMENTS.md E9/E10
  review section): all 4 claims survive, ~22,800 runs, all
  coordinator measurements reproduced exactly. Findings
  c1-c5 recorded; c1's minimal repro is closed by
  term_open (verified via examples/term_open_probe.rs);
  doc comment "iff" fixed; Theorem B capped case
  downgraded to empirical. Unverified corner: fwd900/
  back900 n=26 performance cliff (not a counterexample).
- prod_audit: the re-run was also lost (service restart
  cleared /tmp and the process). Status remains NOT
  COMPLETED. Re-run uncontended:
  ./target/release/examples/prod_audit
