# External compute smoke — Colab / Kaggle (2026-12-02)

Purpose: verify that external compute (Colab / Kaggle) is usable for rust-tsume
evaluation offload, per the user's standing instruction. This is a SEPARATE
experiment from the VM Stage 2 run; wall-clock times are NOT compared across
machines. Verdicts and deterministic counters (visits/nodes) are comparable.

## Fixed conditions

- Source: main `7c28bb47eb999209c62abad162320ff37e2b8854` (tree verified against
  the local measurement tree: 229 shared files, 0 blob mismatches).
  Source tarball sha256: `3259b31cf44aa2c5df76d86d5b69573a1ef1b4a7767576ca007404dd5fb7fdb9`
- Build: `cargo build --release --example bench_one` (rustc 1.100.1 on both).
- Smoke set: z076, z047, z147, z038 — config `tt` (RT_TT_ENGINE=1), deadline 60s
  each, same env-var protocol as the VM Stage 1/2 harness (run_stage.py).

## Colab (Pro, CPU runtime, session rt-smoke-7c28bb4)

- Hardware: Intel Xeon @ 2.20GHz, 2 cores, RAM 13GB (MemTotal 13,286,932 kB)
- Build: 18.3s, rc=0
- Results (BENCH1, full log in colab_smoke_20261202.txt):
  - z076 mate pvlen=3 bound=9 minimal=1 total_ms=228 rss=167,552KB
  - z047 mate pvlen=7 bound=11 minimal=1 total_ms=3,264 rss=177,300KB
  - z147 mate pvlen=7 bound=29 minimal=1 total_ms=42,728 rss=373,428KB
  - z038 unknown bound=23 minimal=0 total_ms=60,038 (deadline) — proof obtained,
    minimization incomplete: same phenomenon as on VM
- Cost: balance 298.58 units before and after (consumption < 0.01 units, measured).
  Session stopped and stop verified; ledger updated
  (~/workspace/colab-cli/session-ledger.md).

## Kaggle (account kotaroa, CPU kernel, private)

- Kernel: https://www.kaggle.com/code/kotaroa/rust-tsume-smoke-baseline-7c28bb4
- Hardware: Intel Xeon @ 2.20GHz, 4 cores, RAM 32GB (MemTotal 32,869,292 kB)
- Build: 10.6s, rc=0
- Results (full log in kaggle_smoke_20261202.txt):
  - z076 mate pvlen=3 bound=9 minimal=1 total_ms=318
  - z047 mate pvlen=7 bound=11 minimal=1 total_ms=2,483
  - z147 mate pvlen=7 bound=29 minimal=1 total_ms=40,168
  - z038 unknown bound=23 minimal=0 total_ms=60,034 (deadline)
- Cost: free CPU kernel quota; no charge.

## Cross-environment consistency

Deterministic counters agree exactly across VM / Colab / Kaggle:
z076 visits=2,688; z047 visits=38,874; z147 visits=1,011,984 nodes=153,679;
z038 visits=310,356 nodes=133,866. All verdicts agree. z038 reproduces the
"proof obtained, minimization incomplete" bottleneck on all three environments.

## Reproduction

- Colab: `bench/scripts/colab_smoke.py` via the authenticated Colab CLI
  (session create → upload source tarball → exec → download → stop; ledger
  registration is mandatory before starting a billed session).
- Kaggle: `bench/scripts/kaggle_smoke_kernel.py` pushed via the direct API
  (custom.kaggle connector, account kotaroa); the kernel downloads the source
  tarball, builds, and runs the smoke set. Outputs must be downloaded
  immediately after the run (Kaggle-side files are not durable).
