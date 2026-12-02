# L2 research report — factorized follow-up to L1 (Issue #19) + mudaai in-search handling (Issue #23)

Date: 2026-12-02. Role: Muse, Principal Research Scientist (soundness /
factorization line). Engine implementation is out of scope; §7 lists the
proposals handed to Gemini as implementation issues.

- Issue #19: https://github.com/attaka/rust-tsume/issues/19 (private repo;
  links are for authorized collaborators)
- Issue #23: https://github.com/attaka/rust-tsume/issues/23
- Branch: `research/muse/issue-19-l2-factorization`, base = L1 tip
  `1f5ae4d` (phase-t lineage `c85f1f3`), instrumentation commits `81e396c`,
  plus the TT-accounting fix commit (see git log). main untouched (`2db02d7`).
- Raw data: `l2_raw/` in this folder (per-run `.out` files + `driver.log`
  with `free`/swap snapshots). L1 data: `l1_raw/`, report
  `L1_MEASUREMENT.md`.
- Test positions (cold process per run, RT_EST_MODE=static,
  RT_DELAYED_INTER=1, ProofOnly unless stated):
  - z206 (nominal 43 plies — the primary metric per the 2026-12-02
    correction; strict/exact count 49 is auxiliary):
    `l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1`
  - okamura-2004 (nominal 59): `4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1`
- Resource record: shared cell, 1.5 CPU / 6 GiB cell limit (host 4 CPU,
  7.9 GB RAM, 1 GB swap). Early L2 runs overlapped INT-2 / C11 runs
  (swap in use); the final runs (oka cap3M, all TT runs, z206 on/off
  pair) ran on a quiet machine. Counters are deterministic and
  contention-free; wall times are marked where contention applies.
  Instrumentation overhead (z206, quiet, L1+L2 timers on vs off):
  proof 1.352 s vs 1.102 s ≈ **+23 %** — timer shares below are shares
  of the instrumented run; counter-based results are exact.

Determinism cross-check: with L2 instrumentation on vs off, z206 visits
(146,201), node count (242,785) and every L1 counter match the L1 data
set exactly. The instrumentation does not alter search behaviour.

---

## 0. Verdicts (pre-registered criteria from Issue #19 / #23)

| Factor | Hypothesis | Verdict |
|---|---|---|
| 1. Bookkeeping | a single reducible component ≥ 20 % of proof time exists | **Not supported as stated** — largest single component is graph-index operations at 14.2 %. The addressable pool in aggregate is ≈ 30 % (index 14.2 + loop passes 10.5 + proof-pieces lookup 5.6). Proposals P2–P4 are justified by the aggregate; the criterion deviation is recorded, not hidden. |
| 2. Frontier growth | light frontier storage cuts arena node memory ≥ 50 % at < 10 % time cost | **Supported.** ≥ 66 % of created nodes never need their Board; a frontier-light design cuts arena node memory ≈ 57 % at okamura scale, materialization cost ≤ ~2 % of proof time. Proposal P1. |
| 3. Board representation | a compressed form cuts Board ≥ 50 % with exact identity | **Supported as a storage form, rejected as a working form.** PackedPos = 72 B (−70 %), exact eq is ~140× faster than Board's; but unpack-scan for move generation is 4–12× slower. Use it only for unexpanded frontier nodes (with P1). |
| 4. TT re-derivation | re-derivation ≥ 10 % of TT search; a victim policy improves reach ≥ 10 % | **Cost: supported** (43.9 % of visits in outermost re-derivation subtrees at 64 MiB). **Policy change: rejected** — no alternative beat the current policy under the criterion; decided-entry protection is measurably valuable, generation preference is a no-op within a single solve. No policy proposal; structural candidates recorded. |
| #23 M1 | in-search mudaai judgement is sound only under exactness conditions | **Supported (conditions identified).** Sound iff the baseline L0 is the *exact* longest forced mate of the real replies and each interposition's folded line is *proven* within L0. Using a proven upper bound instead of the exact L0 provably over-counts (abstract counterexample §6.2; real-board witness: z206 proof bound 53 vs exact 49, INT-1). In df-pn the exactness premise is generally unavailable mid-search ⇒ in-search filtering in the df-pn/TT mainline is **rejected**; the sound integration point is post-proof PV reconstruction (what KHO does). |
| #23 M3 | nominal counts agree between mechanisms | **Partially supported.** On this tree, `mudaai_tests` (z206 nominal 43 derivation, z147 chains, z010 etc.) pass 7/7; a broader non-z206 corpus check is still outstanding (corpus line). |
| #23 M2 | in-search processing saves ≥ 15 % visits/memory | **Untested — not measurable** without building the (unsound-in-general) prototype; not pursued per the M1 result. |

Newly solved works: none in L2 (measurement study). Peak RSS observed:
okamura arena cap3M 1,131,216 KB (≈ 1.08 GiB); TT runs 82 MB (v2;
the v1 runs' 180–193 MB was an artifact of the abandoned accounting —
see §5 note).

---

## 1. Method notes and one failed measurement design (kept on record)

- All L2 counters/timers are gated by the same switch as L1
  (`DfpnSolver::set_l1_enabled`), so baseline runs are bit-identical.
- **Failed design, preserved:** the first TT re-derivation accounting
  opened an "episode" at a lookup that missed on an evicted key and
  closed it at the next store of that key, charging the visits in
  between. It produced 42.5 × 10⁹ charged visits against 5.0 × 10⁶
  actual visits: `tt.lookup` is also called outside node entry (child
  pre-evaluation), so store-based closing misattributes unrelated
  work, and most episodes never closed (8.5 M open). The v1 outputs
  (`oka_tt64_p0..p3.out`) keep valid L1 policy counters but their
  `L2TT` lines must be ignored. The replacement (v2) flags a
  `search_node` frame when *its own* entry lookup missed on an
  evicted key and charges that frame's subtree visits; outermost
  flagged frames are disjoint, so their sum ≤ total visits (verified:
  2,194,671 ≤ 5,000,001). Results below are v2.
- Timers use `Instant` pairs around code sections; with ~10⁶–10⁷
  timed sections the timer overhead inflates the timed shares. The
  on/off pair (+23 % on z206) bounds this effect.

## 2. Factor 1 — bookkeeping decomposition

Primary data set: okamura arena cap3M (proof_search 11.17 s, quiet-ish;
identical trajectory to L1: 1,203,109 visits, 2,999,580 registered
nodes). Shares are of proof time in the instrumented run.

| Component | Time | Share | Unit cost / notes |
|---|---:|---:|---|
| Graph index (`HashMap<u64,usize>` get+insert) | 1.583 s | **14.2 %** | ≈ 241 ns/op over 6.57 M ops (3.57 M get, 3.00 M insert) |
| Child evaluation chain (static eval + dominance scan + TT get) | 1.400 s | 12.5 % | algorithmic content, not pure bookkeeping — listed for completeness |
| ProofPieces table lookup (`ppt.lookup` per make_child) | 0.622 s | 5.6 % | 174 ns/call × 3.57 M, table essentially empty (0–7 entries) |
| Selection scans (best + second, incl. `on_path` HashSet lookups) | 0.531 s | 4.8 % | ~2 full child scans per iteration |
| Board apply (clone + move + hashes) in make_child | 0.337 s | 3.0 % | 94 ns/child |
| Children `Vec` clone per main-loop iteration | 0.256 s | 2.3 % | 101 ns/call (allocation-dominated), 2.53 M calls, 23.0 M elems |
| Aggregation pass (pn/dn recompute over children) | 0.240 s | 2.1 % | 23.0 M edge reads ≈ 10 ns/read — random access into a 912 MB arena |
| Parent Board clone in make_child | 0.203 s | 1.8 % | 57 ns/clone |
| history_dependent propagation scan | 0.151 s | 1.4 % | 1 more full child scan per iteration |
| **Timed total** | **5.32 s** | **47.7 %** | residual = movegen (L1: ≈ 24 %), descent control, estimate machinery, timer overhead |

Structural facts behind the numbers:

- Per main-loop iteration the child list is **cloned once and scanned
  ≈ 4 times** (aggregate, hd-scan, best-select, second-select) —
  2.53 M iterations × 9.1 children. The clone exists only to satisfy
  the borrow checker.
- `on_path` is a `HashSet<usize>` consulted per child in the
  selection scan (≈ 23 M lookups).
- `path.contains` (path-repetition test) is called 12.57 M times
  (3.5× per make_child: link test + two dominance-related sites),
  each a linear scan (≤ 126 M element visits).
- Board clones per run: 3.57 M parent clones + 3.57 M inside
  `apply_move` + 0.59 M at expansion + 1.16 M at TT store ≈ **8.9 M
  clones of 240 B**. The TT engine (same crate) already demonstrates
  make/unmake on a single Board.
- The index key is already a full Zobrist hash; the std HashMap then
  applies SipHash to it and stores buckets separately from the nodes
  Vec, so every op is a probable cache miss on a ~70 MB bucket array.

z206 (proof 1.352 s, quiet) shows the same ordering at smaller scale:
eval chain 17.0 %, index 5.3 %, ppt 4.3 %, select 2.7 %, apply 1.9 %,
children clone 1.7 %, aggregation 1.6 %, hd scan 1.2 %, parent clone
1.1 % (timed total 36.5 %). Index share grows with arena size
(cache pressure), as expected.

**Judgement.** H-L2-1's single-component ≥ 20 % bar is not met by any
component; the largest reducible single item is the graph index
(14.2 %). Three components have concrete, low-risk reduction
mechanisms (P2 index, P3 loop passes, P4 ppt fast path) totalling
≈ 30 % of proof time in addressable pool. Recorded as "not supported
as stated; proposals justified by aggregate" — the pre-registered
criterion is not retroactively rewritten.

## 3. Factor 2 — frontier growth and light storage

Node fate at search end (bitset over all created arena nodes;
"read" = the node's (pn,dn) was consumed by a parent aggregation):

| Run | Expanded | Read-but-unexpanded (frontier) | Terminal, never visited | Untouched |
|---|---:|---:|---:|---:|
| z206 | 58,865 (24.2 %) | 180,361 (74.3 %) | 2,992 | 0 |
| okamura cap1M | 190,198 (19.0 %) | 805,110 (80.5 %) | 4,692 | 0 |
| okamura cap3M | 586,902 (19.6 %) | 2,399,318 (80.0 %) | 13,734 | 0 |

- Every created node is read at least once (by its parent's
  aggregation) — but aggregation reads only (pn, dn), never the Board.
- A node's Board is actually needed only when: it is expanded
  (586,902 at cap3M), it is the target of a transposition link and
  must be identity-checked (links to unexpanded nodes: 437,959 of
  571,919 links = 76.6 %; distinct targets ≤ that), or it is a
  terminal node visited for PV/certificate extraction (≤ 13,734).
  **Upper bound on nodes ever needing a Board ≈ 34 %; at least 66 %
  of created nodes never need theirs.**
- Materialization source is always available: a frontier node is
  created by expanding its parent, and that parent is by construction
  expanded (Board retained). One `apply` (≈ 94 ns in-engine; 34–39 ns
  in the isolated bench) materializes the child; a materialized node
  keeps its Board, so no recursive re-generation chains occur.
  Worst-case materializations at cap3M ≈ 586,902 (first visits) +
  437,959 (link checks) ≈ 1.02 M × ~0.1–0.2 µs ≈ **0.1–0.2 s ≈ 1–2 %
  of proof time**. (A link check can alternatively compare the packed
  form without full materialization — §4.)
- Memory model at cap3M (node = 304 B incl. 240 B Board; arena total
  912 MB): expanded nodes keep full nodes (586,902 × 304 B = 178 MB);
  frontier nodes become 88 B records (non-Board Node fields 64 B +
  position hash 8 B + parent index/move 16 B): 2,412,678 × 88 B =
  212 MB. **Total ≈ 390 MB vs 912 MB → −57 %**, i.e. ≈ 1.75× the
  effective node capacity at the same RSS, or the same capacity at
  ~0.52 GB less RSS. Criterion (≥ 50 % cut, < 10 % time) **met**.

**Judgement: supported.** Proposal P1 (§7). Soundness constraints for
P1 are listed there (identity must stay exact — full Board or exact
packed comparison at link time; path-repetition semantics unchanged;
certificate extraction works on materialized Boards only).

## 4. Factor 3 — Board representation

Board anatomy (measured `size_of`): Board = 240 B = squares
`[Option<Piece>; 81]` 162 B + hands 7 B + 7 B + turn 1 B + three hash
fields 24 B + king cache 2 B + occupancy `[u128; 2]` 32 B + alignment.
Essential state is only squares + hands + turn (≈ 177 B raw, ≈ 61 B
at 5 bits/square + 5 bits/hand-count). The other ~63 B are
recomputable caches.

Which identity decisions depend on what (code-verified):

| Decision | Depends on | Hash-only? |
|---|---|---|
| Arena graph index | `board.hash` key + **full Board eq on hit** | no (eq backstop) |
| df-pn path repetition | `board.hash` values on the path only | **yes (pre-existing)** |
| TT key | (board_hash, board_hash2) 128-bit + **full hand comparison** | squares: hash-only (pre-existing) |
| Dominance entries | full squares stored and compared | no |
| Certificate verification | replay on real Boards | no |

Project rule (AGENTS.md §1.4): proofs/dominance must not rest on hash
equality alone. Any candidate whose identity is hash-only is rejected
by the pre-registered criterion regardless of speed.

Micro-benchmark (`examples/l2_board_bench.rs`, 2 runs, medians;
`l2_raw/board_bench_r{1,2}.txt`). PackedPos = 5 bits/square state
(0 = empty, 1..=28 = piece kind × colour) + 5 bits × 14 hand counts +
turn bit = **72 B (−70 %)**:

| Operation | Board | PackedPos |
|---|---:|---:|
| copy | 5.4–9.9 ns (clone) | 0.9 ns |
| exact eq | 514–1,370 ns | 3.7–9.3 ns (**~140× faster**; Board's derived eq walks 81 enum slots) |
| position-hash recompute | 78–97 ns | 120–230 ns (same order; okamura readings noisy under contention) |
| full square scan (movegen-style read) | 42–132 ns | 451–527 ns (**4–12× slower**) |
| pack from Board | — | 73–169 ns |
| apply move + full rehash (isolated) | 34–39 ns | — |

**Judgement: split.** As a *working* representation PackedPos is
rejected (scan cost hits move generation, the one place L1 showed
real algorithmic time). As the *storage* form for unexpanded frontier
nodes it is supported: identity stays exact (full packed comparison,
not a hash), eq is far cheaper than Board eq, and the hash fields a
frontier record needs can be stored alongside (parent index + move +
hash, §3's 88 B record can carry the packed form instead at
72 + 16 = 88 B — same budget). P1 specifies packed storage with
materialization on first visit.

## 5. Factor 4 — TT re-derivation cost and victim policy

Method (v2, §1): a frame is flagged when its own entry lookup misses
on a previously evicted key; outermost flagged subtrees are charged
their visit counts. TT engine, 64 MiB, static + delayed interpositions.

okamura, fixed budget 5,000,001 visits, per policy (L1 counters from
the v1 factorial runs; re-derivation from v2 runs — trajectories are
identical: p2 ≡ p0 and p3 ≡ p1 in *every* counter, see below):

| Policy | Hits | dom_hits | Evictions | Max depth | Outermost re-derivation |
|---|---:|---:|---:|---:|---|
| 0 = current (decided ‖ generation ‖ amount) | 12,499,734 | 1,303,261 | 1,100,657 | 60 | 1,109,918 episodes, **2,194,671 visits = 43.9 %** |
| 1 = no decided protection | 10,918,511 (−12.6 %) | 722,122 (−44.6 %) | 1,418,992 (+28.9 %) | 63 | 1,244,586 episodes, 1,936,024 visits = 38.7 % |
| 2 = no generation preference | identical to 0 in all counters | | | | (same trajectory ⇒ same as 0) |
| 3 = amount only | identical to 1 in all counters | | | | (same trajectory ⇒ same as 1) |

- Episode cost histogram (policy 0): 94.6 % of outermost episodes
  cost exactly 1 visit (the re-entered node decides immediately);
  16,077 episodes cost 11–100; 1,730 cost 101–1,000; 89 cost > 1,000
  (max 4,996). ≈ 21 % of all visits are 1-cost re-derivations;
  ≈ 19 % sit in episodes costing ≥ 11.
- z206 (solves; 85,833 visits): only 9 outermost episodes, 616 visits
  (0.72 %) — re-derivation is a large-table-pressure phenomenon, not
  a small-solve one.
- Two mechanisms protect different assets: decided-entry protection
  preserves proof reuse (hits +14.5 %, dominance hits +80 % relative
  to policy 1) but makes undecided entries the preferred victims,
  raising their re-derivation; amount-only eviction preserves more
  of the undecided working set (deeper reach, less re-derivation
  share) at the cost of proof reuse. Neither dominates.
- **Generation preference is unmeasurable in a single solve**:
  generation changes only on `clear()` between solves, so within one
  solve all entries share it and policies 0/2 (resp. 1/3) produce
  bit-identical searches. Evaluating it needs a multi-solve (USI
  session) benchmark — recorded as a methodological note for the TT
  line, not as a defect.

**Judgement.** Re-derivation cost ≥ 10 %: **supported** (43.9 % of
visits occur in subtrees whose root entry was evicted; the avoidable
fraction is bounded by the Proven/Disproven-hit losses inside that
figure — the number is an upper-bound attribution, stated as such).
Victim-policy improvement ≥ 10 % without regression: **not achieved
by any tested variant → policy change rejected.** The current policy
is retained. Structural candidates (entry compression to raise
effective capacity; wider associativity against cluster conflicts —
1.05 M one-visit episodes indicate conflict-driven churn) are
recorded without a pre-registered proposal; each needs its own
measurement issue before implementation.

Note on RSS: v1 runs reported peak RSS 180–193 MB; the v2 runs report
82 MB for the same configuration. The difference is explained by the
v1 binary itself: its abandoned episode accounting accumulated up to
8.5 M open episodes in a HashMap (≈ 110 MB). The v2 figure (82 MB) is
the clean one; the v1 RSS values are an artifact of the failed
measurement design and are kept visible for that reason.

## 6. Issue #23 — mudaai handling during search

Metric premise (owner correction, 2026-12-02): the nominal count
(公称手数) is the primary metric; the strict legal-move count is
auxiliary. For z206: nominal 43, strict 49, the difference being
exactly 3 interposition/capture pairs at the end of the main line
(INT-1). "43-ply complete solve" phrasing is not used.

### 6.1 The two rt mechanisms and KHO's (code-verified)

- rt exclusion search (`src/solver.rs`): at a defender node, real
  replies are searched first; L0 = the longest forced-mate length
  among them. Each interposition is then judged by
  `eval_interposition`: futile iff the folded line (capture it and
  continue) mates within L0, counting the pair as 0 extra plies, or
  the full line mates within L0 counting all plies; interpositions
  exceeding L0 are *chūai* (中合) and counted as real replies. A
  node whose replies are all interpositions is terminal iff the
  recursive mate-modulo criterion (`src/mudaai.rs`) holds.
- rt df-pn mainline: search allows interpositions; afterwards
  `filter_pv` removes interposition/capture pairs from the PV and
  accepts the shortened line only if `verify_line_modulo` re-verifies
  it independently. Phase S builds nominal 43 / strict 49 on this.
- KHO fork (`~/workspace/shogi/kho/KomoringHeights-optimized-main`):
  (a) the same post-hoc filter as a script (`script/mudaai_filter.py`;
  MUDAAI_REPORT.md: applied to 220 verified works, 0 re-verification
  failures; it also exposed 20 works whose PV branch choice itself
  was wrong — the filter as a diagnostic); (b) in-engine, in
  `BuildTsumePv` / `EstimateTsumeLen`: an interposition chain is
  treated as mudaai **only if the capturing check exists and the
  resulting position is already proven in the TT with
  `proven_len < kDepthMaxPlus1MateLen`** — if the folded position is
  not proven, it is *not* judged mudaai. PV selection always ranges
  over proven children only; the proof search itself is
  mudaai-agnostic (TT stores raw lengths).
- shtsume: no local source available; **not examined** (recorded as
  unconfirmed rather than guessed).

### 6.2 H-M1 — exactness condition and a counterexample (abstract model)

Claim (theoretical): in-search classification "interposition I is
futile" is sound for nominal-length purposes iff both hold:
(a) L0 is the **exact** longest forced-mate length over the real
replies (not a proven upper bound, not an estimate), and
(b) for I, the folded line's mate is **proven** within L0 under the
same counting convention used for L0.
KHO's in-engine rule is exactly (b) with the TT-proven length, and it
never classifies from an unfinished node — consistent with the claim.

Counterexample to the relaxed version (replace (a) by a proven upper
bound U ≥ L0): defender node with one real reply R whose exact
forced mate is 3 plies (L0 = 3), and one interposition I whose folded
line mates in exactly 5 plies counting the pair, i.e. 3 plies modulo
the pair. With U = 5 (a valid proven bound, e.g. from a non-shortest
proof), the test "folded ≤ U" classifies I as futile and reports the
node as mate-in-3 modulo; but I actually extends the full-length
mate to 5 > L0 = 3, i.e. I is a genuine chūai that must be counted —
the nominal length is under-reported by the pair. Real-board witness
that proven bounds exceed exact lengths in this engine: z206's own
df-pn proof bound was 53 against the exact 49 (INT-1) — a 4-ply gap
of exactly the kind that breaks the relaxed test at the 43/49
boundary (the terminal interpositions sit at plies 44–49).

Consequence for df-pn/TT: mid-search, a node's (pn, dn) and any
proven bound are exactly the relaxed quantities above; the exact L0
generally does not exist until the subtree is fully decided and
shortest lengths are computed (Phase S does this post-proof).
**Therefore in-search mudaai filtering in the df-pn/TT mainline is
rejected on soundness grounds.** The sound integration points are:
post-proof PV reconstruction over proven children (KHO-style, which
rt's Phase S already implements for the reported line), and the
existing exclusion search where (a)+(b) are enforced by construction
(both passes complete before classification).

### 6.3 H-M3 / H-M2 status

- H-M3 (agreement): on this tree `cargo test --test mudaai_tests`
  passes 7/7 (z206 terminal interpositions → nominal derivation,
  z147 pawn-interposition chains, z010, z076, …). This is a
  spot-check on works already covered by rt's suite, not the
  broader corpus differential (non-z206 works with interpositions)
  registered in #23; that remains open and is handed to the corpus
  line. No disagreement found so far.
- H-M2 (performance of in-search processing): not measured. Given
  §6.2, the only sound in-search variant would need exact lengths
  mid-search, which df-pn does not maintain; building an unsound
  prototype to time it was judged not useful. Recorded as untested
  with reason, per the negative-results rule.

## 7. Proposals to Gemini (implementation issues)

Each proposal states basis, expected effect, soundness impact, and
verification. Effect sizes are estimates derived from the measured
pools, not guarantees.

### P1 — Frontier-light arena nodes (Factors 2 + 3)
- Basis: §3 fate counts; §4 PackedPos bench. ≥ 66 % of created nodes
  never need their Board; frontier nodes are read only for (pn, dn).
- Design: two node classes in the arena. Expanded nodes keep the
  full Node (304 B). Unexpanded frontier nodes are stored as an
  88 B record (packed position 72 B + parent arena index + the move
  that created them; position hash derivable/stored within the
  budget), promoted to a full node on first visit or when a link
  check needs full identity (packed comparison first — exact, and
  ~140× cheaper than Board eq — materialize only on packed equality
  or when the node is visited).
- Expected effect: arena memory −57 % at okamura scale (912 MB →
  ≈ 390 MB at 3 M created nodes); equivalently ~1.75× node capacity
  at equal RSS. Materialization ≤ ~2 % of proof time (§3).
- Soundness impact: none if identity stays exact. Path-repetition
  uses stored hashes exactly as today. Certificate extraction and
  PV reconstruction operate on promoted (full) nodes only; promotion
  must be forced along any extracted line.
- Verification: identical verdicts/visits/node counts on z206,
  z147, z027 and the L1 corpus positions with the feature on/off;
  RSS comparison on okamura cap sweep; mudaai + dfpn test suites.

### P2 — Purpose-built graph index (Factor 1)
- Basis: index ops = 14.2 % of okamura proof time (≈ 241 ns/op);
  the key is already a Zobrist hash re-hashed by SipHash in a
  separate bucket array.
- Design: open-addressing table (power-of-two, linear/quadratic
  probing) keyed by the existing u64 hash, storing arena indices;
  keep the full-Board eq backstop on hits (soundness unchanged).
- Expected effect: index time −40–60 % ⇒ proof time −6–9 % on
  okamura-class searches; smaller on z206-class (index 5.3 %).
- Soundness impact: none (same key, same eq backstop, same
  collision accounting counters).
- Verification: identical L1 counters (links, collisions, visits)
  on the L1/L2 run set; wall-time A/B on okamura cap3M.

### P3 — Main-loop single-pass restructure (Factor 1)
- Basis: children clone 2.3 % + aggregation 2.1 % + hd scan 1.4 % +
  selection 4.8 % ≈ 10.5 % of proof; the child list is cloned once
  and scanned ~4× per iteration; `on_path` is a HashSet lookup per
  child per iteration.
- Design: iterate children by index without cloning (split borrows
  or index-based access); fuse aggregation + hd propagation into one
  pass; replace `on_path: HashSet<usize>` with an epoch array
  (`Vec<u32>` path-epoch per node, O(1) array read).
- Expected effect: −3–6 % of proof time; less allocator pressure.
- Soundness impact: none — traversal order and tie-breaking must be
  preserved exactly.
- Verification: identical visits/nodes/verdicts on the L1/L2 run set
  (the counters are a strict regression oracle).

### P4 — ProofPieces lookup fast path (Factor 1)
- Basis: `ppt.lookup` costs 174 ns (okamura) to 226 ns (z206) per
  make_child (5.6 % of okamura proof, 4.3 % of z206) while the table
  holds 0–7 entries in every measured run; the cost is Control
  construction + hashing + verification scaffolding per child.
- Design: cheap pre-check (empty table / root-key miss on a small
  direct-mapped front cache) that returns "no advice" without
  building the full lookup context; full path unchanged on a
  front-cache hit candidate.
- Expected effect: −2–4 % of proof time when the table is cold
  (the common case in current benchmarks).
- Soundness impact: none if the pre-check is conservative (any
  doubt → full lookup). The ppt only ever supplies *advice*
  (history-dependence flags); a false "no advice" would be a
  soundness bug — the pre-check must be exact, and the existing
  history-dependence tests are the oracle.
- Verification: identical `hd_unshared` / verdicts / visits on the
  run set, plus the dfpn history-dependence test suite.

### P5 — make_child Board handling (Factor 1)
- Basis: ≈ 8.9 M Board clones per okamura cap3M run (parent clone +
  clone inside apply + expansion + TT-store clones ≈ 0.54 s timed
  in make_child alone).
- Design: construct the child Board in place (single clone, apply
  in place — `apply_move` already has an in-place core used by the
  TT engine's make/unmake); avoid the extra clone at TT store by
  storing from the arena node.
- Expected effect: −1.5–2.5 % of proof time.
- Soundness impact: none (same resulting Boards).
- Verification: identical counters on the run set.

### P6 — TT: no victim-policy change (negative result, Factor 4)
- Basis: §5 factorial. The current (decided ‖ generation ‖ amount)
  policy is retained; do not spend implementation time on victim
  tuning. If TT work is scheduled, the measured problem is
  capacity/conflict churn (43.9 % of visits under evicted roots,
  94.6 % of episodes costing 1 visit): candidate directions are
  entry-size reduction and associativity, each requiring its own
  measurement issue first (no effect size is claimed here).

## 8. Reproduction

```bash
# worktree: ~/workspace/shogi/rust-tsume-l2 (branch above)
cargo build --release --example l2_measure --example l2_board_bench
python3 run_l2.py z206_l2on z206_l2off oka_cap1m_l2on oka_cap3m_l2on \
    z206_tt64_p0_v2 oka_tt64_p0_v2 oka_tt64_p1_v2
./target/release/examples/l2_board_bench \
    "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1"
cargo test --release --test mudaai_tests   # 7/7 on this tree
```

Raw outputs: `l2_raw/*.out` (L1M/L1S/L1P/L1TT/L2S/L2R/L2TT lines),
`l2_raw/driver.log` (per-run free/swap snapshots), board bench in
`l2_raw/board_bench_r{1,2}.txt`. The v1 TT outputs
(`oka_tt64_p{0..3}.out`) are the policy-factorial source for L1
counters only (§1 warning applies to their L2TT lines).

## 9. What this report does not claim

- No mathematical proof of engine soundness is made anywhere above;
  all zero-error statements are experimental results on the listed
  positions and budgets.
- Timer shares are from instrumented runs (+23 % overhead on z206);
  they rank components, they are not production timings.
- §6.2's claim is a theoretical condition plus an abstract
  counterexample and one real-board witness (z206 bound 53 vs exact
  49, from INT-1); it is not a claim that rt's current code violates
  the condition — both current mechanisms were verified to respect
  it (§6.1).
