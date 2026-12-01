# Independent Phase E review

Reviewed solver commit `521829ebe1f9c018711455cf65cf729b4a407e31` with rustc `1.100.1`. The harness ran the graph oracle and a fresh DFPN solver per position and mode. The exact DAG checker validated every mate, and the covering verifier recomputed its forced upper bound and longest line. Where the oracle knew the shortest forced mate, that distance was at most the independently verified DAG bound. [Raw results](verification.txt)

| Local probe cap | Oracle decided / tried | Definite agreements | Exact mate DAGs checked | FW/FP cutoff-positive mate DAGs |
|---:|---:|---:|---:|---:|
| 1,200 (pilot setting) | 13 / 17 | 36 | 36 | 4 |
| 4 (forced cutoffs) | 6 / 6 | 15 | 12 | 8 |
| 1 (forced cutoffs on no-mate positions) | 2 / 2 | 6 | 0 | 0 |

- At cap 1,200, `capture_mate` and `z076` each yielded a strictly checked DAG in all modes. FW encountered local cutoffs and FP made effective prefix refinements on both. Both positions reached the oracle cap. `drop_and_reverse` also reached the oracle cap, and all modes reported `NoMate` without independent adjudication of that verdict. All modes returned `Unknown` on the oracle-capped `uchifuzume` fixture.
- At cap 4, `central_stock`, `z076_no_def_stock`, and `z076_defender_gold` combined an oracle verdict, FW local cutoffs, FP refinements that changed the estimate relative to width, and strictly checked DAGs for all modes. The oracle refuted `lone_rook_cycle`, where all modes returned `Unknown` under the existing GHI safeguard even when FP exercised refinements.
- At cap 1, all modes matched the oracle's `NoMate` on `solo_pawn` and `corner_gold` after local cutoffs. FP had zero effective refinements on both because every estimate stopped before completing a child. The cap-1 and cap-4 runs check behavior under forced truncation. The preregistered pilot measures performance separately.
- On z206 in `ProofOnly`, every mode returned `Unknown` on a zero visit budget, a three-visit limit after genuine local probe cutoffs, a preset cancellation, an expired deadline, live cancellation, and a live deadline. The preset stops returned at zero visits during root lookup. Each live stop returned after roughly 60 ms, with prior local cutoffs in all modes and prior effective refinements in FP. The harness exercises the external-stop behavior of the complete solve. The implementation selects the partial estimate only for a local `NodeBudget` on the probe root, keeps both counts positive, passes through accumulated history dependence, and returns no proof witness on that path.

The release tests with `research-truncated-probes` had 151 passes, zero failures, and one pre-existing ignored z010 case. Strict `cargo clippy --all-targets --all-features -- -D warnings` failed with 15 library diagnostics on the immediate parent `2944bd9`, and 18 at `521829e`. The three added diagnostics are an eighth argument to `estimate`, eight arguments on `truncated_result`, and a collapsible `if` in `truncated_result`. This review records those findings without changing the solver.

Run from the repository root.

```sh
cargo run --release --locked --target-dir target/truncated-probe-review \
  --manifest-path docs/research/codex/truncated-probes/review/Cargo.toml
```
