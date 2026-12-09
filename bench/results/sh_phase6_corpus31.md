# Phase SH-6 Formal Benchmark (31 works, TT=64MiB, Timeout=10000ms, git=8f645ec)

| Config | Solved | Rate | Plies Match | Sakui Match | Min Cert | False | Search Sum (ms) | Total Sum (ms) | Peak RSS (MiB) | Timeouts |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `sh-rust:proof_only` | 27/31 (M:26, N:1) | 87.1% | 7/27 (25.9%) | N/A (private KIF) | 0 | 0 | 13678.5 | 14251.0 | 66.8 | z087, z162, okamura-2004, met-nomate-2 |
| `sh-rust:proof_dag_only` | 25/31 (M:25, N:0) | 80.6% | 10/27 (37.0%) | N/A (private KIF) | 0 | 0 | 13625.4 | 17942.2 | 77.9 | z045, z087, z162, okamura-2004, met-nomate-1, met-nomate-2 |
| `sh-rust:full` | 25/31 (M:25, N:0) | 80.6% | 19/27 (70.4%) | N/A (private KIF) | 21 | 0 | 13609.6 | 88470.5 | 668.6 | z045, z087, z162, okamura-2004, met-nomate-1, met-nomate-2 |
| `sh-native:proof_only` | 30/31 (M:28, N:2) | 96.8% | 22/27 (81.5%) | N/A (private KIF) | 0 | 0 | 16788.7 | 16789.0 | 75.3 | okamura-2004 |
| `sh-native:proof_dag_only` | 28/31 (M:28, N:0) | 90.3% | 22/27 (81.5%) | N/A (private KIF) | 0 | 0 | 17255.5 | 18139.3 | 87.8 | okamura-2004, met-nomate-1, met-nomate-2 |
| `rt-native:proof_only` | 29/31 (M:28, N:1) | 93.5% | 3/27 (11.1%) | N/A (private KIF) | 0 | 0 | 32170.5 | 37045.0 | 235.9 | okamura-2004, met-nomate-2 |
| `rt-native:proof_dag_only` | 29/31 (M:28, N:1) | 93.5% | 3/27 (11.1%) | N/A (private KIF) | 0 | 0 | 32035.5 | 36983.1 | 236.0 | okamura-2004, met-nomate-2 |
| `rt-native:full` | 29/31 (M:28, N:1) | 93.5% | 20/27 (74.1%) | N/A (private KIF) | 25 | 0 | 31838.4 | 170072.0 | 523.4 | okamura-2004, met-nomate-2 |
| `shtsume:proof_only` | 30/31 (M:28, N:2) | 96.8% | 22/27 (81.5%) | N/A (private KIF) | 0 | 1 | 15755.3 | 15755.3 | 74.9 | - |

## Head-to-Head (`sh-rust:proof_dag_only` and `sh-rust:proof_only` vs rivals)

| Subject | Rival | Solve W-L | Speed W-L-T (both solved) |
|---|---|---:|---:|
| `sh-rust:proof_only` | `sh-rust:proof_dag_only` | 2-0 | 19-4-2 |
| `sh-rust:proof_only` | `sh-rust:full` | 2-0 | 23-1-1 |
| `sh-rust:proof_only` | `sh-native:proof_only` | 0-3 | 17-10-0 |
| `sh-rust:proof_only` | `sh-native:proof_dag_only` | 1-2 | 20-6-0 |
| `sh-rust:proof_only` | `rt-native:proof_only` | 0-2 | 19-7-1 |
| `sh-rust:proof_only` | `rt-native:proof_dag_only` | 0-2 | 19-8-0 |
| `sh-rust:proof_only` | `rt-native:full` | 0-2 | 24-2-1 |
| `sh-rust:proof_only` | `shtsume:proof_only` | 0-3 | 11-16-0 |
| `sh-rust:proof_dag_only` | `sh-rust:proof_only` | 0-2 | 4-19-2 |
| `sh-rust:proof_dag_only` | `sh-rust:full` | 0-0 | 23-0-2 |
| `sh-rust:proof_dag_only` | `sh-native:proof_only` | 0-5 | 11-13-1 |
| `sh-rust:proof_dag_only` | `sh-native:proof_dag_only` | 0-3 | 15-9-1 |
| `sh-rust:proof_dag_only` | `rt-native:proof_only` | 0-4 | 18-7-0 |
| `sh-rust:proof_dag_only` | `rt-native:proof_dag_only` | 0-4 | 18-7-0 |
| `sh-rust:proof_dag_only` | `rt-native:full` | 0-4 | 23-0-2 |
| `sh-rust:proof_dag_only` | `shtsume:proof_only` | 0-5 | 6-19-0 |
| `sh-rust:full` | `sh-rust:proof_only` | 0-2 | 1-23-1 |
| `sh-rust:full` | `sh-rust:proof_dag_only` | 0-0 | 0-23-2 |
| `sh-rust:full` | `sh-native:proof_only` | 0-5 | 3-22-0 |
| `sh-rust:full` | `sh-native:proof_dag_only` | 0-3 | 3-22-0 |
| `sh-rust:full` | `rt-native:proof_only` | 0-4 | 1-24-0 |
| `sh-rust:full` | `rt-native:proof_dag_only` | 0-4 | 1-24-0 |
| `sh-rust:full` | `rt-native:full` | 0-4 | 19-4-2 |
| `sh-rust:full` | `shtsume:proof_only` | 0-5 | 0-25-0 |
