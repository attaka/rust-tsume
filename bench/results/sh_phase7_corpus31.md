# Phase SH-7 Unified Formal Benchmark (31 works, TT=64MiB, Timeout=10000ms, git=87adf3c)

## Timeout Scope & Certification Tiers
- `proof_only`: 10000ms search-only (no independent certification or minimization)
- `proof_dag_only`: 10000ms end-to-end total (search + ProofDag/DisproofCertificate extraction + independent verification)
- `full`: 10000ms end-to-end total (search + independent proof certification + Phase S shortest-mate certification)
- `nomate` (certified disproof) is strictly separated from `timeout` (`unknown`).

| Config | Solved (M / N / TO) | Rate | Plies Match | Min Cert | False | Search Sum (ms) | All-Works Total (ms) | Common-Solved Total (ms) | Peak RSS (MiB) | Timeouts |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `sh-rust:proof_only` | 29/31 (M:28, N:1, TO:2) | 93.5% | 7/27 (25.9%) | 0 | 0 | 14242.9 | 14883.1 | 4870.4 (n=29) | 66.8 | okamura-2004, met-nomate-2 |
| `sh-rust:proof_dag_only` | 30/31 (M:28, N:2, TO:1) | 96.8% | 10/27 (37.0%) | 0 | 0 | 14285.9 | 15757.8 | 5744.9 (n=29) | 81.5 | okamura-2004 |
| `sh-rust:full` | 30/31 (M:28, N:2, TO:1) | 96.8% | 20/27 (74.1%) | 24 | 0 | 14351.2 | 95346.8 | 85334.1 (n=29) | 287.4 | okamura-2004 |
| `rt-native:proof_only` | 29/31 (M:28, N:1, TO:2) | 93.5% | 3/27 (11.1%) | 0 | 0 | 33624.4 | 34983.6 | 24979.2 (n=29) | 57.5 | okamura-2004, met-nomate-2 |
| `rt-native:proof_dag_only` | 29/31 (M:28, N:1, TO:2) | 93.5% | 3/27 (11.1%) | 0 | 0 | 32458.8 | 33962.2 | 23958.0 (n=29) | 249.3 | okamura-2004, met-nomate-2 |
| `rt-native:full` | 29/31 (M:28, N:1, TO:2) | 93.5% | 20/27 (74.1%) | 25 | 0 | 32732.9 | 164892.0 | 154887.6 (n=29) | 408.3 | okamura-2004, met-nomate-2 |
| `hybrid:proof_dag_only` | 30/31 (M:28, N:2, TO:1) | 96.8% | 10/27 (37.0%) | 0 | 0 | 14437.9 | 15948.6 | 5936.2 (n=29) | 81.5 | okamura-2004 |
| `hybrid:full` | 30/31 (M:28, N:2, TO:1) | 96.8% | 20/27 (74.1%) | 24 | 0 | 14323.2 | 95171.4 | 85159.4 (n=29) | 287.4 | okamura-2004 |
| `cooperative:proof_dag_only` | 30/31 (M:28, N:2, TO:1) | 96.8% | 8/27 (29.6%) | 0 | 0 | 14207.0 | 15687.3 | 5676.2 (n=29) | 74.2 | okamura-2004 |
| `cooperative:full` | 30/31 (M:28, N:2, TO:1) | 96.8% | 20/27 (74.1%) | 24 | 0 | 14094.0 | 94262.5 | 84251.4 (n=29) | 312.1 | okamura-2004 |
| `shtsume:proof_only` | 30/31 (M:28, N:2, TO:0) | 96.8% | 22/27 (81.5%) | 0 | 1 | 18359.3 | 18359.3 | 8267.5 (n=29) | 74.9 | - |

## Head-to-Head (`sh-rust`, `hybrid`, `cooperative` vs rivals)

| Subject | Rival | Solve W-L | Speed W-L-T (both solved) |
|---|---|---:|---:|
| `sh-rust:proof_only` | `sh-rust:proof_dag_only` | 0-1 | 22-2-5 |
| `sh-rust:proof_only` | `sh-rust:full` | 0-1 | 26-1-2 |
| `sh-rust:proof_only` | `rt-native:proof_only` | 0-0 | 21-7-1 |
| `sh-rust:proof_only` | `rt-native:proof_dag_only` | 0-0 | 21-8-0 |
| `sh-rust:proof_only` | `rt-native:full` | 0-0 | 26-2-1 |
| `sh-rust:proof_only` | `hybrid:proof_dag_only` | 0-1 | 23-1-5 |
| `sh-rust:proof_only` | `hybrid:full` | 0-1 | 26-1-2 |
| `sh-rust:proof_only` | `cooperative:proof_dag_only` | 0-1 | 19-10-0 |
| `sh-rust:proof_only` | `cooperative:full` | 0-1 | 26-3-0 |
| `sh-rust:proof_only` | `shtsume:proof_only` | 0-1 | 10-19-0 |
| `sh-rust:proof_dag_only` | `sh-rust:proof_only` | 1-0 | 2-22-5 |
| `sh-rust:proof_dag_only` | `sh-rust:full` | 0-0 | 26-0-4 |
| `sh-rust:proof_dag_only` | `rt-native:proof_only` | 1-0 | 21-7-1 |
| `sh-rust:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 21-8-0 |
| `sh-rust:proof_dag_only` | `rt-native:full` | 1-0 | 26-1-2 |
| `sh-rust:proof_dag_only` | `hybrid:proof_dag_only` | 0-0 | 11-7-12 |
| `sh-rust:proof_dag_only` | `hybrid:full` | 0-0 | 26-0-4 |
| `sh-rust:proof_dag_only` | `cooperative:proof_dag_only` | 0-0 | 8-19-3 |
| `sh-rust:proof_dag_only` | `cooperative:full` | 0-0 | 26-4-0 |
| `sh-rust:proof_dag_only` | `shtsume:proof_only` | 0-0 | 6-24-0 |
| `sh-rust:full` | `sh-rust:proof_only` | 1-0 | 1-26-2 |
| `sh-rust:full` | `sh-rust:proof_dag_only` | 0-0 | 0-26-4 |
| `sh-rust:full` | `rt-native:proof_only` | 1-0 | 1-27-1 |
| `sh-rust:full` | `rt-native:proof_dag_only` | 1-0 | 2-27-0 |
| `sh-rust:full` | `rt-native:full` | 1-0 | 21-6-2 |
| `sh-rust:full` | `hybrid:proof_dag_only` | 0-0 | 1-26-3 |
| `sh-rust:full` | `hybrid:full` | 0-0 | 14-8-8 |
| `sh-rust:full` | `cooperative:proof_dag_only` | 0-0 | 0-30-0 |
| `sh-rust:full` | `cooperative:full` | 0-0 | 11-17-2 |
| `sh-rust:full` | `shtsume:proof_only` | 0-0 | 1-29-0 |
| `hybrid:proof_dag_only` | `sh-rust:proof_only` | 1-0 | 1-23-5 |
| `hybrid:proof_dag_only` | `sh-rust:proof_dag_only` | 0-0 | 7-11-12 |
| `hybrid:proof_dag_only` | `sh-rust:full` | 0-0 | 26-1-3 |
| `hybrid:proof_dag_only` | `rt-native:proof_only` | 1-0 | 21-8-0 |
| `hybrid:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 21-8-0 |
| `hybrid:proof_dag_only` | `rt-native:full` | 1-0 | 26-2-1 |
| `hybrid:proof_dag_only` | `hybrid:full` | 0-0 | 26-0-4 |
| `hybrid:proof_dag_only` | `cooperative:proof_dag_only` | 0-0 | 6-24-0 |
| `hybrid:proof_dag_only` | `cooperative:full` | 0-0 | 26-4-0 |
| `hybrid:proof_dag_only` | `shtsume:proof_only` | 0-0 | 5-25-0 |
| `hybrid:full` | `sh-rust:proof_only` | 1-0 | 1-26-2 |
| `hybrid:full` | `sh-rust:proof_dag_only` | 0-0 | 0-26-4 |
| `hybrid:full` | `sh-rust:full` | 0-0 | 8-14-8 |
| `hybrid:full` | `rt-native:proof_only` | 1-0 | 1-27-1 |
| `hybrid:full` | `rt-native:proof_dag_only` | 1-0 | 1-28-0 |
| `hybrid:full` | `rt-native:full` | 1-0 | 20-4-5 |
| `hybrid:full` | `hybrid:proof_dag_only` | 0-0 | 0-26-4 |
| `hybrid:full` | `cooperative:proof_dag_only` | 0-0 | 0-30-0 |
| `hybrid:full` | `cooperative:full` | 0-0 | 7-18-5 |
| `hybrid:full` | `shtsume:proof_only` | 0-0 | 1-29-0 |
| `cooperative:proof_dag_only` | `sh-rust:proof_only` | 1-0 | 10-19-0 |
| `cooperative:proof_dag_only` | `sh-rust:proof_dag_only` | 0-0 | 19-8-3 |
| `cooperative:proof_dag_only` | `sh-rust:full` | 0-0 | 30-0-0 |
| `cooperative:proof_dag_only` | `rt-native:proof_only` | 1-0 | 28-1-0 |
| `cooperative:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 28-1-0 |
| `cooperative:proof_dag_only` | `rt-native:full` | 1-0 | 29-0-0 |
| `cooperative:proof_dag_only` | `hybrid:proof_dag_only` | 0-0 | 24-6-0 |
| `cooperative:proof_dag_only` | `hybrid:full` | 0-0 | 30-0-0 |
| `cooperative:proof_dag_only` | `cooperative:full` | 0-0 | 26-0-4 |
| `cooperative:proof_dag_only` | `shtsume:proof_only` | 0-0 | 7-19-4 |
| `cooperative:full` | `sh-rust:proof_only` | 1-0 | 3-26-0 |
| `cooperative:full` | `sh-rust:proof_dag_only` | 0-0 | 4-26-0 |
| `cooperative:full` | `sh-rust:full` | 0-0 | 17-11-2 |
| `cooperative:full` | `rt-native:proof_only` | 1-0 | 4-25-0 |
| `cooperative:full` | `rt-native:proof_dag_only` | 1-0 | 4-25-0 |
| `cooperative:full` | `rt-native:full` | 1-0 | 25-3-1 |
| `cooperative:full` | `hybrid:proof_dag_only` | 0-0 | 4-26-0 |
| `cooperative:full` | `hybrid:full` | 0-0 | 18-7-5 |
| `cooperative:full` | `cooperative:proof_dag_only` | 0-0 | 0-26-4 |
| `cooperative:full` | `shtsume:proof_only` | 0-0 | 2-27-1 |
