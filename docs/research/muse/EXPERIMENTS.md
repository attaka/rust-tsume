# Experiments Log (Muse workstream)

One entry per experiment: date, commit SHA, hypothesis,
method, corpus, result, reproduction command. Raw numbers
also land in METRICS.csv.

## E0 — PR #8 baseline (2026-12-01, branch head f6edce3)

- Layer B: reference solver vs `oracle::solve_graph`, 600
  random graphs (4 configs): full agreement; all certificates
  pass local checks.
- Layer A hunt: 5 generator configs × 3 model configs ×
  1,000 seeds = 15,000 comparisons, 0 mismatches. Verdict
  distribution per 5,000 graphs: truth Mate 1,477 / NoMate
  3,523; stopgap+share 1,476 / 1,129 / 2,395 Unknown;
  stopgap+tree 1,477 / 1,105 / 2,418; unsafe+share 1,476 /
  3,514 / 10.
- Hand-built GHI counterexample (14 nodes, true mate in 7):
  unsafe model FalseNoMate; stopgap model correct Mate.
- Layer C: H4/H5/H6 + cancellation invariants hold on the
  shogi corpus with unmodified production solvers.
- Review (external) found 2 verifier bugs (Or-min check,
  mate-leaf in NoMate region); fixed in f6edce3 with
  negative tests. Full suite: 129 passed / 0 failed /
  1 ignored.
- Reproduce: `cargo test --release`,
  `cargo run --release --example hunt_soundness -- --seeds 1000 --nodes 9`

## E1 — Cycle 1: certificate enumeration + mutation (2026-12-01)

- Exhaustive assignments (values None ∪ 0..=2n):
  - cargo test corpus: handcrafted 6 graphs + generated
    n=4 × 12 seeds + n=5 × 4 seeds — accepted set is exactly
    {truth} in every case (C1-H1).
  - Scale run (`examples/cert_hunt.rs`): n=5 × 30 seeds ×
    248,832 assignments = 7.46M assignments, 0 unexpected
    acceptances.
- Single-node mutations of true certificates: n=8 × 100
  seeds in tests (5,000+ mutations, all rejected); scale
  run n=9 × 500 seeds = 85,500 mutations, 0 accepted by
  check_distances, 0 region acceptances over mate roots.
- Finding F5: C1-H2 as originally stated was refuted by the
  enumeration itself (region checker is region-local, not
  global). Hypothesis refined; contract documented and
  pinned by tests. Not a soundness bug.
- Reproduce: `cargo test --release --test soundness_tests`,
  `cargo run --release --example cert_hunt`.

## E1b — Cycle 1 adversarial review + fixes (2026-12-01)

- Independent subagent attacked both checkers without
  access to the author's conclusions: exhaustive n<=3 graph
  space (33,032 graphs incl. duplicate edges, self-loops,
  mate_leaf with children), generated n=4..6 enumeration,
  96,900 structured mutations, 1.2M random assignments,
  9.6M region calls, u32::MAX distance claims. **Neither
  claim was broken.**
- Two secondary findings, both fixed with regression tests:
  F6 (greedy region choice -> GFP existence semantics) and
  F7 (missing input guards -> panics on malformed input).
- After fixes: 17/17 soundness tests, exhaustive and
  mutation scale runs unchanged (0 unexpected acceptances).
- Before/after: checker acceptance on truth corpora is
  identical; acceptance on arbitrary assignments grew
  exactly by the previously-missed valid regions (F6 case),
  rejection of malformed input changed from panic to false.
