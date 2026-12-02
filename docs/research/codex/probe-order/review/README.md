# Independent decisive-move ordering review

Reviewed solver commit `cc5cbd5c970f928075f62ff518fc28429403cf4b` with rustc `1.100.1`. The review found no verdict disagreement or invalid mate certificate in the cases exercised. Strict Clippy reported one new diagnostic in the recursive estimator.

The code promotes a remembered move only if it exactly matches a move in the current generated list. The rotation preserves the relative order of every other move. The estimator records a decisive attack or defence after its child returns without a stop and only if path dependence has not propagated from any examined child. The remembered moves and the promotion counter reset at the start of each solve.

## Verdicts and certificates

The harness runs 22 positions with fresh `ProofDagOnly` solvers in each mode. F disables ordering, FO orders attacks, and FOD orders attacks and defences. All three use the frontier-witness feature, depth 3, a 1,200-node local probe budget, eager estimation, proof retention, and dominance. Each ordinary case has a 300-visit cap. The independent graph oracle reached a verdict for 16 positions. The solvers agreed with the oracle on 15 in each mode and returned `Unknown` on the lone-rook cycle, which the oracle disproved. Across cases where the oracle reached its cap, the modes agreed whenever both returned a definite verdict. Every mate passed the single-line check and the strict DAG checker. A covering replay recomputed the DAG’s forced-mate upper bound and verified its longest defence line. The recomputed bound was at least the oracle’s strict minimum wherever the oracle found a mate. [Harness](src/main.rs) · [Recorded run](logs/verification.txt)

| Check | F | FO | FOD |
|:---|---:|---:|---:|
| Definite agreements with oracle | 15 | 15 | 15 |
| Checked exact mate DAGs | 15 | 15 | 15 |
| Checked mate DAGs with promotions | 0 | 8 | 12 |
| Oracle mates with promotions and a checked DAG | 0 | 5 | 9 |
| Oracle no-mates with promotions | 0 | 0 | 1 |

Eight fixed-budget cases had zero FO promotions and positive FOD promotions. With identical attack ordering and no deadline, the first FOD promotion in each of those cases was therefore defensive. The counter combines attack and defence promotions. FOD recorded seven promotions on `silver_escape` and returned `NoMate`, which the oracle confirmed after enumerating 2,833 positions. FOD also recorded 32 promotions on the lone-rook cycle, where all solver modes returned `Unknown`.

The z076 and z010 certificate checks used a separate 10,000-visit cap. The harness disabled root reconstruction and required direct DAG extraction from the search in each mode. All z076 modes used 54 outer visits and yielded a 230-node DAG with a forced upper bound of 9 plies. z010 used 345, 345, and 344 outer visits in F, FO, and FOD, respectively, and each yielded a 78-node DAG with a forced upper bound of 19 plies. The graph oracle reached its cap on both positions. These certificate controls are separate from the preregistered `ProofOnly` performance pilot.

## Stops and reuse

On z206, a zero visit budget, a 16-visit budget, preset cancellation, a pre-expired deadline, live cancellation, and a live deadline all returned `Unknown`. The harness checked that no exact DAG was exposed after the 16-visit, cancellation, or deadline stops. FO and FOD made promotions before each 16-visit and live stop. Live stops returned in 81–89 ms in the recorded run. After clearing the stop, each reused solver returned `NoMate` with zero promotions on a position with no checking moves. [Recorded run](logs/verification.txt)

## Release tests and Clippy

- The release suite with both research features passed 168 tests. The existing slow `z010_excl_mate_in_19_with_chugai` test was ignored. [Release test log](logs/feature-tests.txt)
- Strict Clippy reported 16 diagnostics at `cc5cbd5` and 15 on its parent `c9f0bfc`. The new `clippy::too_many_arguments` diagnostic is for `estimate` in `src/dfpn.rs`, whose parameter count increased from seven to nine. [Reviewed commit log](logs/clippy.txt) · [Parent log](logs/clippy-baseline.txt)

## Reproduction

From the repository root with the reviewed solver source, run the harness and the release suite. The wall-clock stop rows can vary with system load.

```sh
cargo run --release --locked --target-dir target/probe-order-review \
  --manifest-path docs/research/codex/probe-order/review/Cargo.toml
cargo test --release --locked --features research-probe-order
cargo clippy --all-targets --all-features -- -D warnings
```

Run the same Clippy command at `c9f0bfc` to reproduce the baseline.
