# AUTOLOOP — 24h autonomous improvement loop

Goal: move rust-tsume toward KHO / shtsume parity, **soundness first**.
One iteration = one small, measured, reviewable PR.

## Hard rules

- Never push to `main`. Work on `autoloop/<date>-<slug>`.
- Never delete or weaken tests, verifiers, or quality gates.
- No false `Mate` / `NoMate`. Definite verdicts stay certificate-backed.
- One hypothesis per PR. No drive-by refactors, no mass reformatting.
- Follow `AGENTS.md` (three-valued soundness, PR workflow, experiment discipline).
- If blocked after 3 attempts, stop: write findings, do not force a PR.

## Auto-merge policy (supervisor)

A PR is merged only when **all** of these hold:

1. the local gate `scripts/autoloop/local_gate.sh` passed for the exact PR
   head SHA (CI-equivalent: fmt, clippy default+frontier, debug/release
   tests, frontier tests, fault-injection, MSRV default+all-features,
   package contents);
2. it is labeled `autoloop` and **not** `needs-human`;
3. the diff is ≤ 300 changed lines and ≤ 5 files;
4. no file is deleted, no `#[ignore]` or `unsafe` is added;
5. `.github/workflows/**`, `LICENSE*`, and `Cargo.toml` are untouched;
6. no protected path is touched (item 7);
7. `scripts/autoloop/guard.py` accepts it.

Protected paths (semantics definitions and the verdict core):
`SEMANTICS.md`, `SOUNDNESS.md`, `GHI.md`, `src/sakui.rs`,
`src/mudaai.rs`, `src/dfpn.rs`, `src/tt_dfpn.rs`, `src/shortest.rs`,
`src/shortest_tt.rs`, `src/proof.rs`, `src/proofpieces.rs`,
`src/oracle.rs`, `src/soundness.rs`. A PR touching any of these is
**never auto-merged**, whatever its size, labels, or gate result: it
requires an independent review and a manual merge. The guard decides
this from the PR's file list, not from the `needs-human` label --
that label is applied by the PR author (self-report), and PR #83 (a
sakui semantics change) reached `main` with no label and no review
precisely because the old rule only routed core verifier changes to
a human when they exceeded the size budget. The label stays as a
courtesy signal; it is no longer load-bearing.

Anything else waits for a human.

CI is advisory for autoloop PRs: the local gate decides. When Actions is
available, re-run CI on `main` after merge and revert if it goes red.

## Backlog (top unchecked item; soundness first)

- [x] A1 [safe] Add GHI counterexample-family integration tests for the legacy
      engine and the verified TT engine (no behavior change). Done as
      `tests/ghi_counterexample_family_tests.rs` over the shogi hunt family
      (`GHI.md` §6): oracle parity, legacy stopgap downgrade, verified TT
      proof/disproof certificates.
- [x] A2 [safe] Instrument `dn == 0 && history_dependent` reuse; assert in tests
      that it never becomes a definite verdict on another path. Added
      `hd_disproof_blocked` / `hd_disproof_reused` counters and a
      disproof-reachability audit (`nomate_disproof_touches_history`); new
      family tests pin that safe mode never reuses a path-dependent
      `dn == 0`, a definite `NoMate` never rests on one, and the unsafe
      toggle reproduces the reuse.
- [x] A3 [flag] Add `RT_GHI_STRICT=1` path-dependence separation (default
      unchanged; no behavior change without the flag). Done: strict mode
      refuses `dn == 0` TT entries, disables hand-dominance disproofs, and
      requires the whole disproof subgraph to be history-free for a
      `NoMate` (legacy engine; the TT engine already certifies). Off by
      default; conservative (may downgrade `NoMate` to `Unknown`).
- [ ] A4 [flag] Differential tests strict vs current: z076/z010/z027 plus random
      graphs against `oracle_solve`.
- [ ] A5 [safe] Audit `dom_disproven` inserts; add an exact-key replay test.
- [ ] A6 [docs] If A1–A5 are green, document strict mode and propose removing the
      Theorem 2 caveat (`needs-human`).
- [ ] A7 [heavy] Long-mate sanity after strict mode (z206; okamura-2004 at 120 s).
- [ ] B1 [heavy] Refresh the 241-problem corpus baseline (manual, `needs-human`).
- [ ] B2 [perf] BoundedTtDfpn review items from PR #50 (`needs-human`).

## State

- iteration: 3
- last merged: A1 (#61); A2 (#84); A3 open (PR #94)
- strikes: 0
- started: 2026-12-03
- stop: create `scripts/autoloop/STOP`

## Metrics (append one row per iteration)

| iter | task | PR | CI | z076 | z010 | z027 | notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | A1 | #61 | local pass | mate 3/bound 9/min 1, 72 ms (legacy) / 40 ms (TT), RSS 4.9/45.9 MB | mate 19/bound 19/min 1, 190 ms / 149 ms, RSS 9.1/50.1 MB | mate 11/bound 11/min 1, 21,198 ms / 3,221 ms, RSS 37.9/63.7 MB | GHI family integration tests; default config, 120 s deadline, `RT_TT_MB=64`; legacy/TT |
| 2 | A2 | #84 | local pass | mate 3/bound 9/min 1, 45 ms (legacy) / 22 ms (TT), RSS 16.8/57.4 MB | mate 19/bound 19/min 1, 116 ms / 67 ms, RSS 17.4/57.9 MB | mate 11/bound 11/min 1, 21,975 ms / 1,747 ms, RSS 29.6/57.6 MB | dn==0 HD reuse counters + disproof-reachability audit; redo of closed PR #69 on updated main; same config as iter 1; min of 2 reps, within noise of the main baseline re-measured here (66/21, 106/62, 20,791/1,643 ms) |
| 3 | A3 | #94 | local pass | mate 3/bound 9/min 1, 51 ms (legacy) / 20 ms (TT), RSS 16.7/57.5 MB | mate 19/bound 19/min 1, 104 ms / 61 ms, RSS 17.3/57.8 MB | mate 11/bound 11/min 1, 19,643 ms / 1,637 ms, RSS 32.2/57.5 MB | `RT_GHI_STRICT=1` path-dependence separation: strict rejects `dn==0` TT entries, disables dominance disproofs, gates `NoMate` on an HD-free disproof subgraph; default unchanged; strict legacy gives the same 3 mate rows (53/105/20,936 ms) |

## Outage fallback

If GitHub Actions has no checks for a PR (outage), the supervisor runs
`scripts/autoloop/local_gate.sh <pr>`: fmt on changed files, clippy `-D
warnings`, debug and release tests, the fault-injection suite, and the 1.87
check, all against the PR head in a throwaway worktree. A pass is recorded in
`scripts/autoloop/gate/<head-sha>` and the guard accepts it only for that SHA.

When Actions recovers, CI is still authoritative: re-run it on `main` and
revert if it goes red.
