#!/bin/bash
# INT-2 z206 verification chain. One stage at a time (no self-contention).
# Budgets fixed in advance (see INT2_Z206.md):
#   full      Phase S reproduction        deadline 1800s
#   dag49     independent DAG proof <=49   deadline 1200s
#   solver47  Solver strict NoMate @47     deadline 1200s
#   nominal43 Solver nominal Mate @43      deadline  900s
#   nominal41 Solver nominal NoMate @41    deadline  900s
#   verify47  isolated BoundedDfpn @47     deadline  900s
#   sakui     sakui budget 200,000 nodes   external timeout 1500s
cd ~/workspace/shogi/rust-tsume-int1-main || exit 1
OUT=int2_raw_results.txt
{
  echo "=== INT2 chain start $(date -Is) HEAD=$(git rev-parse HEAD) branch=$(git branch --show-current)"
  echo "--- contention snapshot (top CPU processes)"
  ps aux --sort=-%cpu | head -8
} >> "$OUT"

run() {
  local name="$1"; shift
  echo "=== stage $name start $(date -Is)" >> "$OUT"
  "$@" >> "$OUT" 2>&1
  echo "=== stage $name end rc=$? $(date -Is)" >> "$OUT"
}

B=./target/release/examples/int2_z206
B1=./target/release/examples/int1_z206

run full      timeout 1860 env INT2_STAGE=full      INT2_DEADLINE_MS=1800000 "$B"
run dag49     timeout 1260 env INT2_STAGE=dag49     INT2_DEADLINE_MS=1200000 "$B"
run solver47  timeout 1260 env INT2_STAGE=solver47  INT2_DEADLINE_MS=1200000 "$B"
run nominal43 timeout  960 env INT2_STAGE=nominal43 INT2_DEADLINE_MS=900000  "$B"
run nominal41 timeout  960 env INT2_STAGE=nominal41 INT2_DEADLINE_MS=900000  "$B"
run verify47  timeout  960 env INT1_STAGE=verify47  INT1_DEADLINE_MS=900000  "$B1"
run sakui     timeout 1500 env INT1_STAGE=nominal   INT1_SAKUI_BUDGET=200000 "$B1"

echo "=== INT2 chain done $(date -Is)" >> "$OUT"
