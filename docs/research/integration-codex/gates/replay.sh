#!/usr/bin/env bash
set -euo pipefail

qa=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
baseline=$(cd -- "$1" && pwd)
candidate=$(cd -- "$2" && pwd)
output=$3
shift 3

mkdir -p "$output"
output=$(cd -- "$output" && pwd)
python3 "$qa/prepare_corpus.py" "$baseline" "$output/positions.tsv" "$@" 2> "$output/coverage.log"
sha256sum "$output/positions.tsv" > "$output/positions.sha256"

for label in baseline candidate; do
    checkout=$baseline
    if [[ $label == candidate ]]; then
        checkout=$candidate
    fi
    build="$output/harness-$label"
    mkdir -p "$build/src"
    cp "$qa/gate.rs" "$build/src/main.rs"
    printf '[package]\nname = "integration-gate"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\nrust-tsume = { path = "%s" }\n' "$checkout" > "$build/Cargo.toml"
    git -C "$checkout" rev-parse HEAD > "$output/$label.sha"
    git -C "$checkout" status --porcelain > "$output/$label.status"
    CARGO_TARGET_DIR="$build/target" cargo build --release --manifest-path "$build/Cargo.toml" > "$output/$label.build.log" 2>&1
    binary="$build/target/release/integration-gate"
    if [[ $label == baseline ]]; then
        "$binary" generate "$output/positions.tsv" > "$output/generated.tsv"
    fi
    "$binary" dump "$output/positions.tsv" > "$output/$label.ordered-roots.tsv"
    "$binary" dump "$output/generated.tsv" > "$output/$label.ordered-generated.tsv"
    "$binary" perft "$output/positions.tsv" 7 > "$output/$label.perft.tsv"
done

for gate in ordered-roots ordered-generated perft; do
    diff -u "$output/baseline.$gate.tsv" "$output/candidate.$gate.tsv" > "$output/$gate.diff"
done
wc -l "$output/positions.tsv" "$output/generated.tsv"
