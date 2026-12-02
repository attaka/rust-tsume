#!/bin/bash
# Issue #23 continuation driver: Solver excl / allow+filter and
# DfpnSolver Full (Phase S nominal reconstruction) on the L2 corpus
# candidates + verified references. Sequential, cold process per run.
# Usage: run_mudaai_v2.sh <tag> <id> <sfen> <kho_len> [solver_deadline_s] [dfpn_deadline_ms]
set -u
TAG=$1; ID=$2; SFEN=$3; KHO=$4; SDL=${5:-300}; DDL=${6:-300000}
BIN_DIR=~/workspace/shogi/rust-tsume-mudaai-v2/target/release/examples
OUT=~/workspace/shogi/integration-research-20261202/mudaai_v2_raw
mkdir -p "$OUT"
LOG="$OUT/driver.log"
{
  echo "=== $TAG $ID $(date -Is) ==="
  free -m | head -2
  uptime
} >> "$LOG"

MAXP=$((KHO + 6))
for M in excl allow; do
  echo "--- $ID solver-$M" >> "$LOG"
  MV2_SFEN="$SFEN" MV2_METHOD=$M MV2_MAX_PLIES=$MAXP \
    MV2_NODE_LIMIT=60000000 MV2_DEADLINE_MS=$((SDL * 1000)) \
    "$BIN_DIR/mudaai_v2_bench" > "$OUT/${TAG}_${ID}_solver_${M}.out" 2>&1
  cat "$OUT/${TAG}_${ID}_solver_${M}.out" >> "$LOG"
done

echo "--- $ID dfpn-full" >> "$LOG"
RT_BENCH_SFEN="$SFEN" RT_EST_MODE=static RT_DELAYED_INTER=1 \
  RT_BENCH_SOLVE_MODE=full RT_BENCH_DEADLINE_MS=$DDL RT_BENCH_PRINT_PV=1 \
  "$BIN_DIR/bench_one" > "$OUT/${TAG}_${ID}_dfpn_full.out" 2>&1
grep -E "^(BENCH1|PV|FILTERED_PV)" "$OUT/${TAG}_${ID}_dfpn_full.out" >> "$LOG" || true
echo "done $ID" >> "$LOG"
