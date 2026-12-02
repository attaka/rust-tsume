# MUDAAI V2 RESEARCH — in-search mudaai handling under semantics v2 (Solver lineage)

Date: 2026-12-02. Role: Muse, Principal Research Scientist (soundness
line). Continuation of Issue #23 (L2 covered the df-pn/TT mainline
question and rejected in-search filtering there on soundness grounds;
that rejection is not re-opened here). This study covers the
*Solver* (AND/OR) exclusion search, which is where semantics v2
actually lives in rt.

- Issue: https://github.com/attaka/rust-tsume/issues/23
- Branch: `research/muse/issue-23-mudaai-v2`, base = L2 tip
  `28fdb8f` (phase-t lineage `c85f1f3`). main untouched.
- Raw data: `mudaai_v2_raw/` in this folder (per-run `.out` files +
  `driver.log` with `free`/`uptime` snapshots).
- Primary metric: nominal plies (公称手数). Auxiliary: strict plies.
- Resource record: shared cell, 1.5 CPU / 6 GiB cell limit (host
  4 CPU, 7.9 GB RAM, 1 GB swap). All runs were contended by other
  lines' jobs (L3 TT-memory runs, foundation-bench, a bitboard
  build); wall times are therefore indicative only. Node/visit
  counters are deterministic and are the primary evidence.

## 0. Verdicts (pre-registered criteria of Issue #23, as scoped in the start comment)

| Hypothesis | Verdict |
|---|---|
| H-M1 refinement (soundness conditions for v2 in-search judgement in the Solver) | **Supported as refined.** The judgement is sound for the nominal length the node reports under conditions S1–S3 (all enforced by construction). Agreement with the ideal exact-L0 semantics requires two further conditions, S4 (node-local exactness of L0) and S5 (path-validity of reused sub-proofs), which the implementation does **not** enforce. The failure mode is one-directional: the operational nominal can only *understate* the ideal nominal (plus a coverage caveat under S5). No real-board counterexample was found (corpus differential + randomized hunt, §3–§4); the abstract counterexample of L2 §6.2 carries over with the relaxation mechanism made concrete (§1.2). |
| H-M2 (performance, Solver-lineage form: exclusion vs allowing+filter) | **Not supported as a general claim.** The effect is position-dependent and large in both directions: exclusion used 41× fewer nodes on z076 and was the only Solver mode to solve z147, but used 25× more nodes on z010 (which contains chūai) and was not faster on a hunt witness position. No uniform ≥15 % saving exists. |
| H-M3 (nominal agreement between mechanisms) | **Supported on every position where a value-level comparison was decidable** (z076, z147, z010: exclusion = Phase S/dfpn nominal = known nominal). The corpus candidates z191/z066/z148 (and the long works) were not decided by any rt configuration within the caps, so the broader differential remains partially open — recorded honestly, not extrapolated. A predicted non-violation (PV-filter line length ≠ game value) was confirmed with a minimal witness (§4.2). |

Newly solved works: none (no configuration solved a previously
unsolved work; z191/z066/z148/z124 remain unsolved by rt within
caps although KHO solves them — category A of the corpus
classification).
Peak RSS observed: 1,152,548 KB (z197 dfpn run, arena cap).

---

## 1. Soundness conditions, refined (task 1)

Code audited: `src/solver.rs` (`search_excl_defender`,
`eval_interposition`, `note_fail`/`note_mate`/`tt_mate_pv`),
`src/mudaai.rs` (`mate_modulo_ctl`, `filter_pv`,
`verify_line_modulo`).

### 1.1 What L0 is in the code

Pass 1 of `search_excl_defender` searches every real defence with
the full remaining budget and sets

> L0 := max over real defences of the **returned line length**.

Attacker nodes return the *first* mating line found
(checking-move generation order), not the shortest one. Hence,
node-locally, **L0_code ≥ L0\*** (the exact yardstick of H-M1),
with equality not guaranteed. Two mitigations, neither complete:

- Root iterative deepening makes the *root* value exact for the
  operational semantics: the reported root length is the minimal
  successful deepening depth.
- `mate_memo` persists across deepening iterations, so shorter
  lines found at shallower depths are preferentially reused
  (`tt_mate_pv`).

### 1.2 The property the implementation does guarantee

Every futility judgement is proven against L0_code, and the node's
reported length is `max(L0_code, chūai values) ≥ L0_code`. So no
excluded interposition is ever proven to exceed the length the
node itself reports: **the reported length is never understated
relative to the side proofs actually performed**
(self-consistency).

The residual gap is the converse direction. An interposition that
is chūai w.r.t. L0\* but futile w.r.t. an inflated L0_code is
excluded, so the operational nominal can be *smaller* than the
ideal-semantics nominal. This is exactly L2 §6.2's
relaxed-yardstick failure, with the relaxation mechanism made
concrete: the yardstick is a first-found line length (a
proven-but-not-necessarily-shortest value), not an abstract bound
U. The abstract counterexample carries over verbatim: a real reply
whose exact value is 3 but whose first-found line is 5
(L0_code = 5), and an interposition whose folded line mates in
exactly 5 — futile under L0_code, chūai under L0\* = 3; the node's
nominal is understated by the pair.

Classification is monotone in the yardstick: anything futile under
the exact yardstick is also futile under L0_code ≥ L0\*. Therefore,
absent path effects (§1.5), the ordering

> exclusion nominal ≤ ideal nominal

always holds; disagreements can only take the form of
understatement, never overstatement.

### 1.3 How folded lines are proven

- *Collapsed test*: there exists a checking capture of the
  interposed piece (a board move onto the interposition square;
  drops cannot capture) whose resulting defender node mates within
  `min(L0, plies_left)` **in the same exclusion semantics** — the
  proof is recursive and operational, not independent.
- *Full probe*: there exists a checking response with
  `2 + len ≤ L0`.
- If both probes fail, the full branch is evaluated at the node's
  real budget using the attacker's *fastest* response; the
  interposition is meaningful iff even the fastest full line
  exceeds L0 (the conservative direction), escaping iff no response
  mates.
- Probe failure is never treated as proof of non-futility.

### 1.4 Terminal condition

A node whose defences are all interpositions ends the PV only via
`is_mate_modulo` — the same recursive capture-collapsible criterion
the independent verifier uses. Budget/depth exhaustion returns
`Err` ("not verified"), never a verdict. A PV is never ended merely
because blocks are ignorable.

### 1.5 Repetition interaction

- An interposition whose resulting position is already on the
  current path is judged **Escape** (conservative direction).
- The probes inherit the current path, so futility proofs are
  *path-conditioned*: they may rely on path positions being
  forbidden (repetition = attacker failure).
- `futile_cache` stores `(node key, packed interposition) →
  smallest proven length`, reused whenever a later query's
  yardstick is at least the stored value. It has **no repetition
  guard** — unlike `note_fail`, which refuses to record a fail when
  `rep_events` changed during the sub-search. `mate_memo` is
  likewise path-free (a concrete PV is stored; `reconstruct_pv`
  replays it without consulting the current path). A futility proof
  obtained under one path can therefore be reused at the same
  defender node reached via a different path within one `solve()`
  call (caches are cleared per solve). This is a GHI-family gap,
  stated precisely: the *coverage* claim at a re-reached node rests
  on path-free reuse of path-conditioned proofs. The final PV is
  line-verified (`verify_pv_excl` = `verify_line_modulo`), which
  certifies the returned line, not the coverage of excluded
  interpositions under the current path.
- `MATE_MODULO_CACHE` (in `mudaai.rs`) is path-independent by
  construction: `mate_modulo_ctl` takes no path, its stored
  booleans are exact for the recursive definition, and exhaustion
  returns `Err`. Its only assumption is the u64 board key, shared
  with all engine memos.

### 1.6 Refined conditions (conclusion)

The in-search v2 judgement at a defender node is sound **for the
nominal length the node reports** iff:

- (S1) every real defence is fully searched — budget aborts void
  the judgement (enforced: aborts propagate and the node returns
  no verdict);
- (S2) every interposition is classified by a proof — collapsed
  ≤ L0, full ≤ L0, fastest-full > L0 for chūai, no mating response
  for escape (enforced by construction);
- (S3) L0 ≤ the node's reported length (enforced: reported =
  max(L0, chūai values)).

It agrees with the **ideal** semantics (exact-L0 classification)
iff additionally:

- (S4) L0 = L0\* — the first-found lines against every real defence
  are shortest. **Not guaranteed node-locally.**
- (S5) path-conditioned sub-proofs are reused only under paths
  where they remain valid. **Not enforced** for `futile_cache` /
  `mate_memo`.

Relation to L2's H-M1: L2's conditions (a)+(b) are the ideal
form. S1–S3 are what rt's Solver actually enforces, and they are
sufficient for the engine's reported nominal to be an internally
consistent, never-overstated value. S4/S5 are the precise points
where the operational semantics can diverge from the ideal one,
and both divergence directions are *downward* (understatement /
coverage), which is why the corpus differential (§3) and the
randomized hunt (§4) look specifically for `excl < reference`
cases.


---

## 2. Performance comparison (task 2)

Methods, all cold, single process per run, this branch's binaries:

- **X** — Solver, mudaai exclusion (semantics v2, in-search).
  Node limit 60 M; deadline 300 s (medium/short) or 120 s (long).
- **A** — Solver, mudaai allowing (strict) + `filter_pv` post-hoc.
  The nominal figure for A is the filtered *line* length (see
  §4.2 for why this is not a game value); strict plies are exact
  for the returned proof.
- **F** — DfpnSolver Full (static estimation + delayed
  interpositions, Phase S nominal minimization). `pvlen` is the
  nominal PV length, `bound` the proven strict upper bound,
  `min=1` means minimality was confirmed by the minimization pass.

Caps: X/A deadlines as above; F deadline 180–300 s, visit budget
100 M, arena cap 3 M nodes (engine default).

| Work (author, KHO found) | X: verdict / nominal / nodes / RSS | A: verdict / strict→nominal (pairs) / nodes / RSS | F: verdict / nominal / strict bound / min / visits / RSS |
|---|---|---|---|
| z076 新たなる殺意（行き詰まり, 9） | mate / **3** / 245 / 2.5 MB | mate / 9→**3** (3) / 10,180 / 2.9 MB | mate / **3** / 9 / 1 / 457 / 4.2 MB |
| z147 （谷口均, 29） | mate / **7** / 539,762 / 13.6 MB | unknown (120 s) / — / 9,621,504 / 262 MB | mate / **7** / — / 0 / 749,359 / 822 MB |
| z010 オリンピック記念組曲（安達栄司, 19） | mate / **19** / 4,341,391 / 49 MB | mate / 19→**19** (0) / 175,800 / 9.7 MB | mate / **19** / 19 / 1 / 1,763 / 7.5 MB |
| z191 （山路大輔, 17） | unknown (300 s) / — / 1,811,456 / 165 MB | unknown (300 s) / — / 14,903,296 / 471 MB | unknown (arena cap, 31 s) / — / 1,098,399 / 1,104 MB |
| z066 （藤本和, 39） | unknown (300 s) / — / 26,817,536 / 368 MB | unknown (300 s) / — / 17,829,888 / 965 MB | unknown (arena cap, 33 s) / — / 1,557,797 / 1,123 MB |
| z148 ルービック・キューブ（若島正, 39） | unknown (300 s) / — / 29,732,864 / 629 MB | unknown (300 s) / — / 15,737,856 / 965 MB | unknown (180 s deadline) / — / bound 39 recorded / 0 / 1,180,243 / 794 MB |
| z124 風鈴（角建逸, 49） | unknown (300 s) / — / 46,049,280 / 339 MB | unknown (300 s) / — / 17,431,552 / 966 MB | unknown (arena cap, 14 s) / — / 1,825,555 / 1,105 MB |
| z181 LCM（久保紀貴, 103） | unknown (120 s) / — / 90,112 / 143 MB | unknown (120 s) / — / 3,272,704 / 132 MB | unknown (visit budget 100 M, 36 s) / — / 100,000,001 / 22 MB |
| z174 （田島秀男, 137） | unknown (120 s) / — / 16,476,160 / 162 MB | unknown (120 s) / — / 5,561,344 / 262 MB | unknown (visit budget 100 M, 62 s) / — / 100,000,001 / 1,038 MB |
| z180 手裏剣（馬屋原剛, 145） | unknown (120 s) / — / 1,940,480 / 132 MB | unknown (120 s) / — / 3,025,920 / 237 MB | unknown (arena cap, 28 s) / — / 2,643,165 / 1,133 MB |
| z197 Curiosity（山路大輔, 151） | unknown (120 s) / — / 2,456,576 / 132 MB | unknown (120 s) / — / 378,880 / 61 MB | unknown (arena cap, 61 s) / — / 2,774,238 / 1,152 MB |
| z202 三鈷峰（岸本裕真, 159） | unknown (120 s) / — / 5,449,728 / 130 MB | unknown (120 s) / — / 2,649,088 / 237 MB | unknown (arena cap, 69 s) / — / 2,557,968 / 1,133 MB |
| z206 （岩村凛太朗, 49） | unknown (120 s) / — / 14,006,272 / 136 MB | unknown (120 s) / — / 2,736,128 / 149 MB | mate / **43** / 49 / 1 / 146,201 / 236 MB |

Notes:

- Wall times are omitted from the table because all runs were
  contended (see the resource record); node/visit counts are
  deterministic. Reference quiet-machine values: z206 F total
  116.7 s (Phase S), this run 206.8 s under contention, with
  identical visits (146,201) and nodes (242,785).
- z148 F recorded a proven strict bound of 39 (= KHO's found
  length) although the Full pipeline did not complete within the
  deadline: a proof existed but nominal minimization/verification
  did not finish. Recorded as Unknown with the bound noted.
- z181/z174 F exhausted the 100 M visit budget at small arena
  occupancy — a different failure mode from the arena-cap stops
  (z191/z066/z124/z180/z197/z202). Classifying failure modes per
  work is the corpus line's Step-6 material; here it is recorded,
  not analysed further.
- X's node throughput collapses on some positions (z181: 90,112
  nodes in 120 s): the per-interposition probes and `is_mate_modulo`
  checks dominate when interpositions are numerous and deep.

### Reading of the comparison

- **Agreement (H-M3)**: on all four works decided by F
  (z076/z147/z010/z206), X's nominal equals F's nominal wherever X
  also decided (z076: 3=3, z147: 7=7, z010: 19=19). z147's F
  nominal is line-level (`min=0`); z076/z010/z206 are
  minimization-confirmed (`min=1`). No nominal disagreement was
  observed anywhere.
- **Performance (H-M2)**: X vs A is position-dependent. X used
  41× fewer nodes than A on z076 (245 vs 10,180) and was the only
  Solver mode to solve z147 at all (A: unknown at 120 s with
  9.6 M nodes). But on z010 — the chūai work — X used 25× *more*
  nodes than A (4.34 M vs 175,800): every interposition must be
  priced individually, and meaningful ones force full-branch
  evaluations. On medium/long works both Solver modes are
  impractical within caps; F is the only mode that decided
  anything beyond 19 plies, and it decided only z206 among the
  candidates.

## 3. KHO / shtsume comparison (task 3)

L2 §6.1 (code-verified on the KHO fork) is inherited unchanged:
KHO's in-engine rule classifies an interposition chain as mudaai
only if the capturing check exists *and* the resulting position is
already proven in the TT (`proven_len < kDepthMaxPlus1MateLen`);
its proof search is mudaai-agnostic and its nominal derivation is
post-hoc over proven children. The gap left by L2 — shtsume — is
now filled from primary source.

**shtsume** (hkijin/shtsume, MIT, C source at commit `c48a8fa`,
read 2026-12-02 via the GitHub connector; the locally built binary
in the corpus tools directory is from this source):

- shtsume performs in-search mudaai judgement inside evasion
  generation (`generate_evasion`, `source/nevasion.c`), gated by
  the flag `g_invalid_drops` （局面表による無駄合い判定）.
- The core test is `invalid_drops` (`source/ntbase.c`): for a drop
  square `dest` adjacent to the king (distance 1), it builds the
  hypothetical position in which the *checking piece itself* (or
  another attacker piece that can move there with check, promoted
  and unpromoted variants) occupies `dest`, and returns "futile"
  only if that position is an immediate mate (`tsumi_check`) or a
  **proven mate in the position table** (`hs_tbase_lookup`, which
  answers only from entries with `pn == 0`, with hand-key
  superset/inferior comparisons). Unproven positions are never
  classified futile.
- Squares at distance ≥ 2 are generated unconditionally when some
  legal move already exists; only when no legal move has been
  found yet are additional validity checks applied (attacker's
  effect on the square, `cross_point_check`). Move (non-drop)
  interpositions have a parallel mechanism (`g_invalid_moves`,
  `valid_long`), including a reverse-check risk test
  (`check_back_risk`) for the hypothetical move.
- Proof-piece registration (`proof_koma` vs `ENEMY_MKEY` in
  `source/shtsume.c`) switches the table key by whether the
  mudaai judgement is enabled, tying the judgement to sakui
  derivation and surplus-mate handling.

Comparison table:

| | rt Solver v2 (X) | rt df-pn (F) | KHO fork | shtsume |
|---|---|---|---|---|
| Where judged | in search, at defender nodes | post-proof (Phase S minimization + filter) | post-hoc filter + in-engine PV construction | in search, inside evasion generation |
| Criterion | length-based: folded or full line within L0 (the real defences' forced length) | verified modulo line / bounded minimization | folded position already TT-proven | hypothetical position (checking piece on the interposition square) is immediate mate or table-proven mate |
| Uses unproven estimates? | no (proofs within the same semantics; but yardstick L0 may be a non-shortest proven value — §1) | no | no | no |
| Length comparison? | yes (L0 yardstick) | yes (minimization) | bounded by proven_len | no (mate/no-mate only) |
| Chūai handling | counted as real defences | counted (nominal minimization) | counted (raw lengths in TT) | n/a (generation pruning only; the search still proves the full mate) |

The shtsume/KHO family shares one design invariant with rt's
sound mechanisms and with H-M1(b): **classification is grounded
only in already-proven mates**. The three engines differ in what
the proven mate is *about*: a folded continuation (rt X, KHO), a
hypothetical relocated check (shtsume), or a completed proof
(rt F). rt X is the only one whose yardstick is a *length* taken
from sibling subtrees, which is precisely where its S4 caveat
lives.

## 4. Randomized differential hunt (task 1, empirical part)

Harness: `examples/mudaai_diff_hunt.rs` — random sparse positions
(lone defender king biased to an edge, one slider with a blocker,
extra pieces near the king, hands on both sides), three-way
comparison of X, A, and an independent exact reference
implementation of the ideal v2 game value (attacker minimizes,
defender maximizes, exact L0\*, folded/full classification as in
§1; iterative deepening with a fixpoint recheck).

- Iteration 1 (200 positions): 14 decided, 2 apparent diffs —
  both on **illegal positions** (the defender was already in
  check with the attacker to move, because the generator placed
  the slider on an open line to the king). The generator was
  fixed (blocker piece + an explicit `in_check` legality
  rejection). These two are recorded as harness artefacts, not
  engine findings.
- Iteration 2 (fixed generator, seed 1, 200 positions):
  27 decided, 25 full agreements, 2 flagged lines, both explained
  post-hoc:
  - `Sk7/2p6/3B5/9/9/9/9/9/9 b BRg 1`: exact = X = 7,
    A-filter = 5 — the line-vs-value case of §4.2 below.
  - `k8/1p7/2B6/9/9/9/9/9/9 b RRl 1`: exact undecided at its
    7-ply cap, X = A = 9 — a cap artefact, not a disagreement.
- **No value-level disagreement (X ≠ exact) was found.**

### 4.2 Line-vs-value witness (predicted, not a violation)

`filter_pv` applied to one strict PV yields the nominal length
*of that line*, not the nominal game value: the strict PV follows
the strictly longest defence, which need not be the nominally
longest. Witness above: strict PV 7 plies, filter removes 1 pair
→ a verified modulo line of length 5, while the game value
(exact reference and X) is 7. H-M3 must therefore be evaluated on
values (X vs Phase S minimization / exact reference), never on
PV-filter line lengths. This also means A's nominal column in §2
is a line statistic; the value-level comparator is F.

## 5. Applicability scope and proposals (task 4)

### 5.1 Where in-search exclusion (X) helps / hurts

Supported by §2 and the hunt:

- **Helps**: works whose difficulty is interposition *volume*
  with shallow pricing — many drops on checking rays whose folded
  lines are short. z076 (41× fewer nodes than A) and z147 (the
  only Solver mode that solves it; pawn-interposition chains make
  the allowing search explode: strict 29 plies, branching blow-up)
  are the type cases. This matches X's surviving production role
  as the USI Phase-3 fallback for z147-type works.
- **Hurts**: works with genuine chūai (z010 type). Pricing each
  interposition costs a bounded probe plus, for meaningful ones,
  a full-branch evaluation at the node's real budget; X used
  25× more nodes than A on z010. Where interpositions are
  numerous and deep (z181: 90 k nodes in 120 s), the probes and
  `is_mate_modulo` checks dominate entirely.
- **Neither Solver mode scales** to medium/long works: both were
  Unknown on every candidate ≥ 17 plies except z010. The
  exclusion mechanism does not change the AND/OR solver's
  fundamental reach; F (df-pn) remains the production engine.

### 5.2 Proposals for Gemini (implementation issues), with soundness impact

Only one proposal is made; the rest of the findings are negative
or observational and are recorded as such.

**Q1 — Add the `note_fail`-style repetition guard to
`futile_cache` (and document the same caveat for `mate_memo`).**
- Basis: §1.5. `note_fail` already refuses to record results
  whose sub-search encountered a repetition; `eval_interposition`
  records futility proofs with no such check, and the cached
  proof is path-conditioned.
- Change: snapshot `rep_events` at `eval_interposition` entry;
  skip the `futile_cache` insert when it changed during the
  probes/full-branch evaluation (the judgement for the current
  node is unaffected — only the cross-path reuse is suppressed).
- Expected effect: closes the S5 gap for the futility cache.
  Performance cost is bounded by re-proving futility at
  transposed nodes whose first proof touched a repetition —
  expected rare; must be measured on z147/z010/z076 (identical
  verdicts and nominal lengths required; node counts may grow
  slightly on z147).
- Soundness impact: strictly conservative (fewer reuses).
  Verification: existing `mudaai_tests` + `solver` test suites,
  plus the §2 X-column re-run on z076/z147/z010 requiring
  identical nominal values.
- Not proposed: the analogous guard for `mate_memo`. A stored
  mate is a concrete PV that `reconstruct_pv` replays move by
  move and `solve()` re-verifies at the root; whether path
  reuse of mate entries can produce a coverage gap is the same
  question the TT-soundness line already owns for the df-pn TT.
  Recorded as an observation for that line, not as a proposal
  here.

**No proposal** is made for: exact-L0 computation inside the
Solver (would require shortest-line searches at every defender
node — the cost is the H-M2 failure mode itself), in-search
filtering in the df-pn/TT mainline (rejected in L2, unchanged),
or performance tuning of X for medium/long works (the AND/OR
reach limit is structural, and the production direction is F).

## 6. Unfinished items (explicit, per the 2026-12-02 freeze instruction)

This study was frozen on 2026-12-02 18:17 with the following
parts incomplete. They are recorded as unfinished, not silently
dropped:

1. **Hunt scale**: the randomized hunt ran 2 × 200 positions
   (one seed). The planned enlargement (more seeds, higher
   decided-rate generator tuning) was not run. The DFPN
   adjudication path added to the hunt binary after iteration 2
   was never exercised (no post-fix DIFF occurred before the
   freeze, and the re-run with the updated classification logic
   was not performed).
2. **H-M3 breadth**: the corpus differential is decidable only
   on z076/z147/z010/z206. For the other nine candidates no rt
   configuration produced a nominal value within caps, so the
   agreement claim does not extend to them. A real-board
   counterexample to S4/S5 (operational nominal < ideal nominal)
   was **not** found; the abstract counterexample (§1.2) stands
   as the precise statement of the risk.
3. **Quiet-machine wall times**: all §2 runs were contended.
   Node/visit counters are exact; a quiet re-run for wall-time
   confirmation was not performed.
4. **shtsume**: the comparison is from source reading only; no
   shtsume runs were made in this study (its corpus solve
   records are the corpus line's Step-6 work).

## 7. Reproduction

```bash
# worktree: ~/workspace/shogi/rust-tsume-mudaai-v2
# branch: research/muse/issue-23-mudaai-v2 (base 28fdb8f)
cargo build --release --example mudaai_v2_bench --example mudaai_diff_hunt --example bench_one
cargo test --release --test mudaai_tests   # 7/7

# Solver-side methods (per position; see run_mudaai_v2.sh for the full matrix)
MV2_SFEN="<sfen>" MV2_METHOD=excl  MV2_MAX_PLIES=25 MV2_DEADLINE_MS=300000 ./target/release/examples/mudaai_v2_bench
MV2_SFEN="<sfen>" MV2_METHOD=allow MV2_MAX_PLIES=25 MV2_DEADLINE_MS=300000 ./target/release/examples/mudaai_v2_bench

# DfpnSolver Full (Phase S nominal)
RT_BENCH_SFEN="<sfen>" RT_EST_MODE=static RT_DELAYED_INTER=1 \
  RT_BENCH_SOLVE_MODE=full RT_BENCH_DEADLINE_MS=300000 RT_BENCH_PRINT_PV=1 \
  ./target/release/examples/bench_one

# Randomized differential hunt (iteration 2 configuration)
MV2_COUNT=200 MV2_SEED=1 ./target/release/examples/mudaai_diff_hunt
```

Raw outputs: `mudaai_v2_raw/*.out` (one per run) and
`mudaai_v2_raw/driver.log` (sequential log with resource
snapshots), preserved with this report in the branch under
`docs/research/issue23/`.
