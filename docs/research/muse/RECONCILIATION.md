# P0 reconciliation — the two Cycle 9/10 lines (2026-12-02)

Two lines independently continued from the common ancestor
442c46e (Cycle 8 review + DAG prototype) and converged on
the same worklist design:

- Line A (this tree, branch research/soundness-counterexamples,
  remote snapshot head cb17922): 15ae8fd worklist + adaptive
  threshold, review fixes, Cycle 10 design, E10 audit.
- Line B (branch research/autonomous-c9plus-20261202, remote
  snapshot head 0c059da; review tree research/review-c9-
  autonomous at 1b0356c): pre-registered hypotheses, sweep
  DAG then worklist, term_open flag, THEOREMS.md,
  LITERATURE.md, hold-out/fresh-band protocol.

Both branches are preserved via the snapshot route. Nothing
is merged to main.

## Design differences (code level)

1. Engagement threshold: A runs the DAG only in rounds with
   >= 64 decided entries; B has no threshold. Measured
   consequence (random n=20, B's own harness): B's DAG modes
   are a net LOSS there (wall_tot dag-wl 84-92ms vs walk-best
   54-61ms), while A's threshold keeps small/medium corpora
   at walk cost (dag_ms = 0 on GHI/mutations).
2. Terminal/discovered gap (Theorem A coverage gap): A
   closed it unconditionally (base-case order matches
   cert_rec). B closes it behind the flag cert_dag_term_open
   (mode dag-full); B's adversarial finding c1 is a minimal
   repro of the gap, closed by term_open. A's unconditional
   fix is equivalent to B-with-flag-on for this point.
3. Worklist pop cap: A 30m+100, B 128m+1024. Both degrade
   to all-fallback on cap-out. Per Theorem B's caveat, the
   capped case is empirical-only for BOTH implementations.
4. Iteration structure: B retains the sweep implementation
   (mode dag-best) alongside the worklist; A has worklist
   only.
5. Methodology: B pre-registered hypotheses and tuned only
   against dev bands (hold-out seeds 100000+, fresh 200000+).
   A developed and evaluated on the same corpora but ran the
   larger adversarial fuzz (~1.7M engaged certifications,
   7 claims) vs B's review (~22.8k runs, 4 claims).
6. Theory artifacts: B has THEOREMS.md (A: W<->D equivalence
   with the gap; B: worklist=sweep, capped case empirical;
   C: boundary freezing — the exact foundation Cycle 11
   needs) and LITERATURE.md (K&M 2004 GHI, TCA/SNDA 2010,
   KHO v0.4.0). A has the genuineness invariant in the
   dag_certify doc comment and PROOFDAG_COMPARISON.md.

## Head-to-head (same machine, sequential, budget 50k)

Dense n=30 (A: dev band; B: hold-out band; same generator
parameters fwd 250 / back 900 / leaf 150):
  oracle p95        A 0.63s   B 0.53s
  walk p95          A 4.07s   B 6.53s (walk-base)
  sweep p95         —         B 2.34s (dag-best)
  worklist p95      A 1.42s   B 1.36s (dag-wl)
  worklist+term_open —        B 1.39s (dag-full; fallback
                              207 -> 170, verdicts unchanged)
Verdict equivalence: FN/FM = 0 and Unknown counts identical
in every mode of both harnesses; divergences 0 everywhere.
The two worklist implementations are performance-equivalent
within noise (~2.3-2.6x of oracle p95 on dense; the 2x
target remains unmet in both).

## What must not be lost (owner instruction)

term_open (B, flag cert_dag_term_open), THEOREMS.md,
LITERATURE.md, and the hold-out/fresh-band protocol exist
only on Line B's branch, now preserved at 0c059da. Any
future integration should take: A's engagement threshold +
unconditional gap fix, B's term_open analysis (Theorem A),
Theorem C as Cycle 11's starting point, and B's hold-out
discipline for evaluation.
