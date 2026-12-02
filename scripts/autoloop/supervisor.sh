#!/bin/zsh
# rust-tsume autoloop supervisor.
#
# Every INTERVAL seconds: merge safe green autoloop PRs, then run one
# iteration agent if no autoloop PR is open. Stops after DURATION, on the
# STOP file, on a lock conflict, or when the Go budget guard trips.
set -u

ROOT="/Users/ataka/Documents/デフォルトプロジェクト/rust-tsume-autoloop"
MODEL="${MODEL:-opencode-go/deepseek-v4.1-flash}"
INTERVAL="${INTERVAL:-1800}"
DURATION="${DURATION:-86400}"
LOG_DIR="$ROOT/scripts/autoloop/log"
LOCK="$ROOT/scripts/autoloop/.lock"

# Keep the machine awake for the whole run.
if [[ -z "${AUTOLOOP_CAFFEINATED:-}" ]]; then
  export AUTOLOOP_CAFFEINATED=1
  exec caffeinate -dimsu zsh "$0" "$@"
fi

mkdir -p "$LOG_DIR"
if ! mkdir "$LOCK" 2>/dev/null; then
  echo "another supervisor holds $LOCK" >&2
  exit 1
fi
trap 'rmdir "$LOCK" 2>/dev/null' EXIT

START=$(date +%s)
cd "$ROOT" || exit 1

log() { echo "[$(date '+%F %T')] $*"; }

budget_ok() {
  local json
  json=$(opencode api get /api/experimental/usage/limits 2>/dev/null) || return 0
  python3 - "$json" <<'PY'
import json, sys
try:
    d = json.loads(sys.argv[1])["data"]["go"]
except Exception:
    sys.exit(0)
if d["rolling"]["percent"] >= 15 or d["weekly"]["percent"] >= 40 or d["monthly"]["percent"] >= 60:
    print(f"budget guard: rolling={d['rolling']['percent']}% weekly={d['weekly']['percent']}% monthly={d['monthly']['percent']}%")
    sys.exit(1)
PY
}

merge_safe_prs() {
  local pr
  for pr in $(gh pr list --label autoloop --state open --json number --jq '.[].number'); do
    local checks_out
    checks_out=$(gh pr checks "$pr" 2>&1)
    if echo "$checks_out" | grep -q "no checks reported"; then
      log "CI unavailable for #$pr; running local gate"
      zsh scripts/autoloop/local_gate.sh "$pr" || { log "local gate failed for #$pr"; continue; }
    fi
    if python3 scripts/autoloop/guard.py "$pr"; then
      log "merging #$pr"
      gh pr merge "$pr" --squash --delete-branch && log "merged #$pr"
    else
      log "guard rejected #$pr (left open)"
    fi
  done
}

run_iteration() {
  local stamp log
  stamp=$(date '+%F-%H%M')
  log="$LOG_DIR/$stamp.log"
  log "starting iteration (log: $log)"
  local runner=(opencode run --auto --model "$MODEL" --title "autoloop $stamp"
                "$(cat scripts/autoloop/iteration.md)")
  if command -v gtimeout >/dev/null 2>&1; then
    gtimeout 2400 "${runner[@]}" >> "$log" 2>&1 || log "iteration exited non-zero"
  elif command -v timeout >/dev/null 2>&1; then
    timeout 2400 "${runner[@]}" >> "$log" 2>&1 || log "iteration exited non-zero"
  else
    "${runner[@]}" >> "$log" 2>&1 || log "iteration exited non-zero"
  fi
  log "iteration finished"
}

while true; do
  TICK_START=$(date +%s)
  now=$TICK_START
  if (( now - START >= DURATION )); then
    log "duration reached; stopping"
    break
  fi
  [[ -f scripts/autoloop/STOP ]] && { log "STOP file; stopping"; break; }
  if ! budget_ok; then
    log "Go budget guard tripped; stopping"
    break
  fi

  git checkout -q main 2>/dev/null && git pull -q --ff-only 2>/dev/null
  merge_safe_prs

  open=$(gh pr list --label autoloop --state open --json number --jq 'length')
  if [[ "${open:-0}" -eq 0 ]]; then
    run_iteration
    # Merge the PR while the context is fresh; the local gate runs here
    # during a GitHub Actions outage.
    merge_safe_prs
  else
    log "$open autoloop PR(s) open; waiting instead of starting a new task"
  fi

  elapsed=$(( $(date +%s) - TICK_START ))
  remaining=$(( INTERVAL - elapsed ))
  (( remaining < 0 )) && remaining=0
  log "tick took ${elapsed}s; sleeping ${remaining}s"
  sleep "$remaining"
done
