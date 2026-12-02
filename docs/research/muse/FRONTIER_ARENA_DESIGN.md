# P1: Lightweight Frontier Arena — Design (Stage 1)

Status: Stage 1 (design + round-trip identity tests + minimal prototype).
Base: `main` `e81b0d10299af185963c153682e7dcf7445d9e57`.
Scope of this stage: the arena data structure itself (`PackedBoard`,
`PackedMove`, `FrontierArena`) and its identity tests. **No integration
into `DfpnSolver`** — that is Stage 2, gated on the identity tests and on
counter-identical replays of representative problems.
Companion code: `src/dfpn/frontier_arena.rs` (not wired into the search).

Related: Stage 6 / L2 evaluation (Issue #36, comment 7353921195), which
quantified the benefit (arena cap 3M nodes at RSS 1,109,108 KB,
`Node` ≈ 312 B by L2's accounting) and flagged position identity and
promotion handling as the only new soundness risk, requiring this
independent branch series with round-trip identity tests.

---

## 1. Measured baseline (this tree, release)

| Type | `size_of` |
|---|---|
| `Board` | 240 B |
| `dfpn::Node` | 304 B |
| `dfpn::NodeState` | 48 B |
| `Move` | 5 B |
| `Piece` | 2 B |

`Node` layout: `board: Board` (240 B, 79% of the node), `pn: u32`,
`dn: u32`, `state: NodeState` (48 B; the `Expanded` variant holds two
heap `Vec`s), `attacker: bool`, `history_dependent: bool`,
`estimated: bool`. On top of the 304 B inline, every expanded node heap
allocates `moves: Vec<Move>` (5 B/entry) and
`children: Vec<(Move, usize)>` (16 B/entry) plus allocator slack.

`DfpnSolver::arena_cap` defaults to 3,000,000 nodes
(`src/dfpn.rs`), so the node vector alone is ≈ 912 MB at the cap
before any heap children, the graph index, or the TT.

Census of `nodes[` indexing sites (this tree): `src/dfpn.rs` 98 lines,
`src/shortest.rs` 165 lines. The `shortest.rs` sites belong to the
separate `BNode` / `GNode` arenas of `BoundedDfpn` / `GraphDfpn`, not
to `DfpnSolver`; P1 targets `DfpnSolver` only. The `shortest.rs`
arenas are a separate later decision and are **not** redesigned here.

## 2. Identity machinery in the current code (facts)

Extracted from `DfpnSolver::make_child` and `solve_inner`
(`src/dfpn.rs`); the arena design must preserve every one of these.

- I-1. A child board is `parent.board.clone()` + `make_move(mv)`
  (single clone, L2 P5). The resulting board is exact.
- I-2. The graph index maps the full-position Zobrist `hash: u64` to
  an arena index. Identity is **never hash-only**: on a lookup hit,
  the stored node's `board` is compared with full `Board` equality
  and the `attacker` flag is compared as well. A hash hit with an
  unequal board is a *hash collision*: a fresh, **unregistered** node
  is created.
- I-3. A `history_dependent` node is never shared (GHI stopgap): the
  new parent is marked `history_dependent`, and a fresh,
  **unregistered** node is created for the child.
- I-4. Path-repetition children (child hash already on the current
  path) become per-occurrence terminal leaves (`pn = INF, dn = 0`,
  `history_dependent = true`) and are **not registered** in the index.
- I-5. Every other created node is registered: `index[hash] = idx`.
  The root is pushed with `attacker = true` and registered the same
  way.
- I-6. Node indices are stable for the whole `solve`: nodes are only
  ever appended (`nodes.clear()` happens between solves, together
  with the index). Indices are stored in `children` lists, in
  `proven_leaves: HashMap<usize, ProvenLeaf>`, in `path_stamp`, and in
  `and_inter_start`; nothing renumbers them.
- I-7. `attacker` is part of node identity (I-2): the same board with
  a different attacker role is a different node. `turn` is part of
  the board; `attacker` is the node's role relative to the root.
- I-8. Value propagation ("promotion" of settled values): when a
  child settles, `dfpn_inner` re-aggregates `pn`/`dn` of the parent
  from its children (OR: min pn / sum dn; AND: sum pn / min dn,
  saturating), and `history_dependent` propagates child → parent both
  in `make_child` (I-3, and `hist` children) and in `dfpn_inner`.
  Propagation follows the recursion path and the stored child
  indices; it never needs a board.
- I-9. Piece promotion is part of position identity in two places:
  promoted kinds are distinct `PieceKind`s on the board (Tokin,
  PromotedLance, …, Horse, Dragon), and `Move::promote` distinguishes
  the two moves to the same square. Any compact representation must
  keep both distinctions exact.

## 3. `PackedBoard`: lossless position encoding (64 B)

A position is exactly `(squares, hand_black, hand_white, turn)`
(`Board::from_sfen` rebuilds every derived field — `hash`,
`board_hash`, `board_hash2`, `occ`, `king_sq_cache` — from these).
`PackedBoard` packs that tuple into `[u64; 8]` (512 bits, 476 used):

| Bits | Content |
|---|---|
| 0..405 | 81 squares × 5 bits, square order 0..=80. Code 0 = empty; codes 1..=28 = `piece_kind.index() * 2 + color_bit + 1` (14 kinds × 2 colors). |
| 405..475 | 14 hand counts × 5 bits: `hand_black[0..7]` then `hand_white[0..7]`, in `HandKind` discriminant order. Counts are ≤ 18 in every reachable position, so 5 bits are lossless. |
| 475 | turn (0 = Black, 1 = White). |
| 476..512 | spare, always zero (canonical form). |

Properties:

- **Injective on reachable positions.** Distinct `(squares, hands,
  turn)` tuples differ in at least one field, hence in at least one
  packed bit. Two different positions can never share a `PackedBoard`.
- **Canonical.** Encoding is a pure function of the tuple; the spare
  bits are zeroed, so equal positions encode to byte-identical
  values. `PackedBoard` derives `Eq + Hash` and can be used directly
  as a hash-map key.
- **Decode is exact.** `decode()` fills `squares` / hands / `turn`,
  then rebuilds the derived fields through the canonical
  construction path: the Stage 1 prototype literally routes through
  `Board::from_sfen` on the re-rendered position, so `occ`, the
  first-king-per-color cache, `hash`, and
  `(board_hash, board_hash2)` are rebuilt by the very code that
  builds them for every root position. Whether incremental
  `make_move` maintenance agrees with this from-scratch rebuild on
  **every** field is an empirical question — the identity tests (§7)
  assert it field-by-field (including `king_sq()` and `occ()`
  accessor outputs) over harvested search positions. A direct
  field-filling constructor (avoiding the SFEN round trip) is a
  Stage 2 optimisation, to be validated against the same tests.

## 4. `PackedMove`: lossless move encoding (2 B)

`u16`. Bit 15 set = drop: bits 0..7 = `to`, bits 7..10 = hand-kind
index (0..=6). Bit 15 clear = board move: bits 0..7 = `from`,
bits 7..14 = `to`, bit 14 = `promote`. `Move::drop_kind` is a base
`PieceKind` for drops, which round-trips through its `HandKind`.

## 5. Arena layout

```rust
pub struct ArenaNode {
    pub board: PackedBoard,   // 64 B
    pub pn: u32,              //  4 B
    pub dn: u32,              //  4 B
    pub moves_start: u32,     //  4 B  offset into FrontierArena::moves
    pub children_start: u32,  //  4 B  offset into FrontierArena::edges
    pub moves_len: u16,       //  2 B  legal moves known (0 until expansion)
    pub children_len: u16,    //  2 B  children created so far (a prefix)
    pub flags: u8,            //  1 B  state(2) | attacker | history_dependent | estimated
}                             // 88 B total (3 B padding)

pub struct ArenaEdge { pub mv: PackedMove, pub child: u32 }  // 8 B
```

`FrontierArena` owns `nodes: Vec<ArenaNode>`,
`moves: Vec<PackedMove>`, `edges: Vec<ArenaEdge>`, and
`index: HashMap<PackedBoard, u32>` plus a parallel
`index_attacker: HashMap<PackedBoard, u32>` split — see §6.

This mirrors `NodeState` exactly:

- `Unexpanded` ⇔ state tag 0 (`moves_len == 0`, no move storage yet).
- `Expanded { moves, children }` ⇔ state tag 1; the full legal-move
  list lives in `moves[moves_start .. moves_start + moves_len]`, the
  created children (a prefix of the move list, delayed expansion) in
  `edges[children_start .. children_start + children_len]`, with the
  invariant `edges[i].mv == moves[moves_start + i]` and
  `children_len <= moves_len`.
- `Terminal` ⇔ state tag 2.

Projected inline size: 88 B vs 304 B (−71%). Heap per expanded node
with *k* moves and *c* children: `2k + 8c` bytes in two shared,
amortised vectors vs `5k + 16c` bytes in two per-node allocations.
Projected node-vector size at the 3M cap: 264 MB vs 912 MB.

Measured (Stage 1, this branch): `size_of` confirms PackedBoard =
64 B, PackedMove = 2 B, ArenaEdge = 8 B, ArenaNode = 88 B. RSS
delta for 1,000,000 Unexpanded nodes allocated in one process
(`/proc/self/statm`, release): arena 88,158,208 B vs legacy
`Vec<Node>` 304,001,024 B — the node vector shrinks by 71.0%,
matching the projection. Linear extrapolation to the 3M cap:
≈ 252 MiB vs ≈ 870 MiB for the node vector alone (the L2 figure of
1,109,108 KB total RSS additionally includes the graph index, TT,
and per-node heap children, which this design also shrinks but the
Stage 1 measurement does not isolate).

## 6. Index type, range, and registration rules

- Indices are `u32` (`NodeId`). The arena cap (3,000,000) is far
  below `u32::MAX`; `u32::MAX` is reserved as the `NONE` sentinel.
  Stage 2 must assert `nodes.len() < u32::MAX` wherever the current
  code compares against `arena_cap`.
- Registration mirrors I-2..I-5, with the key strengthened from the
  Zobrist hash to the exact packed board:
  - `intern(board, attacker) -> (NodeId, created: bool)`: looks up
    `(PackedBoard, attacker)`; on a hit returns the existing index,
    on a miss allocates and registers. Because the key is exact,
    the current hash-collision branch (I-2) has no analogue — a
    lookup hit is a proof of identity, not a hypothesis to verify.
    (Stage 2 may still keep the full-board assert in debug builds.)
  - `alloc(board, attacker) -> NodeId`: allocates **without**
    registering — for path-repetition leaves (I-4), GHI-unshared
    children (I-3), and collision-analogue per-occurrence nodes.
  - Internally the index is two maps keyed by `PackedBoard`, one per
    attacker role, or one map keyed by `(PackedBoard, bool)`; the
    prototype uses the tuple key for clarity.
- `history_dependent` registered nodes: under the current code a node
  can become `history_dependent` **after** registration (I-8
  propagation), and `make_child` then refuses to share it (I-3).
  The arena preserves this exactly: the flag lives on the node, and
  the sharing decision stays in the search, not in the arena. The
  arena itself makes no soundness decisions.

## 7. Identity tests and position harvesting

Tests live in `src/dfpn/frontier_arena.rs` (`#[cfg(test)]`), as a
descendant module of `dfpn` so they can inspect a real search's nodes.

Harvesting (deterministic; no external files):

- H-1. **Real search nodes.** Run `DfpnSolver` on z076 (SFEN from
  `bench/problems_core.tsv`, already used in `tests/dfpn_tests.rs`)
  with the default configuration and harvest `solver.nodes[i].board`
  for every created node. Repeat for z147 and z027 with a capped
  visit budget (an `Unknown` result still leaves a fully populated
  arena; harvesting does not need a mate).
- H-2. **Deterministic playouts.** From each root SFEN of z010, z076,
  z147, z027, z206: SplitMix64-seeded pseudo-random legal playouts
  (`legal_moves` + `Board::apply`), up to 80 plies, collecting every
  visited position. This covers drops, captures, and promotions
  beyond the solver's own move ordering, and produces transpositions
  (the same position reached through different move orders).

Assertions:

- T-1. **Round trip.** For every harvested board:
  `decode(encode(board))` equals the board on **every** observable
  field — `squares`, `hand_black`, `hand_white`, `turn`, `hash`,
  `board_hash`, `board_hash2`, `king_sq(Black/White)`, `occ(Black)`,
  `occ(White)` — and `encode(decode(packed)) == packed`.
- T-2. **No collisions.** Distinct harvested boards (by full field
  equality) have distinct `PackedBoard`s; plus targeted one-field
  mutations (one square changed, one hand count ±1, turn flipped)
  always change the encoding.
- T-3. **Revisit identity.** Every transposition pair found in H-2
  (same position via different move sequences) encodes identically
  and `intern`s to the same `NodeId`; distinct positions intern to
  distinct ids; `alloc` never collides with registered ids.
- T-4. **Move round trip.** Every legal move of every harvested
  position round-trips through `PackedMove` exactly.
- T-5. **Arena mechanics.** Expansion bookkeeping preserves the
  prefix invariant of §5 (edges match the move-list prefix, lengths
  consistent) on a harvested position expanded through the arena API.

## 8. Promotion handling — impact analysis

Two meanings of "promotion" were flagged in the L2 evaluation; both
are covered.

**(a) Piece promotion.** Board packing keeps promoted kinds distinct
(I-9); `PackedMove` keeps the `promote` bit. No information is lost,
so no identity risk arises here beyond what T-1/T-4 assert.

**(b) Settled-value propagation.** `pn`/`dn` re-aggregation and
`history_dependent` propagation (I-8) operate purely on indices and
scalar fields, which the arena preserves verbatim (same fields, same
saturating arithmetic — the arithmetic stays in the search code).
The one structural requirement is **index stability** (I-6): an
index handed out by the arena must denote the same node for the
whole solve. The arena guarantees this by construction — append-only
growth, no deletion, no compaction. Consequently:

- **Prohibition for Stage 2 and beyond:** no garbage collection,
  compaction, or index renumbering of the frontier arena within a
  solve, unless every stored index (`children`, `proven_leaves`,
  `path_stamp`, `and_inter_start`, the graph index itself) is
  remapped and the remapping is itself covered by identity tests.
  Memory reclamation, if ever needed, happens between solves
  (`nodes.clear()` + index clear), exactly as today.

## 9. Stage 2 integration sketch (not part of this stage)

1. Replace `nodes: Vec<Node>` with `frontier: FrontierArena` behind
   the existing method surface (`make_child`, `dfpn_inner`, PV /
   proof extraction), decoding a node's board on demand
   (`arena.board(id) -> Board`) where the current code clones
   `nodes[idx].board`. Decode is O(81) with tiny constants; the hot
   spots that clone a board per child creation pay one decode instead
   of one 240 B clone — expected neutral-to-positive, to be measured.
2. Keep `Board`-based APIs (`estimate`, `ProofPieces`, dominance)
   unchanged; they receive decoded boards.
3. Gate: full test suite green; representative problems (z076, z010,
   z147, z027, z206 + the Stage 2 corpus spot checks) reproduce the
   current verdicts, bounds, minimality flags, and deterministic
   counters exactly; peak RSS at a fixed node count drops as
   projected. Any counter divergence stops the integration.

## 10. Risks and open questions

- R-1. Decode-from-scratch vs incremental maintenance could disagree
  on a derived field for exotic positions (e.g. double-king
  `king_sq_cache` choice). T-1 is designed to catch exactly this; a
  counterexample stops the line of work and is reported, per the
  soundness-first rule.
- R-2. Hand counts above 31 would break the 5-bit packing; they are
  unreachable under the rules (max 18 pawns, ≤ 4 of the 4-piece
  kinds, ≤ 2 bishops/rooks — enforced by `from_sfen` and by capture
  mechanics). `encode` asserts the bound in debug builds; T-1 covers
  every harvested position in release as well.
- R-3. `u16` length fields cap a node's legal moves at 65,535 —
  unreachable in shogi (max ≈ 600). `children_start`/`moves_start`
  are `u32` offsets into shared vectors sized by total edges, far
  above any reachable count at the 3M node cap.
- R-4. The `shortest.rs` arenas (`BNode`/`GNode`) keep their current
  representation; unifying them with this design is an open question
  for a later stage, not assumed here.

## 11. Stage 1 results (measured on this branch)

- Identity tests T-1..T-5 plus size/flag tests: **all pass**
  (7 run, 1 ignored memory measurement). Harvest: H-1 real search
  nodes (z076 full solve; z147 / z027 at a 60k visit budget) plus
  H-2 playouts (5 problems × 6 seeds × 80 plies), > 1,000 positions;
  T-4 checked > 10,000 legal moves including drops and promotions.
  No round-trip mismatch, no encoding collision, transpositions
  intern to identical indices. R-1 did not materialise on the
  harvested corpus.
- Full suite, default features: **223 passed / 0 failed / 2 ignored**
  (baseline 216 / 0 / 1 at `e81b0d10`; +7 new tests, +1 ignored
  memory test). With `--features research-frontier-witness`: only
  the two pre-existing failures remain (the PR #71 pair); no new
  failures.
- Clippy (`--release --all-targets`): 0 warnings. rustfmt: no new
  diffs in the touched files.
- Memory: §5 measured figures (node vector −71.0% at 1M nodes).
- **Stage 2 judgement: proceed.** The identity risk that motivated
  the separate branch series is retired on the harvested corpus;
  Stage 2 (integration into `DfpnSolver` behind the §9 gates,
  including counter-identical replays) can be planned as its own
  branch series. The prototype itself changes no search behaviour.
