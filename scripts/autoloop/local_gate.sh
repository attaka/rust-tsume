#!/bin/zsh
# Local substitute for CI, used only during a GitHub Actions outage.
# Runs the CI gates against the PR head SHA in a throwaway worktree and
# records a pass keyed by that SHA. The guard accepts the key only for the
# exact head commit.
set -u

PR="${1:?PR number}"
REPO="attaka/rust-tsume"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
GATE_DIR="$ROOT/scripts/autoloop/gate"
mkdir -p "$GATE_DIR"

SHA=$(gh pr view "$PR" --repo "$REPO" --json headRefOid --jq .headRefOid) || exit 1
OUT="$GATE_DIR/$SHA"
[[ -f "$OUT" ]] && { echo "gate already passed for $SHA"; exit 0; }

WT=$(mktemp -d "${TMPDIR:-/tmp}/autoloop-gate.XXXXXX")
BR="autoloop-gate-$PR-$SHA"
cleanup() {
  git -C "$ROOT" worktree remove --force "$WT" 2>/dev/null
  git -C "$ROOT" branch -D "$BR" 2>/dev/null
}
trap cleanup EXIT

git -C "$ROOT" fetch -q origin "pull/$PR/head:$BR" || exit 1
git -C "$ROOT" worktree add -q "$WT" "$BR" || exit 1
cd "$WT" || exit 1
export CARGO_TARGET_DIR="$ROOT/target"

fail() { echo "local gate failed: $1" >&2; exit 1; }

BASE=$(git merge-base HEAD origin/main 2>/dev/null || true)
if [[ -n "$BASE" ]]; then
  CHANGED=$(git diff --name-only --diff-filter=AM "$BASE"...HEAD -- '*.rs' || true)
  if [[ -n "$CHANGED" ]]; then
    rustfmt --check --edition 2021 ${=CHANGED} || fail fmt
  fi
fi

cargo clippy --all-targets -- -D warnings || fail clippy
cargo clippy --all-targets --features research-frontier-witness -- -D warnings || fail clippy-frontier
cargo test --all-targets || fail debug-tests
cargo test --release --all-targets || fail release-tests
cargo test --release --all-targets --features research-frontier-witness || fail frontier-tests
cargo test --release --features fault-injection --test tt_fault_injection_tests -- --test-threads=1 || fail fault-injection
cargo +1.87.0 check --all-targets || fail msrv
cargo +1.87.0 check --all-targets --all-features || fail msrv-all-features
cargo package --list --quiet --allow-dirty > package-files.txt || fail package-list
grep -Eq '^(bench|docs|results_foundation)/' package-files.txt && fail package-data
true

echo "ok $(date -u +%FT%TZ)" > "$OUT"
echo "local gate passed: $SHA"
