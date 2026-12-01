#!/usr/bin/env bash
set -euo pipefail
export PATH=/workspace/work/cargo/bin:$PATH
export RUSTUP_HOME=/workspace/work/rustup
export CARGO_HOME=/workspace/work/cargo
repo=/workspace/work/cycle-selective
scratch=/workspace/work/truncated-data
cd "$repo"
python3 bench/run_matrix.py \
  --problems "$scratch/core.tsv" \
  --configs FP,FW,F --out "$scratch/fixed.csv" \
  --timeout 6 --visit-budget 200 --reps 2 --proof-only \
  --policy-label truncated_fixed_200
python3 bench/run_matrix.py \
  --problems "$scratch/core.tsv" \
  --configs FP,FW,F --out "$scratch/clock.csv" \
  --timeout 6 --visit-budget 100000000 --reps 2 --proof-only \
  --policy-label truncated_clock_6s
python3 bench/run_matrix.py \
  --problems docs/research/codex/truncated-probes/holdout.tsv \
  --configs FP,FW,F --out "$scratch/holdout_fixed.csv" \
  --timeout 6 --visit-budget 200 --reps 2 --proof-only \
  --policy-label truncated_fixed_200
python3 bench/run_matrix.py \
  --problems docs/research/codex/truncated-probes/holdout.tsv \
  --configs FP,FW,F --out "$scratch/holdout_clock.csv" \
  --timeout 6 --visit-budget 100000000 --reps 2 --proof-only \
  --policy-label truncated_clock_6s
