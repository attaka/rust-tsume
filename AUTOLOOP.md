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

- [ ] A1 [safe] Add GHI counterexample-family integration tests for the legacy
      engine and the verified TT engine (no behavior change).
- [ ] A2 [safe] Instrument `dn == 0 && history_dependent` reuse; assert in tests
      that it never becomes a definite verdict on another path.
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

- iteration: 0
- last merged: —
- strikes: 0
- started: —
- stop: create `scripts/autoloop/STOP`

## Metrics (append one row per iteration)

| iter | task | PR | CI | z076 | z010 | z027 | notes |
| --- | --- | --- | --- | --- | --- | --- | --- |

## Outage fallback

If GitHub Actions has no checks for a PR (outage), the supervisor runs
`scripts/autoloop/local_gate.sh <pr>`: fmt on changed files, clippy `-D
warnings`, debug and release tests, the fault-injection suite, and the 1.87
check, all against the PR head in a throwaway worktree. A pass is recorded in
`scripts/autoloop/gate/<head-sha>` and the guard accepts it only for that SHA.

When Actions recovers, CI is still authoritative: re-run it on `main` and
revert if it goes red.
