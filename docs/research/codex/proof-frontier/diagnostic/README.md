# First-move and trajectory diagnostics

For each of the three works, this pilot compares positions with 25, 45, and 65
published plies remaining. It tests whether giving the exhaustive bounded
builder the published first check is enough to produce a certificate under the
same limits. A forced-first success that the unrestricted arm misses is the
positive signal. The pilot stops after these nine pairs and the controls.

## Proof comparison

The unrestricted arm uses main's bounded AND/OR DAG builder on the root. The
forced-first arm checks that the supplied move is a legal check, charges one root
step, applies it, and invokes the same builder on the defender turn with 64
plies available. It then restores the attack edge. Everything after that attack
is unguided. Both arms run in separate cold processes pinned to CPU 0, with
65 plies, 100,000 shared control steps, a two-second cooperative deadline, and
512 MiB of virtual address space enforced by Linux `RLIMIT_AS`. The runner has
a six-second process timeout and surfaces process errors without assigning a
search verdict.

Every candidate DAG is checked at the original root with the strict independent
checker, which requires exactly all legal defender replies and a legal strict
mate at every leaf. A second verified walk computes the longest certified
defence line. A third traversal rejects an exact board (squares, both hands,
and turn) repeated within any concrete root-to-leaf path, even when repetitions
have distinct DAG IDs. That pass replays shared nodes separately under different
ancestor histories. Build, both verifier walks, and repetition replay all share
the same deadline and step budget. The builder does not retry after a
certificate rejection. A bounded failure, timeout, or rejected certificate stays
`unknown`. The checked upper bound is neither a shortest length nor a
comparison to the entire published line.

All 18 long-suffix trials returned `unknown` at build time. Seventeen hit the
node limit. Forced-first on Ran at residual 25 hit the deadline at 76,032
steps. Both arms on Ran at residual 1 certified a one-ply mate. A synthetic
mate-in-one certified in the forced-first arm while unrestricted exhausted its
budget. These controls show that this harness can distinguish the two arms,
but the source first-check intervention did not recover a long-suffix proof
in this bounded builder. Residual 25-65 is an index into each published line.
In particular, Symmetry's published terminal uses mate modulo interpositions,
while the diagnostic checks strict mate.

The nine roots had 2-15 legal checks. Source first checks were generated in
positions 1-15 and left 1-7 legal replies, including 0-5 interpositions. In
all three Shichijo cases there was only one legal first reply, yet no forced-first
certificate completed. These observations leave later attack ordering and
defence proof cost unresolved. The bounded builder's step counts and results
should not be used as visit counts or verdicts for any engine in the baseline.

`results/proof.csv` records observed work and the four phase splits. The control
step count includes one rejected step when it reports 100,001. The forced
root's checking-move generation is included in total builder elapsed time. Its
manually charged step and move generation do not enter the library's build-call
and move-generation counters. The original long-suffix trials stopped before
verification, so their observed builder metrics are retained. The positive
controls were rerun with the exact path check enabled. Both diagnostic binary
hashes are in `results/manifest.json`. The library source matches main
`2db02d7` and the recorded compiler was `rustc 1.100.1 (20ddd0171 2026-11-25)`.

## Actual search selections

A separate PR #14 observer used Config B (`depth=1, budget=300, lazy=0`),
`ProofOnly`, no warm repeat, a fixed 2,000-visit budget and a two-second internal
guard. This invokes the stock search from SFEN alone. The trace recorded 2,000
selected recursive calls per case after root entry and dropped zero. Its
engine-reported result was Unknown in every case. This was an observational
run and no all-reply proof is inferred from the trace.

The on-trace source ordinal is the position among distinct moves actually
selected at a prefix, ordered by first occurrence. Its context includes the
entire recorded chain of previous source selections. A first departure is
the earliest source ply whose first observed selection differed, even if a
later visit tried the source move. The generated rank, source selection ordinal
and search evaluation are different quantities. The observer follows recursive
calls. A candidate that was generated or estimated without a recursive call
has no selection ordinal. The traces never used the KIF or changed search order.

All nine root source checks were selected, with ordinals 1-6, and seven first
departures were at the root. The first departures for the other two were at
plies 2 (Ran, residual 45, defence) and 7 (Shichijo, residual 45, attack).
Source ancestry was observed through 4-28 plies, depending on the case.
Across 744-1,129 distinct selected child positions per case, 1-29 positions
were selected under more than one ancestor context. Position identity compares
canonical square/hand/turn SFEN and side role. Context is the full ordered
sequence of exact ancestors, not an arena ID, hash, or similar-looking
position. Cross-context observations do not verify repetition safety or
transfer of all legal replies between positions. These results do not
establish the structural gate for a macro experiment.

`results/trajectory.csv` reports whole-trace counts and
`results/trajectory_prefix.csv` reports numeric prefix observations without
moves, private source lines, or raw traces. The published remaining plies do
not serve as a search horizon in the observer.

## Reproduce

Build the standalone crate with Rust and Cargo. Optional traces were recorded
using PR #14 revision `459a9ddecc863e17600e444ef722de5a3d4cf794`, built with both
`research-stagnation,research-frontier-witness` using
`cargo build --release --example bench_one --features research-stagnation,research-frontier-witness`.
The archived trace binary hash is verified against the PR #14 extension
manifest.

```sh
diagnostic=docs/research/codex/proof-frontier/diagnostic
cargo test --release --locked --manifest-path "$diagnostic/Cargo.toml"
cargo build --release --locked --manifest-path "$diagnostic/Cargo.toml"
taskset -c 0 python3 "$diagnostic/run.py" \
  --binary "$diagnostic/target/release/frontier-diagnostic" \
  --trace-binary /path/to/pr14/target/release/examples/bench_one \
  --out /tmp/frontier-diagnostic-rerun
```

Omit `--trace-binary` for the proof comparison alone. The script uses the
tracked coarse and midpoint SFENs, downloads the original KIFs into a private
temporary directory, and checks their SHA-256 digests against the corpus source
list. `--kif-dir` can point to a private copy of the original files. Before
using the source move, the diagnostic replays the suffix to confirm all moves
are legal checks or replies as appropriate. The archive contains no full KIFs,
source prefixes, or unbounded move traces. This is one run per case and arm.
Its timings and deadline-versus-node cutoffs can move with machine load.
