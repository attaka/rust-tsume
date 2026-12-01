# Research Hypotheses (Muse workstream)

Status key: `untested` / `testing` / `supported` / `refuted` /
`rejected (with reason)`. A hypothesis moves only on measured
evidence recorded in EXPERIMENTS.md; impressions do not count.

## Cycle 1 — Verifier soundness (started 2026-12-01)

### C1-H1: check_distances characterizes the true distances — status: supported (Cycle 1 corpus)
Claim: for every finite AND/OR graph, the set of assignments
accepted by `check_distances` is exactly {the true least
fixed-point distance assignment}.
- Grounds: local conditions pin mate leaves to 0; Or = 1 + min
  over in-children; And = 1 + max over children (all in);
  None-nodes have no in-child (Or) / at least one out-child
  (And). Around any directed cycle the Some-values would have
  to strictly increase by 1 per edge and return to the start —
  impossible — so no spurious cyclic Some-assignment exists.
- Falsification: exhaustive assignment enumeration on small
  graphs (n ≤ 5, values None ∪ 0..=2n) and single-node
  mutation sweeps on larger generated graphs. One accepted
  non-true assignment refutes the claim.
- Success criterion: 0 unexpected acceptances across the
  enumerated + mutated corpora.

### C1-H2: check_nomate_region is sound and complete for roots — status: refuted as stated, refined (F5)
Original claim (too strong): accepts iff the whole assignment
is the truth. Refined claim: acceptance implies the root is
truly NoMate (soundness core), the true assignment is
accepted iff the root is NoMate (completeness), and entries
outside the visited region are uninterpreted.
- Soundness risk: the greedy closure follows one chosen None
  child per And node; closure conditions are clearly necessary.
  Sufficiency argument: if the closure completes, the chosen
  children define a defender strategy whose reachable set is
  closed and mate-leaf-free, so the attacker never mates.
- Falsification: exhaustive assignments on small graphs with
  a None root; mutated certificates over mate roots (any
  acceptance refutes soundness).

## Cycle 2 — Structural GHI counterexamples (planned)

### C2-H1: Pollution topology is necessary for unsafe FalseNoMate — status: supported with refinements (E2)
Refinements measured in Cycle 2: the polluted set is a cone
(duplicating one node relocates pollution to the next shared
node); a further necessary condition is that all alternative
root branches are truly non-mate (cycle-decoy variants, where
the polluter branch is genuinely mate, never produce it).
Claim: the unsafe-sharing model returns FalseNoMate only on
graphs containing the pollution pattern: a node X that (a) is
shared, (b) lies on every mate path of some ancestor, and
(c) is first expanded under a path where a repetition through
X is a leaf, while under another path it is not.
- Method: systematic mutation/composition of the known
  14-node counterexample (edge additions/deletions, subtree
  grafting, node duplication) + a biased generator targeting
  the pattern; classify all FalseNoMate instances found
  against the pattern.

## Cycle 3 — Recovering disproofs lost to the GHI stopgap (planned)

Baseline (measured, PR #8): stopgap confirms 1,129 / 3,523
true NoMates (32.0%) on the combined random sweep; unsafe
confirms 3,514 (99.7%) but with a demonstrated FalseNoMate
failure mode. Provisional target set by the user: **≥ 90%
NoMate confirmation with zero false verdicts** on the model
corpus (random + structural).

### C3-H1: SCC-exact solving recovers most lost disproofs
Solve strongly connected components bottom-up: inside an SCC,
compute the exact attractor/reachability fixed point instead
of treating repetitions as history-dependent; acyclic
condensation behaves like a DAG. Prediction: confirmation
rate close to unsafe, false verdicts zero (exactness by
construction).

### C3-H2: History-conditioned disproof cache
Cache disproofs keyed by (node, relevant history signature =
set of ancestors that occur in the node's reachable region).
Prediction: recovers the subset of cases where pollution is
confined to few ancestors; weaker than C3-H1 on dense cycles.

### C3-H3: TCA-style threshold control
On detecting a cycle during expansion, adjust thresholds
instead of poisoning values. Prediction: improves over the
stopgap but cannot reach SCC-exact rates on graphs whose
NoMate proof inherently needs cycle reasoning.

## Cycle 4 — z206 stage-separated benchmark (running)

### C4-H1: The Full-mode failure on z206 is concentrated in
### post-proof stages, not in mate discovery
Evidence so far (Codex, old SHA 4b6367b): proof_ms ≈ 48 s of
an 88 s Unknown outcome; refinement consumed the rest.
Re-measure at main 85bed7c with stage separation before
drawing conclusions.

## Standing rules

- A hypothesis is `supported` only with corpus size, seed set,
  and reproduction command recorded in EXPERIMENTS.md.
- Timeouts are recorded as timeouts, never as success.
- Test expectations are never edited to make a run pass;
  a wrong expectation is itself recorded in FAILURES.md.
