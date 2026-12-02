# L3 research report — TT capacity × associativity factorial and multi-solve retention re-evaluation (Issue #26)

Date: 2026-12-02. Role: Muse, Principal Research Scientist (soundness /
factorization line). Follow-up to L2 (Issue #19) proposal P6, which left
TT capacity and associativity unmeasured and generation preference
unevaluable in a single solve. Engine implementation is out of scope;
§6 lists the proposals handed to Gemini as implementation issues.

- Issue #26: https://github.com/attaka/rust-tsume/issues/26 (private repo;
  links are for authorized collaborators). Related: #19 (L2), #17 (TT
  soundness / F4), #7 (shared goal).
- Branch: `research/muse/issue-26-tt-capacity-multisolve`, base = L2 tip
  `28fdb8f`. Instrumentation `b13c66c`, runner fix `787b2aa`, driver
  `8a29d76`. main untouched (`2db02d7`).
- Raw data: `l3_raw/` in this folder (per-run `.out` files + `driver.log`
  with `ps`/`free` snapshots). L2 data: `l2_raw/`, report
  `L2_RESEARCH.md`. F4 design: `TT_PR16_FOLLOWUP.md` §4.
- Test positions (TT engine throughout; dominance on, delayed
  interpositions on, cold process unless a sequence is stated):
  - okamura-2004 (nominal 59): `4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1`,
    fixed visit budget (never solved in any configuration here).
  - z206 (nominal 43): `l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1`.
  - Sequence A members (all solved by the TT engine): z010 (1,711
    visits), z027 (360,974), z147 (122,750), muso_030 (934), z206
    (85,833). SFENs in `examples/l3_tt_memory.rs` (from
    `bench/problems_phase_t.tsv`).
- Resource record: shared cell, 1.5 CPU / 6 GiB cell limit (host 4 CPU,
  7.9 GB RAM, 1 GB swap, swap in use throughout). The benchmark-corpus
  evaluation line (shtsume + `run_eval.py`, ≈527 MB RSS, low CPU) was
  active during the second (full) batch, so **wall times are
  contention-inflated reference values** (roughly 2× the quiet first
  batch); every verdict below rests on deterministic counters, which
  contention cannot affect. Runs were strictly sequential.

---

## 0. Verdicts (pre-registered criteria from Issue #26)

| Hypothesis | Verdict |
|---|---|
| H-TM1 capacity: re-derivation share falls monotonically with capacity; 256 MiB improves ≥ 10 pt over 64 MiB | **Supported.** 61.41 % → 43.89 % → 26.59 % at nominal 16 / 64 / 256 MiB (ways = 8); 256 vs 64 = **−17.3 pt**. Capacity is a real lever, with diminishing returns and a conflict floor (§2). |
| H-TM2 associativity: some ways ≠ 8 cuts re-derivation ≥ 20 % relative at ≤ +5 % wall | **Not supported as stated → associativity change rejected.** ways = 16 meets the re-derivation half (−32 % relative) but costs +72…95 % wall. ways = 1 meets both halves on okamura alone, but only by collapsing the search trajectory (depth 60 → 26, 23 k distinct entries) and regressing z206 to 4.44× visits — the re-derivation share is not a valid standalone objective across associativity changes (§3). |
| H-TM3 generation preference under retention (multi-solve re-evaluation): policy 0 vs 2 differ ≥ 5 % in sequence visits | **Rejected.** Difference is 1.33 % (572,324 vs 580,023 visits on Sequence A). Generation preference has a small real effect under retention with the current policy, well below the bar; under policy 2 the generation bump is trajectory-inert (counters identical to RetainNoGen on all five solves). |
| H-TM4 retention: full retention cuts sequence visits ≥ 10 % vs clear, verdicts unchanged | **Rejected as stated.** Sequence A: +0.02 % (no benefit; heterogeneous problems are disjoint). Sequence C total: −1.66 %. Sequence B is visit-capped by construction and shows no progress gain. **Sub-finding:** the entire observed benefit of retention is the 1-visit re-solve of an already-solved problem whose root entry survives an intervening flood (Sequence C), and **decided-only retention captures 100 % of it** with 7–52 % of the entries — it is the efficient form *if* retention is ever implemented for repeat/resume use (§4). |

Newly solved works: none (measurement study; okamura remains unsolved
in every configuration). Peak RSS observed: 171,276 KB (okamura,
nominal 256 MiB = 160 MiB actual table). No verdict differed from the
cold baseline in any configuration or sequence (soundness guard held).

---

## 1. Method notes and two measurement defects (kept on record)

- **Instrumentation** (`b13c66c`): `TtTable` storage became a flat
  entry vector with a runtime way count (env `RT_TT_WAYS`, power of
  two, default 8). The total entry count at a given nominal MiB is
  unchanged, so ways = 8 reproduces the historical geometry exactly:
  the z206 smoke run reproduced **every** L2 counter bit-for-bit
  (visits 85,833; hits 230,985; evictions 16; re-derivation 9 episodes
  / 616 visits), and Sequence B/C first solves reproduce L2's okamura
  counters exactly (evictions 1,100,657; re-derivation 2,194,671).
  All pre-existing test suites pass (0 failures).
- **Retention boundaries**: `TtSolver::solve_with_boundary` adds
  `RetainGen` (advance generation only), `RetainNoGen` (keep
  everything), `RetainDecided` (keep pn == 0 / dn == 0 entries only,
  advance generation). `solve()` is unchanged (`Clear`). Until now
  cross-solve retention did not exist at all: `solve` wiped the table
  on every call, so the generation victim signal was doubly inert
  (L2 showed it is inert within a solve; it also never survived one).
- **Budget off-by-one vs L2 (recorded, harmless):** the factorial
  single runs used visit budget 5,000,001 (L2 used 5,000,000), so
  their visit totals read 5,000,002 against L2's 5,000,001 and every
  L2 counter is reproduced +1. The sequences used the runner default
  5,000,000 and match L2 exactly. All comparisons inside this report
  use one budget consistently.
- **Defect 1 — output format:** the first factorial batch was written
  with a literal `\t` two-character separator instead of tabs. The
  values were valid but the format diverged from L1/L2 raw data; the
  runner was fixed (`787b2aa`) and the whole batch re-run. The first
  batch survives only as wall-time cross-checks cited in §3.
- **Defect 2 — re-derivation attribution degenerates at retained
  boundaries:** in Sequence B's second (retained) okamura solve, the
  root frame itself is flagged (the root entry had been evicted
  during solve 1), so the *entire* solve is one outermost episode:
  re-derivation reads 1 episode / 5,000,001 visits = 100 %. That
  number is an attribution artifact, not a cost measurement; for
  retained solves ≥ 2 the interpretable counters are hit rate and
  `miss_after_eviction`, and §4 uses those. (Same lesson as L2's
  abandoned v1 episode design: the attribution rule must match the
  question.)

## 2. H-TM1 — capacity (okamura, ways = 8, fixed visit budget)

| Nominal | Entries (actual bytes) | Hit % | Evictions | Miss-after-eviction | Re-derivation share | Depth | Peak RSS |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 16 MiB | 262,144 (10 MiB) | 21.5 | 2,126,819 | 16,886,386 | **61.41 %** | 60 | 51,308 KB |
| 64 MiB | 1,048,576 (40 MiB) | 29.2 | 1,100,658 | 11,226,747 | **43.89 %** | 60 | 81,912 KB |
| 256 MiB | 4,194,304 (160 MiB) | 33.2 | 230,877 | 5,904,226 | **26.59 %** | 60 | 171,276 KB |

- Monotone decrease, −17.5 pt and −17.3 pt per 4× capacity. The
  pre-registered ≥ 10 pt bar for "capacity is an effective lever" is
  met for 256 vs 64 MiB.
- **Conflict floor:** at 256 MiB the run ends with 1,770,377 entries
  stored — 42 % of capacity — yet still records 230,877 evictions.
  Those are pure set conflicts (more than 8 live keys in one
  cluster), ordinary set-associative behaviour at λ ≈ 3.4 keys per
  cluster, not an index defect. More bytes buy fewer conflicts only
  via a lower load factor; the return per 4× is already flat
  (−17 pt twice, on a shrinking base), and capacities above
  256 MiB were **not measured** — no extrapolation is claimed.
- z206 is capacity-insensitive, as L2 predicted (re-derivation is a
  table-pressure phenomenon): visits 85,934 / 85,833 / 85,848 and
  re-derivation 0.85 % / 0.72 % / 0.69 % at 16 / 64 / 256 MiB.

## 3. H-TM2 — associativity (okamura, nominal 64 MiB, 1,048,576 entries in every row)

| Ways | Clusters | Re-derivation share | Depth | Entries at end | Evictions | z206 visits (× baseline) |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 1,048,576 | 1.59 % | **26** | **23,082** | 2,305 | 381,070 (**4.44×**) |
| 2 | 524,288 | 55.30 % | 60 | 282,744 | 77,023 | 160,451 (1.87×) |
| 4 | 262,144 | 56.79 % | 60 | 694,494 | 370,328 | 92,057 (1.07×) |
| 8 | 131,072 | 43.89 % | 60 | 983,826 | 1,100,658 | 85,833 (1.00×) |
| 16 | 65,536 | 29.76 % | 60 | 1,042,158 | 1,486,932 | 85,749 (1.00×) |

- **ways = 1 is a different search, not a better table.** 99.4 % of
  its 4,098,671 stores are same-key updates (`store_replace_same_key`
  4,073,284; `store_new` only 23,082): with one slot per key the
  frontier cannot be held, df-pn churns inside a small shallow region
  (depth 26 vs 60), and there is almost nothing to evict or
  re-derive. The 1.59 % re-derivation share measures the *absence of
  the deep search*, and z206's 4.44× visit regression confirms the
  direction. Interaction rows repeat the pattern (256 MiB / ways 1:
  share 0.11 %, depth 39, 24,115 entries).
- ways = 2 and 4 are worse than 8 on re-derivation *and* regress
  z206. ways = 16 genuinely reduces re-derivation (−32 % relative,
  z206 unchanged, re-derivation 0) but its 640 B cluster scan costs
  +72 % wall in the quiet batch (53.9 s vs 31.3 s) and +95 % in the
  contended batch — far over the +5 % bar.
- Judged jointly (re-derivation, depth progress, solve visits,
  wall), **no associativity beats 8 ways; the change is rejected.**
  The methodological residue is the point of this section: across
  associativity changes the trajectory itself moves, so any single
  counter — including the one this hypothesis pre-registered — can
  be "improved" by making the search worse. Future TT hypotheses
  must pre-register a progress guard (depth / solve visits) beside
  the retention metric.

## 4. H-TM3 / H-TM4 — multi-solve retention (64 MiB, ways = 8, policy 0 unless stated)

Cold per-problem visits (Sequence A order): z010 1,711; z027 360,974;
z147 122,750; muso 934; z206 85,833. All solves in all modes returned
the same verdict (mate) as the cold baseline.

### Sequence A — heterogeneous session (z010 → z027 → z147 → muso → z206)

| Boundary | Total visits | vs Clear | Notes |
|---|---:|---:|---|
| Clear (current behaviour) | 572,202 | — | each solve starts empty |
| RetainGen | 572,324 | +0.02 % | cross-problem entries are almost never hit; slight pollution (z206 step: 993 evictions vs 16 cold) |
| RetainNoGen | 580,023 | +1.37 % | stale entries are *worse* victims under the current policy |
| RetainDecided | 572,224 | +0.00 % | decided residue at boundaries is small (after z027: 11,698 of 193,547 entries = 6.0 %) |
| RetainGen, policy 2 (no generation preference) | 580,023 | +1.37 % | counters **identical to RetainNoGen on all five solves** |

- H-TM4's ≥ 10 % bar is missed by two orders of magnitude on the
  heterogeneous sequence: retention across *different* problems is
  worthless, because the searches are disjoint. **Rejected.**
- H-TM3: policy 0 vs policy 2 under RetainGen differ by 7,699 visits
  = **1.33 % < 5 % → rejected.** The mechanism is visible though:
  with policy 0 the generation bump makes the previous problem's
  entries preferred victims (that is the whole 1.33 %); with
  policy 2 the bump changes nothing at all on these trajectories
  (the victim priority is its only policy-gated use; the
  `amount`-reset on same-key stores did not alter any trajectory
  here — stated as an observation about these runs, not a theorem).

### Sequence B — same unsolved problem twice (okamura, budget-capped)

Both solves consume the full budget in every mode (visits are fixed
by construction, so this sequence cannot test H-TM4's visit
criterion; it tests progress). Solve 2 vs solve 1: hit rate
29.2 % → 29.5 % (RetainGen) / 30.3 % (RetainDecided);
`miss_after_eviction` 11,226,745 → 19,081,846 / 19,116,376 (the
evicted-key set is cumulative across the session under retention —
§1, Defect 2 — so the counts are not like-for-like, but there is no
sign of a progress gain: same depth 60, same budget exhaustion).
Retained residue after solve 1: 983,826 entries (RetainGen) vs
69,357 decided entries (RetainDecided, 7.1 %). **No measurable
benefit from retaining an unsolved problem's table for an identical
retry.** (A retry with an *increased* budget — iterative escalation —
was not measured; see Q2's adoption condition.)

### Sequence C — interleave (z206 → okamura → z206)

| Boundary | Total visits | z206 re-solve |
|---|---:|---:|
| Clear | 5,171,667 | 85,833 (full re-solve) |
| RetainGen | 5,085,835 (−1.66 %) | **1 visit** |
| RetainDecided | 5,085,835 (−1.66 %) | **1 visit** |

- This is the one place retention pays, and it pays completely: the
  root's *decided* entry survives okamura's 5 M-visit flood —
  L2's decided-entry protection doing exactly its measured job —
  and the re-solve is a single root lookup. The intervening okamura
  step is essentially unaffected (re-derivation 43.34 % / 42.77 %
  vs 43.89 % clear).
- RetainDecided captures **100 %** of RetainGen's benefit (identical
  totals) while retaining 4,842 of z206's 36,680 entries at the
  boundary. Per the pre-registered sub-criterion (≥ 80 %), decided-
  only retention is the efficient form — for the repeat/resume use
  case only. As a general session policy H-TM4 remains rejected.

## 5. F4 connection — memory-budget allocation guidance

F4 (Issue #17 / PR #16 follow-up §4) requires one budget pool for
(a) search TT/arena, (b) extraction working set, (c) stored
certificates / ProofDags, (d) verifier replay maps, (e) re-proving,
enforced as `StopReason::MemoryBudget` → Unknown, never a crash.
This study measures (a) for the TT path; the guidance below combines
that with the L1/L2 numbers for the rest. It is guidance for the
Gemini implementation issues (Q4), not an implementation.

1. **Account in actual bytes, not nominal MiB.** The pow2 geometry
   makes nominal sizes overstate the table by 1.6×: nominal
   16 / 64 / 256 MiB are 10 / 40 / 160 MiB of entries
   (`capacity_entries × 40 B`). Any F4 accounting must use the
   actual figure (peak RSS tracks it: 171 MB at nominal 256).
2. **TT sizing for long-mate work:** below nominal 64 MiB the
   re-derivation tax dominates (61 % at 16 MiB); nominal 256 MiB is
   the measured sweet spot under a ~1 GiB total budget (26.6 %,
   171 MB RSS). Larger sizes are unmeasured. If the total pool is
   tight, 64 MiB nominal is the floor, not 16.
3. **The certificate side is second-order in every measurement so
   far** — z206's ProofDag is 2,445 nodes and extraction +
   verification were 4.7 % of wall in L1; nothing in L1–L3 shows
   (b)–(e) competing with (a). Guidance: reserve a small fixed
   fraction (order 10 %) of the pool for (b)–(e) with the
   MemoryBudget → Unknown contract, and revisit only when a
   workload shows certificate memory binding. (This is a sizing
   judgement from the cited measurements, not itself a measurement
   of (b)–(e).)
4. **TT path vs arena path under one pool:** the arena solver
   spends 304 B/node and hit its 3 M cap at ≈1.13 GB RSS on
   okamura without convergence (L1: progress scales linearly with
   the cap); the TT engine at nominal 256 MiB uses ≈171 MB for the
   same 5 M-visit budget. Under a shared F4 pool the TT engine is
   the memory-efficient long-mate configuration; arena budgets
   should be justified by the frontier-fate numbers (80 %
   unexpanded — L2 P1 frontier-light storage) rather than by raw
   cap increases.
5. **Retention is not a budget driver.** Decided-only residue is
   69,357 entries (≈2.8 MB) after an okamura-scale solve and 19,200
   (≈0.8 MB) after z206 — noise against the TT allocation. (The
   +38 MB RSS seen in one Sequence B run was the *instrumentation's*
   cumulative evicted-key set, capped at 4 M keys; production
   retention would not carry it.)

## 6. Proposals to Gemini (implementation issues)

Each proposal states basis, expected effect, soundness impact, and
verification. Effect sizes are estimates derived from the measured
pools, not guarantees.

### Q1 — TT capacity guidance for long-mate sessions (from H-TM1, supported)
- Basis: §2. Nominal 256 MiB cuts okamura's re-derivation share
  from 43.9 % to 26.6 % (−17.3 pt) and evictions 4.8×, at 171 MB
  peak RSS; z206 unaffected.
- Proposal: when a session targets long-mate work, size the TT at
  nominal 256 MiB (actual 160 MiB) provided the F4 total budget
  admits it; keep 64 MiB nominal as the floor. Expose the *actual*
  table bytes (capacity × 40 B) wherever sizes are reported.
- Expected effect: on table-pressure-bound searches, roughly a
  quarter to a third less re-derivation work at 5 M-visit scale;
  no effect claimed on small solves or on solving okamura itself.
- Soundness impact: none. TT contents are search state; verdict
  certification is the boundary established in Issue #17 and does
  not depend on table size.
- Verification: reproduce §2's counters at 16 / 64 / 256 MiB on
  okamura (fixed budget) and z206 (full solve); verdicts identical.

### Q2 — Decided-only cross-solve retention, scoped to repeat/resume (from H-TM4 sub-finding)
- Basis: §4. Heterogeneous retention: rejected (+0.02 %). Repeated
  re-solve after an intervening flood: 85,833 → 1 visit, captured
  fully by retaining decided entries only (7.1 % of an okamura
  table, 13–52 % of z206's).
- Proposal: **do not** implement general session retention. *If and
  when* a roadmap item needs repeated or resumed solves of the same
  problem (e.g. iterative budget escalation — itself unmeasured,
  §4 Sequence B note), implement the boundary as RetainDecided
  (keep pn == 0 / dn == 0, advance generation) rather than full
  retention.
- Expected effect: re-solves of decided problems become O(1)
  lookups; undecided working set is deliberately discarded, so no
  heterogeneous-session benefit is claimed.
- Soundness impact: retained decided entries are ordinary TT
  entries — they feed the same raw search whose verdicts pass the
  Issue #17 certification boundary; retention changes no verdict
  semantics. This must be re-verified by the differential tests
  below, not assumed.
- Adoption condition: a concrete repeat/resume use case exists.
  Without one, defer — this is a measured capability in search of a
  requirement, and the report says so.
- Verification: Sequence A/B/C reproduction (this report's raw
  data) with identical verdicts on every solve; Sequence C z206
  re-solve = 1 visit.

### Q3 — No associativity change, no victim-policy change (negative results, H-TM2 / H-TM3)
- Basis: §3 (ways ≠ 8 all regress on joint evidence) and §4
  (generation preference = 1.33 % under retention, below bar).
  Combined with L2's victim-policy rejection, the current
  (decided ‖ generation ‖ amount) policy at 8 ways is retained on
  all measured axes. Do not spend implementation time here.
- Methodological rider for future TT hypotheses: pre-register a
  progress guard (max depth, solve visits) beside any retention
  metric — §3 shows a retention metric alone can be gamed by a
  worse search.

### Q4 — F4 budget accounting (from §5)
- Basis: nominal-vs-actual 1.6× discrepancy; TT-vs-arena cost
  asymmetry (171 MB vs ≈1.13 GB at comparable budgets).
- Proposal: in the Phase F-2 memory-budget implementation, account
  the TT in actual bytes, size the certificate pool as a small
  fixed fraction with the MemoryBudget → Unknown contract, and
  treat the TT engine as the default long-mate configuration under
  tight total budgets.
- Soundness impact: budget enforcement must only ever degrade to
  Unknown (F4 requirement 3); sizing itself is verdict-neutral.
- Verification: budget on/off differential on okamura and z206 —
  verdicts identical or degraded to Unknown, never flipped;
  RSS within the accounted pool.

## 7. Reproduction

```bash
# worktree: ~/workspace/shogi/rust-tsume-l3 (branch above)
cargo build --release --example l3_tt_memory
python3 run_l3.py cold fact seqA seqB seqC   # writes l3_raw/*.out + driver.log
cargo test --release --lib --tests          # all suites pass at b13c66c
```

Raw outputs: `l3_raw/*.out` (L3G/L3S/L3T lines),
`l3_raw/driver.log` (per-run `ps`/`free` snapshots). Group
definitions and budgets: `run_l3.py` (factorial singles use visit
budget 5,000,001; sequences use 5,000,000 for okamura steps and
100,000,000 elsewhere — §1).

## 8. What this report does not claim

- No mathematical proof of engine soundness is made anywhere above;
  all zero-error statements are experimental results on the listed
  positions and budgets. TT verdicts in this lineage are raw search
  outcomes; the certification boundary is Issue #17's subject, not
  this report's.
- Okamura is not solved by any configuration measured here; all
  capacity/associativity conclusions concern search efficiency at a
  fixed budget, not solving ability.
- Wall times were contention-inflated in the full batch and are used
  only for the ways = 16 scan-cost direction, which was consistent
  across the quiet and contended batches.
- Capacities above nominal 256 MiB, iterative budget escalation
  under retention, and retention across *related* (e.g.
  same-problem-different-budget or transposed) problems were not
  measured.
- The factorial's non-okamura long works are z206 plus the
  Sequence A members (at 64 MiB / ways 8 only); a broader corpus
  factorial is possible future work for the corpus line, not a
  claim made here.
