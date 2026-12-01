# Truncated probe experiment: Phase B preregistration

Hypothesis: retaining completed children at the root of a locally node-budget-truncated probe improves outer DFPN visits or time to first proof compared with replacing the result by (1,1). Width-only is an ablation; completed-prefix uses neutral (1,1) for every unfinished or unvisited child. The change is limited to nonempty generated root move lists and local NodeBudget stops, is nonterminal and retains history dependence. All configurations use one release binary, with the experimental feature enabled and runtime baseline F disabled.

A successful result requires no worse control outcomes and either a new independently certified matching proof, or at least 20% fewer outer visits to the same completed proof, with no new false verdict on the holdout. Fewer internal probe nodes alone are insufficient. Record root local cutoffs and useful prefix refinements alongside search results.

Pilot two repetitions at 200 outer visits and equal real-time deadlines on z027, z147, z206, okamura, z076, and the survey holdout. No pilot tuning or broad sweep. Stop extended trials if the pilot shows no signal; investigate any discrepancy before claiming success.

Add z010 as a second completed-proof control before running the pilot. Use full solve for all: two repetitions per mode at fixed 200 visits and at equal clock limits; use a 6 s outer timeout (4 s internal deadline), except z010 at 14 s outer (12 s internal). Do not run tests concurrently with timed experiments. A controlled extended z206 test is permitted only if the preregistered success criteria show a signal; otherwise stop.

Before observing performance, the pilot protocol is revised to ProofOnly for both fixed-visit and clock tests, with separate verification of any claimed proof. Use a 6 s outer timeout and 4 s internal deadline for every position, including z010. The reserved holdout is documented in survey commit 2baf91b. The operator runs the pilot; no concurrent tests during timing.
