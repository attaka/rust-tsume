# Phase SH-7 Unified Formal Benchmark (50 works, TT=64MiB, Timeout=10000ms, git=160d9fb)

## Timeout Scope & Certification Tiers
- `proof_only`: 10000ms search-only (no independent certification or minimization)
- `proof_dag_only`: 10000ms end-to-end total (search + ProofDag/DisproofCertificate extraction + independent verification)
- `full`: 10000ms end-to-end total (search + independent proof certification + Phase S shortest-mate certification)
- `nomate` (certified disproof) is strictly separated from `timeout` (`unknown`).

| Config | Solved (M / N / TO) | Rate | Plies Match | Min Cert | False | Search Sum (ms) | All-Works Total (ms) | Common-Solved Total (ms) | Peak RSS (MiB) | Timeouts |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `main:proof_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 39575.4 | 41367.8 | 31367.6 (n=49) | 203.8 | z182 |
| `main:proof_dag_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 39810.4 | 41693.3 | 31693.2 (n=49) | 203.7 | z182 |
| `main:full` | 49/50 (M:49, N:0, TO:1) | 98.0% | 32/50 (64.0%) | 46 | 0 | 39888.9 | 262132.1 | 252132.1 (n=49) | 488.8 | z182 |
| `pr173:proof_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 39253.9 | 40940.2 | 30940.6 (n=49) | 203.8 | z182 |
| `pr173:proof_dag_only` | 49/50 (M:49, N:0, TO:1) | 98.0% | 7/50 (14.0%) | 0 | 0 | 38994.7 | 40838.7 | 30838.5 (n=49) | 203.8 | z182 |
| `pr173:full` | 49/50 (M:49, N:0, TO:1) | 98.0% | 34/50 (68.0%) | 46 | 0 | 38804.1 | 258550.8 | 248550.6 (n=49) | 494.9 | z182 |

## Head-to-Head (`sh-rust`, `hybrid`, `cooperative` vs rivals)

| Subject | Rival | Solve W-L | Speed W-L-T (both solved) |
|---|---|---:|---:|
