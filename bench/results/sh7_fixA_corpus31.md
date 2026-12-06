# Phase SH-7 Unified Formal Benchmark (31 works, TT=64MiB, Timeout=10000ms, git=160d9fb)

## Timeout Scope & Certification Tiers
- `proof_only`: 10000ms search-only (no independent certification or minimization)
- `proof_dag_only`: 10000ms end-to-end total (search + ProofDag/DisproofCertificate extraction + independent verification)
- `full`: 10000ms end-to-end total (search + independent proof certification + Phase S shortest-mate certification)
- `nomate` (certified disproof) is strictly separated from `timeout` (`unknown`).

| Config | Solved (M / N / TO) | Rate | Plies Match | Min Cert | False | Search Sum (ms) | All-Works Total (ms) | Common-Solved Total (ms) | Peak RSS (MiB) | Timeouts |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `sh-rust:proof_dag_only` | 30/31 (M:28, N:2, TO:1) | 96.8% | 10/27 (37.0%) | 0 | 0 | 14132.8 | 15560.2 | 5547.8 (n=29) | 81.4 | okamura-2004 |
| `sh-rust:full` | 30/31 (M:28, N:2, TO:1) | 96.8% | 21/27 (77.8%) | 25 | 0 | 14135.3 | 82561.6 | 72548.7 (n=29) | 328.8 | okamura-2004 |
| `rt-native:proof_dag_only` | 29/31 (M:28, N:1, TO:2) | 93.5% | 3/27 (11.1%) | 0 | 0 | 31426.2 | 32852.3 | 22847.5 (n=29) | 249.3 | okamura-2004, met-nomate-2 |
| `rt-native:full` | 29/31 (M:28, N:1, TO:2) | 93.5% | 20/27 (74.1%) | 25 | 0 | 31466.3 | 161056.7 | 151052.4 (n=29) | 464.5 | okamura-2004, met-nomate-2 |
| `cooperative:proof_dag_only` | 30/31 (M:28, N:2, TO:1) | 96.8% | 8/27 (29.6%) | 0 | 0 | 13912.2 | 15346.2 | 5335.2 (n=29) | 72.5 | okamura-2004 |
| `cooperative:full` | 30/31 (M:28, N:2, TO:1) | 96.8% | 21/27 (77.8%) | 25 | 0 | 13950.7 | 81876.0 | 71865.2 (n=29) | 300.6 | okamura-2004 |

## Head-to-Head (`sh-rust`, `hybrid`, `cooperative` vs rivals)

| Subject | Rival | Solve W-L | Speed W-L-T (both solved) |
|---|---|---:|---:|
| `sh-rust:proof_dag_only` | `sh-rust:full` | 0-0 | 27-1-2 |
| `sh-rust:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 21-6-2 |
| `sh-rust:proof_dag_only` | `rt-native:full` | 1-0 | 27-1-1 |
| `sh-rust:proof_dag_only` | `cooperative:proof_dag_only` | 0-0 | 8-18-4 |
| `sh-rust:proof_dag_only` | `cooperative:full` | 0-0 | 25-5-0 |
| `sh-rust:full` | `sh-rust:proof_dag_only` | 0-0 | 1-27-2 |
| `sh-rust:full` | `rt-native:proof_dag_only` | 1-0 | 2-25-2 |
| `sh-rust:full` | `rt-native:full` | 1-0 | 23-4-2 |
| `sh-rust:full` | `cooperative:proof_dag_only` | 0-0 | 0-30-0 |
| `sh-rust:full` | `cooperative:full` | 0-0 | 9-21-0 |
| `cooperative:proof_dag_only` | `sh-rust:proof_dag_only` | 0-0 | 18-8-4 |
| `cooperative:proof_dag_only` | `sh-rust:full` | 0-0 | 30-0-0 |
| `cooperative:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 27-2-0 |
| `cooperative:proof_dag_only` | `rt-native:full` | 1-0 | 29-0-0 |
| `cooperative:proof_dag_only` | `cooperative:full` | 0-0 | 26-0-4 |
| `cooperative:full` | `sh-rust:proof_dag_only` | 0-0 | 5-25-0 |
| `cooperative:full` | `sh-rust:full` | 0-0 | 21-9-0 |
| `cooperative:full` | `rt-native:proof_dag_only` | 1-0 | 5-24-0 |
| `cooperative:full` | `rt-native:full` | 1-0 | 26-2-1 |
| `cooperative:full` | `cooperative:proof_dag_only` | 0-0 | 0-26-4 |
