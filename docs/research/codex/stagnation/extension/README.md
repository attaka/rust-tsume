# 30-second extension

The existing release `bench_one` binary was built from telemetry revision
`459a9dd` with `research-stagnation,research-frontier-witness`; its SHA-256 is
`98f48a3a814c12248c7a9db8ac1141a09ec1f2b28281cf08c8a0e46726d4326b`.
The manifest records the working-tree HEAD at run time, which is not a claim
that this prebuilt binary came from that documentation commit. Default estimate
configuration was depth 3, budget 1,200 nodes per estimate, lazy off. Each
cold ProofOnly trial used a 30,000 ms internal deadline, 100,000,000 visit
budget, 45 s external timeout and 256 MiB process address-space limit. One
off/on pair was run for each position, sequentially. No trial was repeated.

All four processes completed successfully with Unknown. The observed eligible
near-C unoverlapped work was 0/3,474 root visits for Okamura and 0/90,826 for
Tajima. Neither trace dropped events (the cap is 100,000); this does not support
the registered 20% criterion. This is one clock-limited run per condition,
not a general performance estimate. Near-C uses the narrow terminal settlement
counter and may include aggregate-only progression. Clock-limited paths and
visit counts can differ, and off/on differences do not isolate overhead from
run-to-run variation. Peak RSS in KiB, estimate nodes, visit counts and trace
coverage are in `results.csv`.

`data.tar.gz` (SHA-256
`aebc5b62624f1e453c2d95d93ba57b92667051609cfbd8a927f3c5ba29f8d3e4`)
contains the manifest, raw stdout/stderr, trace events/nodes/meta, log, and
recomputable analysis outputs. See the parent README for definitions, limits,
and the exact-context classification procedure.
