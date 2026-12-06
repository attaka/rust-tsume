# Phase SH-7 Unified Formal Benchmark (50 works, TT=64MiB, Timeout=10000ms, git=beb64f1)

## Timeout Scope & Certification Tiers
- `proof_only`: 10000ms search-only (no independent certification or minimization)
- `proof_dag_only`: 10000ms end-to-end total (search + ProofDag/DisproofCertificate extraction + independent verification)
- `full`: 10000ms end-to-end total (search + independent proof certification + Phase S shortest-mate certification)
- `nomate` (certified disproof) is strictly separated from `timeout` (`unknown`).

| Config | Solved (M / N / TO) | Rate | Plies Match | Min Cert | False | Search Sum (ms) | All-Works Total (ms) | Common-Solved Total (ms) | Peak RSS (MiB) | Timeouts |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `main:proof_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 38932.6 | 52038.3 | 42038.0 (n=49) | 255.8 | z182 |
| `main:proof_dag_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 38776.6 | 51987.5 | 41987.5 (n=49) | 255.8 | z182 |
| `main:full` | 49/50 (M:49, N:0, TO:1) | 98.0% | 36/50 (72.0%) | 45 | 0 | 38762.9 | 287345.8 | 277345.7 (n=49) | 450.4 | z182 |
| `pr173:proof_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 39138.4 | 40881.8 | 30881.9 (n=49) | 203.4 | z182 |
| `pr173:proof_dag_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 38943.2 | 40833.4 | 30833.3 (n=49) | 203.6 | z182 |
| `pr173:full` | 49/50 (M:49, N:0, TO:1) | 98.0% | 28/50 (56.0%) | 46 | 0 | 38889.8 | 109667.7 | 99667.6 (n=49) | 496.3 | z182 |
| `track_af:proof_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 9/50 (18.0%) | 0 | 0 | 34913.2 | 36604.8 | 26605.3 (n=49) | 203.4 | z182 |
| `track_af:proof_dag_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 9/50 (18.0%) | 0 | 0 | 34917.7 | 36690.4 | 26690.2 (n=49) | 203.4 | z182 |
| `track_af:full` | 49/50 (M:49, N:0, TO:1) | 98.0% | 26/50 (52.0%) | 46 | 0 | 34696.6 | 86319.8 | 76319.7 (n=49) | 398.2 | z182 |
| `sh-rust:proof_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 16/50 (32.0%) | 0 | 0 | 7482.2 | 8815.2 | 8620.5 (n=49) | 66.9 | - |
| `sh-rust:proof_dag_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 21/50 (42.0%) | 0 | 0 | 7466.4 | 11148.2 | 10920.8 (n=49) | 103.7 | - |
| `sh-rust:full` | 50/50 (M:50, N:0, TO:0) | 100.0% | 30/50 (60.0%) | 43 | 0 | 7450.2 | 121403.2 | 111387.0 (n=49) | 633.9 | - |
| `rt-native:proof_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 36168.9 | 41480.6 | 31480.5 (n=49) | 114.5 | z182 |
| `rt-native:proof_dag_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 36092.4 | 41686.5 | 31686.5 (n=49) | 249.1 | z182 |
| `rt-native:full` | 49/50 (M:49, N:0, TO:1) | 98.0% | 36/50 (72.0%) | 43 | 0 | 36200.7 | 271269.7 | 261269.6 (n=49) | 532.7 | z182 |
| `hybrid:proof_dag_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 21/50 (42.0%) | 0 | 0 | 7611.7 | 11294.2 | 11066.5 (n=49) | 103.7 | - |
| `hybrid:full` | 50/50 (M:50, N:0, TO:0) | 100.0% | 30/50 (60.0%) | 43 | 0 | 7450.8 | 122346.8 | 112331.9 (n=49) | 547.6 | - |
| `cooperative:proof_dag_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 18/50 (36.0%) | 0 | 0 | 6163.3 | 9617.4 | 9391.0 (n=49) | 148.7 | - |
| `cooperative:full` | 50/50 (M:50, N:0, TO:0) | 100.0% | 30/50 (60.0%) | 43 | 0 | 6221.7 | 120060.0 | 110045.4 (n=49) | 539.9 | - |
| `kho:proof_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 20/50 (40.0%) | 0 | 0 | 40703.8 | 40703.8 | 40495.9 (n=49) | 127.2 | - |
| `kho:full` | 50/50 (M:50, N:0, TO:0) | 100.0% | 29/50 (58.0%) | 50 | 0 | 14139.0 | 142489.8 | 132437.1 (n=49) | 137.8 | - |
| `shtsume:proof_only` | 50/50 (M:50, N:0, TO:0) | 100.0% | 46/50 (92.0%) | 0 | 0 | 7953.0 | 7953.0 | 7671.9 (n=49) | 74.9 | - |

## Head-to-Head (`sh-rust`, `hybrid`, `cooperative` vs rivals)

| Subject | Rival | Solve W-L | Speed W-L-T (both solved) |
|---|---|---:|---:|
| `sh-rust:proof_only` | `main:proof_only` | 1-0 | 41-7-1 |
| `sh-rust:proof_only` | `main:proof_dag_only` | 1-0 | 41-8-0 |
| `sh-rust:proof_only` | `main:full` | 1-0 | 49-0-0 |
| `sh-rust:proof_only` | `pr173:proof_only` | 1-0 | 37-12-0 |
| `sh-rust:proof_only` | `pr173:proof_dag_only` | 1-0 | 37-11-1 |
| `sh-rust:proof_only` | `pr173:full` | 1-0 | 48-1-0 |
| `sh-rust:proof_only` | `track_af:proof_only` | 1-0 | 39-9-1 |
| `sh-rust:proof_only` | `track_af:proof_dag_only` | 1-0 | 38-9-2 |
| `sh-rust:proof_only` | `track_af:full` | 1-0 | 48-1-0 |
| `sh-rust:proof_only` | `sh-rust:proof_dag_only` | 0-0 | 46-3-1 |
| `sh-rust:proof_only` | `sh-rust:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_only` | `rt-native:proof_only` | 1-0 | 39-10-0 |
| `sh-rust:proof_only` | `rt-native:proof_dag_only` | 1-0 | 39-10-0 |
| `sh-rust:proof_only` | `rt-native:full` | 1-0 | 49-0-0 |
| `sh-rust:proof_only` | `hybrid:proof_dag_only` | 0-0 | 43-4-3 |
| `sh-rust:proof_only` | `hybrid:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_only` | `cooperative:proof_dag_only` | 0-0 | 31-17-2 |
| `sh-rust:proof_only` | `cooperative:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_only` | `kho:proof_only` | 0-0 | 15-35-0 |
| `sh-rust:proof_only` | `kho:full` | 0-0 | 48-2-0 |
| `sh-rust:proof_only` | `shtsume:proof_only` | 0-0 | 13-36-1 |
| `sh-rust:proof_dag_only` | `main:proof_only` | 1-0 | 40-9-0 |
| `sh-rust:proof_dag_only` | `main:proof_dag_only` | 1-0 | 40-9-0 |
| `sh-rust:proof_dag_only` | `main:full` | 1-0 | 49-0-0 |
| `sh-rust:proof_dag_only` | `pr173:proof_only` | 1-0 | 35-14-0 |
| `sh-rust:proof_dag_only` | `pr173:proof_dag_only` | 1-0 | 35-14-0 |
| `sh-rust:proof_dag_only` | `pr173:full` | 1-0 | 47-2-0 |
| `sh-rust:proof_dag_only` | `track_af:proof_only` | 1-0 | 36-13-0 |
| `sh-rust:proof_dag_only` | `track_af:proof_dag_only` | 1-0 | 36-13-0 |
| `sh-rust:proof_dag_only` | `track_af:full` | 1-0 | 47-2-0 |
| `sh-rust:proof_dag_only` | `sh-rust:proof_only` | 0-0 | 3-46-1 |
| `sh-rust:proof_dag_only` | `sh-rust:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_dag_only` | `rt-native:proof_only` | 1-0 | 39-10-0 |
| `sh-rust:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 39-10-0 |
| `sh-rust:proof_dag_only` | `rt-native:full` | 1-0 | 49-0-0 |
| `sh-rust:proof_dag_only` | `hybrid:proof_dag_only` | 0-0 | 27-12-11 |
| `sh-rust:proof_dag_only` | `hybrid:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_dag_only` | `cooperative:proof_dag_only` | 0-0 | 10-33-7 |
| `sh-rust:proof_dag_only` | `cooperative:full` | 0-0 | 50-0-0 |
| `sh-rust:proof_dag_only` | `kho:proof_only` | 0-0 | 11-39-0 |
| `sh-rust:proof_dag_only` | `kho:full` | 0-0 | 48-2-0 |
| `sh-rust:proof_dag_only` | `shtsume:proof_only` | 0-0 | 9-40-1 |
| `sh-rust:full` | `main:proof_only` | 1-0 | 7-42-0 |
| `sh-rust:full` | `main:proof_dag_only` | 1-0 | 7-42-0 |
| `sh-rust:full` | `main:full` | 1-0 | 44-4-1 |
| `sh-rust:full` | `pr173:proof_only` | 1-0 | 6-43-0 |
| `sh-rust:full` | `pr173:proof_dag_only` | 1-0 | 6-43-0 |
| `sh-rust:full` | `pr173:full` | 1-0 | 33-15-1 |
| `sh-rust:full` | `track_af:proof_only` | 1-0 | 4-45-0 |
| `sh-rust:full` | `track_af:proof_dag_only` | 1-0 | 4-45-0 |
| `sh-rust:full` | `track_af:full` | 1-0 | 11-38-0 |
| `sh-rust:full` | `sh-rust:proof_only` | 0-0 | 0-50-0 |
| `sh-rust:full` | `sh-rust:proof_dag_only` | 0-0 | 0-50-0 |
| `sh-rust:full` | `rt-native:proof_only` | 1-0 | 4-45-0 |
| `sh-rust:full` | `rt-native:proof_dag_only` | 1-0 | 4-44-1 |
| `sh-rust:full` | `rt-native:full` | 1-0 | 46-3-0 |
| `sh-rust:full` | `hybrid:proof_dag_only` | 0-0 | 0-50-0 |
| `sh-rust:full` | `hybrid:full` | 0-0 | 22-24-4 |
| `sh-rust:full` | `cooperative:proof_dag_only` | 0-0 | 0-50-0 |
| `sh-rust:full` | `cooperative:full` | 0-0 | 13-34-3 |
| `sh-rust:full` | `kho:proof_only` | 0-0 | 4-46-0 |
| `sh-rust:full` | `kho:full` | 0-0 | 24-26-0 |
| `sh-rust:full` | `shtsume:proof_only` | 0-0 | 1-49-0 |
| `hybrid:proof_dag_only` | `main:proof_only` | 1-0 | 40-9-0 |
| `hybrid:proof_dag_only` | `main:proof_dag_only` | 1-0 | 40-9-0 |
| `hybrid:proof_dag_only` | `main:full` | 1-0 | 49-0-0 |
| `hybrid:proof_dag_only` | `pr173:proof_only` | 1-0 | 35-14-0 |
| `hybrid:proof_dag_only` | `pr173:proof_dag_only` | 1-0 | 35-14-0 |
| `hybrid:proof_dag_only` | `pr173:full` | 1-0 | 47-2-0 |
| `hybrid:proof_dag_only` | `track_af:proof_only` | 1-0 | 36-13-0 |
| `hybrid:proof_dag_only` | `track_af:proof_dag_only` | 1-0 | 36-13-0 |
| `hybrid:proof_dag_only` | `track_af:full` | 1-0 | 47-2-0 |
| `hybrid:proof_dag_only` | `sh-rust:proof_only` | 0-0 | 4-43-3 |
| `hybrid:proof_dag_only` | `sh-rust:proof_dag_only` | 0-0 | 12-27-11 |
| `hybrid:proof_dag_only` | `sh-rust:full` | 0-0 | 50-0-0 |
| `hybrid:proof_dag_only` | `rt-native:proof_only` | 1-0 | 39-10-0 |
| `hybrid:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 39-10-0 |
| `hybrid:proof_dag_only` | `rt-native:full` | 1-0 | 49-0-0 |
| `hybrid:proof_dag_only` | `hybrid:full` | 0-0 | 50-0-0 |
| `hybrid:proof_dag_only` | `cooperative:proof_dag_only` | 0-0 | 6-42-2 |
| `hybrid:proof_dag_only` | `cooperative:full` | 0-0 | 50-0-0 |
| `hybrid:proof_dag_only` | `kho:proof_only` | 0-0 | 11-38-1 |
| `hybrid:proof_dag_only` | `kho:full` | 0-0 | 48-2-0 |
| `hybrid:proof_dag_only` | `shtsume:proof_only` | 0-0 | 9-41-0 |
| `hybrid:full` | `main:proof_only` | 1-0 | 7-42-0 |
| `hybrid:full` | `main:proof_dag_only` | 1-0 | 7-42-0 |
| `hybrid:full` | `main:full` | 1-0 | 45-4-0 |
| `hybrid:full` | `pr173:proof_only` | 1-0 | 6-43-0 |
| `hybrid:full` | `pr173:proof_dag_only` | 1-0 | 6-43-0 |
| `hybrid:full` | `pr173:full` | 1-0 | 33-14-2 |
| `hybrid:full` | `track_af:proof_only` | 1-0 | 4-45-0 |
| `hybrid:full` | `track_af:proof_dag_only` | 1-0 | 4-45-0 |
| `hybrid:full` | `track_af:full` | 1-0 | 11-38-0 |
| `hybrid:full` | `sh-rust:proof_only` | 0-0 | 0-50-0 |
| `hybrid:full` | `sh-rust:proof_dag_only` | 0-0 | 0-50-0 |
| `hybrid:full` | `sh-rust:full` | 0-0 | 24-22-4 |
| `hybrid:full` | `rt-native:proof_only` | 1-0 | 5-44-0 |
| `hybrid:full` | `rt-native:proof_dag_only` | 1-0 | 5-44-0 |
| `hybrid:full` | `rt-native:full` | 1-0 | 46-3-0 |
| `hybrid:full` | `hybrid:proof_dag_only` | 0-0 | 0-50-0 |
| `hybrid:full` | `cooperative:proof_dag_only` | 0-0 | 0-50-0 |
| `hybrid:full` | `cooperative:full` | 0-0 | 9-34-7 |
| `hybrid:full` | `kho:proof_only` | 0-0 | 4-46-0 |
| `hybrid:full` | `kho:full` | 0-0 | 22-27-1 |
| `hybrid:full` | `shtsume:proof_only` | 0-0 | 1-49-0 |
| `cooperative:proof_dag_only` | `main:proof_only` | 1-0 | 47-2-0 |
| `cooperative:proof_dag_only` | `main:proof_dag_only` | 1-0 | 47-2-0 |
| `cooperative:proof_dag_only` | `main:full` | 1-0 | 49-0-0 |
| `cooperative:proof_dag_only` | `pr173:proof_only` | 1-0 | 41-7-1 |
| `cooperative:proof_dag_only` | `pr173:proof_dag_only` | 1-0 | 42-6-1 |
| `cooperative:proof_dag_only` | `pr173:full` | 1-0 | 48-1-0 |
| `cooperative:proof_dag_only` | `track_af:proof_only` | 1-0 | 42-5-2 |
| `cooperative:proof_dag_only` | `track_af:proof_dag_only` | 1-0 | 42-6-1 |
| `cooperative:proof_dag_only` | `track_af:full` | 1-0 | 48-1-0 |
| `cooperative:proof_dag_only` | `sh-rust:proof_only` | 0-0 | 17-31-2 |
| `cooperative:proof_dag_only` | `sh-rust:proof_dag_only` | 0-0 | 33-10-7 |
| `cooperative:proof_dag_only` | `sh-rust:full` | 0-0 | 50-0-0 |
| `cooperative:proof_dag_only` | `rt-native:proof_only` | 1-0 | 43-3-3 |
| `cooperative:proof_dag_only` | `rt-native:proof_dag_only` | 1-0 | 43-3-3 |
| `cooperative:proof_dag_only` | `rt-native:full` | 1-0 | 49-0-0 |
| `cooperative:proof_dag_only` | `hybrid:proof_dag_only` | 0-0 | 42-6-2 |
| `cooperative:proof_dag_only` | `hybrid:full` | 0-0 | 50-0-0 |
| `cooperative:proof_dag_only` | `cooperative:full` | 0-0 | 50-0-0 |
| `cooperative:proof_dag_only` | `kho:proof_only` | 0-0 | 14-36-0 |
| `cooperative:proof_dag_only` | `kho:full` | 0-0 | 48-2-0 |
| `cooperative:proof_dag_only` | `shtsume:proof_only` | 0-0 | 14-36-0 |
| `cooperative:full` | `main:proof_only` | 1-0 | 7-42-0 |
| `cooperative:full` | `main:proof_dag_only` | 1-0 | 7-42-0 |
| `cooperative:full` | `main:full` | 1-0 | 45-4-0 |
| `cooperative:full` | `pr173:proof_only` | 1-0 | 6-43-0 |
| `cooperative:full` | `pr173:proof_dag_only` | 1-0 | 6-43-0 |
| `cooperative:full` | `pr173:full` | 1-0 | 35-13-1 |
| `cooperative:full` | `track_af:proof_only` | 1-0 | 4-44-1 |
| `cooperative:full` | `track_af:proof_dag_only` | 1-0 | 4-45-0 |
| `cooperative:full` | `track_af:full` | 1-0 | 12-37-0 |
| `cooperative:full` | `sh-rust:proof_only` | 0-0 | 0-50-0 |
| `cooperative:full` | `sh-rust:proof_dag_only` | 0-0 | 0-50-0 |
| `cooperative:full` | `sh-rust:full` | 0-0 | 34-13-3 |
| `cooperative:full` | `rt-native:proof_only` | 1-0 | 5-44-0 |
| `cooperative:full` | `rt-native:proof_dag_only` | 1-0 | 5-44-0 |
| `cooperative:full` | `rt-native:full` | 1-0 | 47-2-0 |
| `cooperative:full` | `hybrid:proof_dag_only` | 0-0 | 0-50-0 |
| `cooperative:full` | `hybrid:full` | 0-0 | 34-9-7 |
| `cooperative:full` | `cooperative:proof_dag_only` | 0-0 | 0-50-0 |
| `cooperative:full` | `kho:proof_only` | 0-0 | 4-46-0 |
| `cooperative:full` | `kho:full` | 0-0 | 23-27-0 |
| `cooperative:full` | `shtsume:proof_only` | 0-0 | 1-49-0 |
