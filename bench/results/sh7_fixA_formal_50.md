# Phase SH-7 Unified Formal Benchmark (50 works, TT=64MiB, Timeout=10000ms, git=160d9fb)

## Timeout Scope & Certification Tiers
- `proof_only`: 10000ms search-only (no independent certification or minimization)
- `proof_dag_only`: 10000ms end-to-end total (search + ProofDag/DisproofCertificate extraction + independent verification)
- `full`: 10000ms end-to-end total (search + independent proof certification + Phase S shortest-mate certification)
- `nomate` (certified disproof) is strictly separated from `timeout` (`unknown`).

| Config | Solved (M / N / TO) | Rate | Plies Match | Min Cert | False | Search Sum (ms) | All-Works Total (ms) | Common-Solved Total (ms) | Peak RSS (MiB) | Timeouts |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `sh-rust:proof_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 16/50 (32.0%) | 0 | 0 | 7665.6 | 8972.3 | 8778.2 (n=49) | 66.8 | - |
| `sh-rust:proof_dag_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 21/50 (42.0%) | 0 | 0 | 7610.9 | 11286.3 | 11051.7 (n=49) | 103.8 | - |
| `sh-rust:full` | 50/50 (M:50, N:0, TO:0) | 100.0% | 29/50 (58.0%) | 46 | 0 | 7668.2 | 103009.9 | 92990.4 (n=49) | 312.8 | - |
| `rt-native:proof_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 36411.9 | 39236.6 | 29236.5 (n=49) | 79.3 | z182 |
| `rt-native:proof_dag_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 36322.0 | 39338.7 | 29338.6 (n=49) | 249.3 | z182 |
| `rt-native:full` | 49/50 (M:49, N:0, TO:1) | 98.0% | 37/50 (74.0%) | 46 | 0 | 36454.0 | 259429.9 | 249429.8 (n=49) | 465.1 | z182 |
| `hybrid:proof_dag_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 21/50 (42.0%) | 0 | 0 | 7672.4 | 11324.4 | 11081.8 (n=49) | 103.7 | - |
| `hybrid:full` | 50/50 (M:50, N:0, TO:0) | 100.0% | 29/50 (58.0%) | 46 | 0 | 7590.3 | 103067.0 | 93047.8 (n=49) | 368.0 | - |
| `cooperative:proof_dag_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 18/50 (36.0%) | 0 | 0 | 6352.0 | 9767.9 | 9530.6 (n=49) | 108.9 | - |
| `cooperative:full` | 50/50 (M:50, N:0, TO:0) | 100.0% | 29/50 (58.0%) | 46 | 0 | 6354.1 | 101508.4 | 91491.5 (n=49) | 322.1 | - |

## Head-to-Head (`sh-rust`, `hybrid`, `cooperative` vs rivals)

| Subject | Rival | Solve W-L | Speed W-L-T (both solved) |
|---|---|---:|---:|
| `sh-rust:proof_only` | `sh-rust:proof_dag_only` | 0-0 | 48-2-0 |
| `sh-rust:proof_only` | `sh-rust:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_only` | `rt-native:proof_only` | 1-0 | 39-10-0 |
| `sh-rust:proof_only` | `rt-native:proof_dag_only` | 1-0 | 39-9-1 |
| `sh-rust:proof_only` | `rt-native:full` | 1-0 | 48-0-1 |
| `sh-rust:proof_only` | `hybrid:proof_dag_only` | 0-0 | 48-2-0 |
| `sh-rust:proof_only` | `hybrid:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_only` | `cooperative:proof_dag_only` | 0-0 | 34-11-5 |
| `sh-rust:proof_only` | `cooperative:full` | 0-0 | 48-2-0 |
| `sh-rust:proof_dag_only` | `sh-rust:proof_only` | 0-0 | 2-48-0 |
| `sh-rust:proof_dag_only` | `sh-rust:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_dag_only` | `rt-native:proof_only` | 1-0 | 39-10-0 |
| `sh-rust:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 39-10-0 |
| `sh-rust:proof_dag_only` | `rt-native:full` | 1-0 | 49-0-0 |
| `sh-rust:proof_dag_only` | `hybrid:proof_dag_only` | 0-0 | 21-16-13 |
| `sh-rust:proof_dag_only` | `hybrid:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_dag_only` | `cooperative:proof_dag_only` | 0-0 | 11-32-7 |
| `sh-rust:proof_dag_only` | `cooperative:full` | 0-0 | 49-1-0 |
| `sh-rust:full` | `sh-rust:proof_only` | 0-0 | 0-50-0 |
| `sh-rust:full` | `sh-rust:proof_dag_only` | 0-0 | 0-50-0 |
| `sh-rust:full` | `rt-native:proof_only` | 1-0 | 5-44-0 |
| `sh-rust:full` | `rt-native:proof_dag_only` | 1-0 | 5-44-0 |
| `sh-rust:full` | `rt-native:full` | 1-0 | 45-3-1 |
| `sh-rust:full` | `hybrid:proof_dag_only` | 0-0 | 0-50-0 |
| `sh-rust:full` | `hybrid:full` | 0-0 | 21-22-7 |
| `sh-rust:full` | `cooperative:proof_dag_only` | 0-0 | 0-50-0 |
| `sh-rust:full` | `cooperative:full` | 0-0 | 12-33-5 |
| `hybrid:proof_dag_only` | `sh-rust:proof_only` | 0-0 | 2-48-0 |
| `hybrid:proof_dag_only` | `sh-rust:proof_dag_only` | 0-0 | 16-21-13 |
| `hybrid:proof_dag_only` | `sh-rust:full` | 0-0 | 50-0-0 |
| `hybrid:proof_dag_only` | `rt-native:proof_only` | 1-0 | 39-10-0 |
| `hybrid:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 39-10-0 |
| `hybrid:proof_dag_only` | `rt-native:full` | 1-0 | 49-0-0 |
| `hybrid:proof_dag_only` | `hybrid:full` | 0-0 | 50-0-0 |
| `hybrid:proof_dag_only` | `cooperative:proof_dag_only` | 0-0 | 10-37-3 |
| `hybrid:proof_dag_only` | `cooperative:full` | 0-0 | 49-1-0 |
| `hybrid:full` | `sh-rust:proof_only` | 0-0 | 0-50-0 |
| `hybrid:full` | `sh-rust:proof_dag_only` | 0-0 | 0-50-0 |
| `hybrid:full` | `sh-rust:full` | 0-0 | 22-21-7 |
| `hybrid:full` | `rt-native:proof_only` | 1-0 | 5-44-0 |
| `hybrid:full` | `rt-native:proof_dag_only` | 1-0 | 5-44-0 |
| `hybrid:full` | `rt-native:full` | 1-0 | 46-3-0 |
| `hybrid:full` | `hybrid:proof_dag_only` | 0-0 | 0-50-0 |
| `hybrid:full` | `cooperative:proof_dag_only` | 0-0 | 0-50-0 |
| `hybrid:full` | `cooperative:full` | 0-0 | 13-34-3 |
| `cooperative:proof_dag_only` | `sh-rust:proof_only` | 0-0 | 11-34-5 |
| `cooperative:proof_dag_only` | `sh-rust:proof_dag_only` | 0-0 | 32-11-7 |
| `cooperative:proof_dag_only` | `sh-rust:full` | 0-0 | 50-0-0 |
| `cooperative:proof_dag_only` | `rt-native:proof_only` | 1-0 | 44-4-1 |
| `cooperative:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 44-5-0 |
| `cooperative:proof_dag_only` | `rt-native:full` | 1-0 | 49-0-0 |
| `cooperative:proof_dag_only` | `hybrid:proof_dag_only` | 0-0 | 37-10-3 |
| `cooperative:proof_dag_only` | `hybrid:full` | 0-0 | 50-0-0 |
| `cooperative:proof_dag_only` | `cooperative:full` | 0-0 | 50-0-0 |
| `cooperative:full` | `sh-rust:proof_only` | 0-0 | 2-48-0 |
| `cooperative:full` | `sh-rust:proof_dag_only` | 0-0 | 1-49-0 |
| `cooperative:full` | `sh-rust:full` | 0-0 | 33-12-5 |
| `cooperative:full` | `rt-native:proof_only` | 1-0 | 5-44-0 |
| `cooperative:full` | `rt-native:proof_dag_only` | 1-0 | 5-44-0 |
| `cooperative:full` | `rt-native:full` | 1-0 | 47-2-0 |
| `cooperative:full` | `hybrid:proof_dag_only` | 0-0 | 1-49-0 |
| `cooperative:full` | `hybrid:full` | 0-0 | 34-13-3 |
| `cooperative:full` | `cooperative:proof_dag_only` | 0-0 | 0-50-0 |
