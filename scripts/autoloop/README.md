# autoloop

24h autonomous improvement loop for rust-tsume. Controlled by
[`AUTOLOOP.md`](../../AUTOLOOP.md).

## Files

- `iteration.md` — prompt for one agent iteration (one task, one PR).
- `supervisor.sh` — wakes every 30 min, merges safe green PRs, runs one
  iteration, and stops after 24h or when the Go budget guard trips.
- `guard.py` — auto-merge policy (labels, CI, diff size, protected files).
- `local_gate.sh` — CI-equivalent local gates for GitHub Actions outages,
  keyed by the PR head SHA.

## Start

```sh
# in the autoloop worktree (main, clean)
zsh scripts/autoloop/supervisor.sh
```

The supervisor runs under `caffeinate` so the machine stays awake.

The local gate is authoritative: CI is advisory. Run CI on `main` after
merge as a backstop and revert on red.

## Stop

```sh
touch scripts/autoloop/STOP
```

or kill the supervisor process. The lock lives at `scripts/autoloop/.lock`.

## Budget

The supervisor checks OpenCode Go usage before every iteration and stops when:

- 5h rolling ≥ 15%
- weekly ≥ 40%
- monthly ≥ 60%

Adjust the thresholds in `supervisor.sh` if needed.

## Safety

- PRs are merged only after `local_gate.sh` passes for the exact head SHA
  (CI-equivalent local tests) and `guard.py` accepts the size/labels/paths
  (≤300 lines, ≤5 files, no deleted files, no `#[ignore]`/`unsafe`,
  protected files untouched, no `needs-human` label).
- PRs touching a protected path (semantics definitions and the verdict
  core, listed in `AUTOLOOP.md` and `guard.py`) are never auto-merged:
  the guard rejects them from the diff itself, regardless of labels.
  They need an independent review and a manual merge. The guard's
  decision logic is covered by `test_guard.py`.
- Everything else is left open for a human.
- The loop never pushes to `main` directly.
