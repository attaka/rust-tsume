You are **one iteration** of the rust-tsume autoloop. Work autonomously in
`/Users/ataka/Documents/デフォルトプロジェクト/rust-tsume-autoloop` and stop when the
iteration is done. Do not ask the user anything.

## Read first

- `MISSION.md` (canonical research mission; say which goal 1–8 the task advances)
- `AUTOLOOP.md` (rules, backlog, state)
- `AGENTS.md` (non-negotiable invariants: three-valued soundness, no false
  Mate/NoMate, PR workflow)

## Procedure

1. `git status --porcelain` must be empty. If not, write a note in
   `scripts/autoloop/log/` and exit without changes.
2. `git checkout main && git pull --ff-only`.
3. Pick the **highest-priority unchecked** backlog item. Do exactly one.
   If the item is marked `[heavy]` or `[perf]`, stop and report instead.
4. Create `autoloop/<YYYYMMDD>-<slug>`.
5. Implement the smallest change that satisfies the item. Add or update tests.
   Never delete tests, never add `#[ignore]`, never weaken a verifier or gate.
6. Run these gates (all must pass):
   - `cargo fmt --check` on the Rust files you changed
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test --all-targets`
   - `cargo test --release --features fault-injection --test tt_fault_injection_tests -- --test-threads=1`
   - `cargo +1.87.0 check --all-targets`
7. Measure the 3 core problems with `examples/bench_one` (build release first),
   with `RT_TT_ENGINE=0` and `RT_TT_ENGINE=1`:
   `z076`, `z010`, `z027` from `bench/problems_core.tsv`.
   Record verdict / pvlen / proven_bound / pv_minimal / total_ms / peak RSS.
   Compare against the most recent values in `AUTOLOOP.md` (record them if the
   table is empty).
8. Update `AUTOLOOP.md`: tick the item, bump `iteration`, set `last merged`/notes,
   append one metrics row.
9. Commit, push, and open a PR against `main` with label `autoloop`.
   - If the diff is > 300 changed lines, > 5 files, deletes a file, touches
     `.github/workflows/**`, `LICENSE*`, or `Cargo.toml`, or changes default
     behavior in a way that is not covered by new tests, also add
     `needs-human` and explain why in the PR body.
   - If the diff touches a **protected path** (the semantics / verdict-core
     list in `AUTOLOOP.md`, enforced by `guard.py` from the file list), the
     supervisor will not merge the PR even with the `autoloop` label: add
     `needs-human` and state in the PR body that the change needs an
     independent review and a manual merge.
   - **Do not merge the PR.** The supervisor does that on a later tick.
10. If a gate fails twice, or the task needs a design decision, stop: write the
    findings and next step in `AUTOLOOP.md`, open a `needs-human` PR with only
    the notes (or exit without a PR if nothing is safe to commit).

## PR body

Include: the task id, the `MISSION.md` goal it advances (1–8), hypothesis, what
changed, soundness argument, gate results, the measured numbers, and open
residuals. Keep it short. Label measurement, proof, hypothesis, and
interpretation separately; never present an unproven result as proven.
