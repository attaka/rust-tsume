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

1. every CI check is green, **or** (GitHub Actions outage only) the local
   gate `scripts/autoloop/local_gate.sh` passed for the exact PR head SHA;
2. it is labeled `autoloop` and **not** `needs-human`;
3. the diff is ≤ 300 changed lines and ≤ 5 files;
4. no file is deleted, no `#[ignore]` or `unsafe` is added;
5. `.github/workflows/**`, `LICENSE*`, and `Cargo.toml` are untouched;
6. `scripts/autoloop/guard.py` accepts it.

Anything else waits for a human. Core verifier changes that do not fit the
budget get `needs-human` even when CI is green.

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
- [ ] A3 [flag] Add `RT_GHI_STRICT=1` path-dependence separation (default
      unchanged; no behavior change without the flag).
- [ ] A4 [flag] Differential tests strict vs current: z076/z010/z027 plus random
      graphs against `oracle_solve`.
- [ ] A5 [safe] Audit `dom_disproven` inserts; add an exact-key replay test.
- [ ] A6 [docs] If A1–A5 are green, document strict mode and propose removing the
      Theorem 2 caveat (`needs-human`).
- [ ] A7 [heavy] Long-mate sanity after strict mode (z206; okamura-2004 at 120 s).
- [ ] B1 [heavy] Refresh the 241-problem corpus baseline (manual, `needs-human`).
- [ ] B2 [perf] BoundedTtDfpn review items from PR #50 (`needs-human`).

## State

- iteration: 2
- last merged: A1 (#61); A2 open for supervisor
- strikes: 0
- started: 2026-12-03
- stop: create `scripts/autoloop/STOP`

## Metrics (append one row per iteration)

| iter | task | PR | CI | z076 | z010 | z027 | notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | A1 | #61 | local pass | mate 3/bound 9/min 1, 72 ms (legacy) / 40 ms (TT), RSS 4.9/45.9 MB | mate 19/bound 19/min 1, 190 ms / 149 ms, RSS 9.1/50.1 MB | mate 11/bound 11/min 1, 21,198 ms / 3,221 ms, RSS 37.9/63.7 MB | GHI family integration tests; default config, 120 s deadline, `RT_TT_MB=64`; legacy/TT |
| 2 | A2 | #69 | local pass | mate 3/bound 9/min 1, 86 ms (legacy) / 41 ms (TT), RSS 4.8/45.8 MB | mate 19/bound 19/min 1, 191 ms / 149 ms, RSS 9.0/49.8 MB | mate 11/bound 11/min 1, 21,316 ms / 3,215 ms, RSS 37.2/63.0 MB | dn==0 HD reuse counters + disproof-reachability audit; same config as iter 1; timings within run-to-run noise |

## Outage fallback

If GitHub Actions has no checks for a PR (outage), the supervisor runs
`scripts/autoloop/local_gate.sh <pr>`: fmt on changed files, clippy `-D
warnings`, debug and release tests, the fault-injection suite, and the 1.87
check, all against the PR head in a throwaway worktree. A pass is recorded in
`scripts/autoloop/gate/<head-sha>` and the guard accepts it only for that SHA.

When Actions recovers, CI is still authoritative: re-run it on `main` and
revert if it goes red.
