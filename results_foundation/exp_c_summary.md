# Experiment C — corrected summary (this VM, 2026-12-02)

Conditions: Linux VM (AMD EPYC 9D25, shared vCPU), 1 thread, 256MB hash/TT, 30s per problem.
Times are engine-reported search times (USI info `time` / bench_one proof_ms), not process wall.

| problem | rt_main_F | rt_main_A | rt_phaset_tt | YaneuraOu mate | KHO opt |
|---|---|---|---|---|---|
| z076 (strict 9) | mate 527ms | mate 122ms | mate proof 1ms / total 190ms | mate 8ms, 6,644n, 0.83M nps | mate 1ms, 419n |
| toybox_01 (3) | mate 7ms | mate 1ms | mate 0/149ms | mate <=100ms, 153n | mate 1ms, 308n |
| toybox_03 (11) | mate 140ms | mate 116ms | mate 15/157ms | mate 2ms, 2,162n | mate 3ms, 716n |
| z010 (19) | mate 1,344ms | mate 82ms | mate 11/196ms | mate 11ms, 7,872n | mate 7ms, 3,315n |
| muso_030 (29) | mate 2,689ms | mate 96ms | mate 4/279ms | mate 5ms, 6,140n | mate 4ms, 909n |
| z027 (11) | unknown 30s | mate 4,502ms | mate 2,683/2,820ms | mate ~400ms, 350,226n (reps swing 400–714ms at identical node count; ranking vs KHO is within noise) | mate 641ms, 401,741n |
| z147 (nominal 7 / strict 29) | unknown 30s | unknown (arena_cap 3M @17s, RSS 982MB) | mate proof 798ms / total 9,878ms (post-processing incl.; PV extraction 8,770ms dominates) | **none** = Unknown via TT exhaustion (256MB: 4.0s/2.9M n, hashfull 999; 1024MB: 12.1s/11.1M n) | mate 158–162ms search, 106,089n (TsumePv=true total wall 11,340ms; TsumePv=false wall 181ms — symmetric with rt_phaset_tt, both pay ~9–11s to materialize the full line) |
| z206 (43/49) | unknown 30s | mate 8,695ms | mate 1,146/1,398ms | mate 717ms, 442,993n | mate 96ms, 49,203n |
| okamura-2004 (59) | unknown (711 visits in 30s; estimate stall) | unknown (arena_cap @8.6s, RSS 968MB) | unknown (3.79M visits/30s, RSS 163MB fixed) | **none** = Unknown via TT exhaustion (256MB: 2.6s/2.1M n; 1024MB: 7.7s/8.7M n) | timeout 30s (15.37M nodes at 30s mark, ~0.51M nps) |
| edge_bare_pawn (nomate) | nomate 0ms | nomate 0ms | nomate 0/157ms | nomate <=100ms, 3n | nomate 0ms, 3n |

Verdict integrity: no solver returned a wrong Mate/NoMate on any problem. YaneuraOu's
"checkmate none" is its Unknown (TT-full abort), never a false nomate. Reported PV
plies are single witness lines (not minimal guarantees) and differ across solvers
(e.g. z206: KHO 53, YO 55, phaset proven bound 49) — not used as a ranking metric.

Driver-artifact note: first-pass USI runs that piped stdin and closed it immediately
produced spurious "checkmate timeout" (KHO z147/z027) and missing lines (YO
toybox_01/nomate) because both engines treat stdin EOF as a stop signal. All USI
numbers above are from interactive sessions that keep stdin open until the
checkmate line arrives; the artifacts are excluded.
