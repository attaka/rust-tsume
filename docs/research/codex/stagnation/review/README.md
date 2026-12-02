# Independent review of the stagnation observer

Reviewed solver revision `459a9ddecc863e17600e444ef722de5a3d4cf794`. The observer leaves selection order and threshold formulas intact. The extra eligible-alternative scan recomputes the branch key using only already-created nonterminal, non-ancestor children. The search threshold still uses its original second value, which can include a virtual child or children excluded by the selection guards. A difference between these values is expected. The selected move is the move associated with the selected arena child in the parent’s edge list. On the replay tests, that move is legal for the parent and applying it reproduces the exact exported child.

The arena IDs in the export bind events to canonical SFENs containing squares, both hands and turn. The attacker color is fixed by the root turn, and the event identifies the selected child's role. The event parent chain provides the ordered exact board context. Arena IDs and the engine's TT and repetition hashes are not independent position identities. The checker reconstructs boards from the same canonical SFEN strings written by the export and independently checks every replayed edge with move generation, application and role alternation. The test-only traversal hook runs in both settings and provides an origin to compare selection sequence and moves even when the observer is off.

## Verification results

- Three fixed-visit tests compared complete ON/OFF traversal order, move identity, result including PV, and search counters. The observer replayed 596 edges across the open bounded position (500), z076 (53), and the rook cycle (43). z076 gave a nonempty verified mating line. The small budget produced `Unknown` after the solver's first counted over-budget visit.
- The independent exact graph oracle closed both mate-in-one graphs (9 positions each), the lone-gold NoMate graph (1,401), and the lone-rook NoMate graph (6,966). Both observer settings report the two positives and lone-gold NoMate. On the rook cycle both report Unknown. The default-config cyclic root had `dn=0`, history dependence, and no resource abort. The general GHI stopgap therefore withheld a NoMate verdict.
- Separate `ProofDagOnly` solves in both observation settings supplied exact DAGs for both mate-in-one positions and z076. The independent DAG checker accepted each. z076's exact DAG has 230 nodes and a strict forced-mate upper bound of 9 plies. A separate 10,000-visit z010 check exercised both observation settings in both feature combinations, including the pilot's frontier-witness build. The independently accepted exact DAG has 78 nodes and an upper bound of 19 plies. All four configurations used 345 visits and 573 arena nodes and returned a legal 19-ply witness. This review did not test the shortest line or sakui.
- End-to-end pre-cancellation, expired deadline, and a one-node arena cap all gave Unknown in both settings. The preempted solves exited before a selection and produced empty traces. The arena guard was detected on the next recursion after the root created a batch, with 2 visits and 7 nodes. A deterministic unit fixture populated an expanded root, arranging entry at visit 63 and selecting its legal child at visit 64. The child recorded the cancellation or deadline checkpoint, consuming one visit with unchanged pn/dn and no estimate. The new return strings annotate selected calls. They do not encode a definitive solve-wide stop reason. For example, the root outcome is discarded and a concurrent cancellation can change between the abort and annotation checks.
- The cap test matched all 100,000 recorded tuples with the independent trace-off prefix. Total visits were 105,001 with 5,000 unrecorded recursive selections, plus the root. Its uncapped counters recorded TT hits and replacements, history blocks and repetition leaves. The test reconciled subtree accounting, per-call inequalities, visit counts and nesting. It did not attribute dropped descendant work to retained events.

## Classification limits found

The raw `settled` count tracks selected terminal-label transitions and terminal child creation. It misses regular aggregation into pn=0 or dn=0. In the fixed pilot, z010 event 201 selected the same context and move as event 178, then changed from (1,171) to (0,INF) with zero `settled`, zero expansion and one visit. The lone-rook cycle event 13 likewise reached dn=0 with zero `settled`. The included TSV preserves both concrete edges. Class B can therefore include newly resolved aggregate values. A C interval with unchanged endpoint values could still contain descendant resolutions that the counter misses. The operational near-C statistic is descriptive and does not establish the preregistered no-progress mechanism on its own.

The `history_blocks` counter measures refused graph sharing after an exact board and role comparison. `repetitions` measures the outer child-creation hash-path stop. With default eager estimation, the independently closed rook cycle gives a history-dependent engine result even though both counters are zero. It demonstrates that these counters do not capture every source of history effects. A history block somewhere inside an interval does not identify the cause of that interval's revisit. The data also cannot establish retention-driven re-search, so D remains unmeasured.

Recorded events form an entry-order prefix. Their inclusive observations close on return and can include work from descendants that no longer appear as rows. The analyzer accordingly suppresses capped resource shares and exclusive totals. Uncapped tests verified the selected calls account for every outer visit except the root, and each inclusive visit count minus its recorded direct-child counts is one. Elapsed time is timed around descent and includes observation overhead within that interval.

## Reproduce

Run from the repository root. The only source addition is a test include in a scratch copy of the reviewed commit.

```sh
review="$PWD/docs/research/codex/stagnation/review"
scratch=$(mktemp -d)
git archive 459a9ddecc863e17600e444ef722de5a3d4cf794 | tar -x -C "$scratch"
cp "$review/observer_checks.inc.rs" "$scratch/"
printf '\n#[cfg(test)]\ninclude!("../observer_checks.inc.rs");\n' >> "$scratch/src/dfpn.rs"
cd "$scratch"
cargo test --offline --release --features research-stagnation --lib observer -- --test-threads=1 --nocapture
cargo test --offline --release --features research-stagnation,research-frontier-witness --lib z010_observer_independent_proof_dag -- --test-threads=1 --nocapture
```

The retained log used rustc 1.100.1 (20ddd0171 2026-11-25). The selected aggregate-transition rows come from the fixed pilot recordings in `../pilot-data.tar.gz`.
