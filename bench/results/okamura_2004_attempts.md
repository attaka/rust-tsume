# okamura-2004 attempts (2026-12-03)

Machine: Apple M2, macOS 27.0.1, `target/release/examples/bench_one`, one cold
run per configuration. SFEN from `bench/problems_phase_t.tsv` (not embedded).

| config | mode | deadline | verdict | proof_ms | visits | TT nodes | max_depth | peak RSS |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| TT 64 MB, 100M visits | Full | 300 s | Unknown | 263,034 | 100,000,001 | 1,048,576 | 60 | 44 MB |
| TT 64 MB, 100M visits | ProofDagOnly | 300 s | Unknown | 269,865 | 100,000,001 | 1,048,576 | 60 | 44 MB |
| legacy, lazy + delayed inter | ProofDagOnly | 300 s | Unknown | 187,323 | 1,027,948 | 3,000,001 arena | 64 | 516 MB |
| TT 256 MB, 500M visits | ProofDagOnly | 300 s | Unknown | 299,962 | 109,456,640 | 4,127,494 | 59 | 167 MB |

## What stopped each run

- **TT 64 MB**: the 100M **visit budget**, not the deadline (263–270 s).
  The engine processes ~365–380k visits/s, so 300 s yields roughly 110M visits.
- **legacy lazy + delayed**: the 3,000,001-node **arena cap** at 187 s.
  `est_nodes = 336,838,069` confirms estimation dominates (AGENTS §5-2).
- **TT 256 MB, 500M visits**: the 300 s **deadline** (299,962 ms, 109M visits).
  A larger TT did not change the result at this time scale.

## Conclusion (measurement)

okamura-2004 is not reachable at 300 s with the current engine. The limiting
factors are estimation cost and visits/s, not a single tunable budget. The
next experiments should target estimation cost (adaptive/lazy estimation for
the TT path), a longer deadline (10–30 min), or a different proof search — not
another TT-size sweep.
