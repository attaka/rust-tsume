//! Nominal (mudaai-modulo) mate-length oracle — an independent
//! reference implementation of `D_nominal`, the game value of a
//! position under the nominal counting of SEMANTICS.md §6, for small
//! positions.
//!
//! Role in the research plan (Issue #55, Phase 2 「公称オラクル」):
//! the *operational* nominal values are certified by the exclusion
//! search (`Solver` in mudaai-exclusion mode) and the modulo predicate
//! `mudaai::is_mate_modulo`; this module computes the *ideal* value
//! straight from the definitions, with the collapsibility predicate of
//! SEMANTICS.md §4 evaluated from `D_strict` distances obtained by
//! the verified strict oracle (`oracle::solve_graph_with_frontier`).
//! The two are then differentially tested (unforced condition S4 of
//! Issue #23).
//!
//! Independence: only `movegen` and `oracle::solve_graph*` are shared
//! with the production code. The graph enumeration, the augmented
//! nominal game, and the fixed point are implemented here from
//! scratch, and nothing here feeds the production solver.
//!
//! # Mathematical formulation
//!
//! **State space.** The nominal game is played on an augmented graph.
//! `A`-nodes are positions. A defender node `P` in check with real
//! defence set `R(P)` (king moves, checker captures) and
//! interposition set `I(P)` has, besides the ordinary edges, one
//! *pending* `B`-node per interposition `a ∈ I(P)`, representing the
//! position `P_a` with the pair «defender just played `a`» in
//! progress.
//!
//! **Costs.** Every attacker checking move costs 1 ply, every real
//! defence costs 1 ply. From `B(P, a)`, the attacker's response `m`
//! costs 2 plies (1 for the interposition + 1 for `m`) unless `m` is
//! a checking capture at `a.to` whose pair `(a, m)` is *collapsible*
//! (SEMANTICS.md §4), in which case the whole pair costs 0 plies.
//! This matches the operational counting of `mudaai::mate_modulo`
//! and `Solver`'s exclusion mode, where a futile pair never enters
//! the PV and mate modulo mudaai "costs 0 plies by definition".
//!
//! **Values.** With repetition treated as attacker failure
//! (SEMANTICS.md §3, the same model as the strict oracle), the value
//! `V` of the augmented game is the least fixed point of
//!
//! ```text
//! V(mated defender node)          = 0
//! V(attacker node Q)              = min over checks m     of (1 + V(Q_m))
//! V(B(P, a))                      = min over responses m of (cost_B(P,a,m) + V(P_{a,m}))
//! V(defender node P)              = max over r ∈ R(P): 1 + V(P_r)
//!                                     a ∈ I(P): V(B(P, a))
//! ```
//!
//! and `D_nominal(root) = V(root)`. Collapsing merely reprices
//! existing edges downward, so `D_nominal ≤ D_strict`
//! (SEMANTICS.md §6), and the playout space is unchanged, so
//! `D_nominal` exists iff `D_strict` exists.
//!
//! **Mate modulo mudaai.** A defender node has value 0 exactly when
//! every defence is an interposition some checking capture turns
//! into another value-0 defender node — the structure of
//! `mudaai::is_mate_modulo`. Under the `ChainTerminal` reading of the
//! §4 terminal rule the correspondence is exact: `V(P) = 0 ⟺
//! is_mate_modulo(P)` (budget permitting), which the tests verify
//! against the production predicate.
//!
//! # Enumeration and certainty grades
//!
//! The reachable graph of even a trivial mate-in-1 can be enormous
//! (the attacker can chase the defender's king all over the board),
//! so the oracle never enumerates the full closure up front. Like
//! `oracle::solve_graph`, it expands incrementally by depth and
//! treats unexpanded nodes as unvalued. Two facts grade what the
//! oracle may claim:
//!
//! 1. **Upper bounds are always certified.** Whenever the truncated
//!    least fixed point assigns the root a value, there exists a
//!    complete derivation inside the expanded part, so
//!    «forced mate within `n` nominal plies» is proved — even when
//!    minimality is not. Fold (collapsibility) judgements are gated
//!    so they can only *under*-use folding: a pair folds only when
//!    every real defence of the node has a depth-exact strict value
//!    (the `L0` side of the §4 inequality is then exact), which
//!    makes every fold judgement sound with respect to the true
//!    game.
//! 2. **Exactness needs one of three sound bases.**
//!    * *Closed closure*: the reachable graph was enumerated
//!      completely; all values are exact.
//!    * *No interposition anywhere* (`M = 0` or no expanded defender
//!      node has an interposition edge, with the material depth rule
//!      below): no pair can fold, so the nominal game coincides with
//!      the strict game and `D_nominal = D_strict`.
//!    * The material depth rule for the no-interposition case: a
//!      derivation with nominal value `n` has strict depth at most
//!      `3n + 2M` where `M` is the defender's material count at the
//!      root (every folded pair consumes a defender piece, and each
//!      of the at most `n` counted defender moves can capture at
//!      most one replenishing piece). This bounds any hidden cheaper
//!      derivation inside the expanded region.
//!
//! Positions where none of the bases is reached within the node cap
//! return `Unknown` (適用外) or an explicitly graded upper bound —
//! never a false exact value. This is stricter than the strict
//! oracle, whose «value = derivation depth» identity makes
//! `d ≤ depth` sufficient for exactness; the nominal game's free
//! (folded) edges break that identity, which is exactly why the
//! material rule is needed.
//!
//! # Unresolved interpretation points (NOT decided here)
//!
//! SEMANTICS.md §4/§6 leave the following readings open; this module
//! implements each as an explicit policy knob and measures which
//! reading reproduces the known values instead of silently picking
//! one:
//!
//! 1. **L0 yardstick, min vs max** (§4 defines `L0(P) = min_r (1 +
//!    D_strict(P_r))`, while the operational exclusion search uses
//!    the longest real-defence branch, i.e. max).
//! 2. **Inequality offset** (§4's literal `1 + D_strict(P_{a,c}) ≤
//!    L0(P)` vs the «the interposition does not extend the mate»
//!    reading `2 + D_strict(P_{a,c}) ≤ max_r (1 + D_strict(P_r))`).
//! 3. **Terminal fold when `R(P) = ∅`** (§4's literal `L0 = ∞` makes
//!    every pair collapsible; the v2 operational rule folds a pair
//!    only when the continuation after the capture is itself
//!    mate-modulo; the strictest reading requires an immediate mate).
//!
//! `CollapsiblePairRecord` lets the differential experiments inspect
//! exactly which pairs each reading folds.

use crate::board::{Board, Move};
use crate::movegen::{checking_moves, evasion_moves, in_check, legal_moves};
use crate::oracle::{Graph, NodeKind};
use crate::piece::{Color, Piece, PieceKind};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};

/// Interpretation of the `L0` yardstick over real defences
/// (SEMANTICS.md §4). The §4 text uses `Min`; the operational
/// exclusion search uses the longest real-defence branch (`Max`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L0Yardstick {
    /// `L0(P) = 1 + min over r∈R(P) of D_strict(P_r)` (§4 literal).
    Min,
    /// `L0(P) = 1 + max over r∈R(P) of D_strict(P_r)` (operational).
    Max,
}

/// Interpretation of the offset in the §4 collapsibility inequality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairDelta {
    /// Fold iff `D_strict(P_{a,c}) + 1 ≤ L0(P)` (§4 literal).
    PlusOne,
    /// Fold iff `D_strict(P_{a,c}) + 2 ≤ L0(P)` — the «the pair,
    /// fully counted, does not extend the defender's best real
    /// defence» reading.
    PlusTwo,
}

impl PairDelta {
    fn offset(self) -> u32 {
        match self {
            PairDelta::PlusOne => 1,
            PairDelta::PlusTwo => 2,
        }
    }
}

/// Interpretation of the fold rule at defender nodes with no real
/// defence (`R(P) = ∅`), where the §4 literal `L0 = ∞` makes the
/// inequality vacuous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyRealFold {
    /// §4 literal: `L0 = ∞`, so every checking capture of the
    /// interposed piece folds the pair; the continuation after the
    /// capture keeps its value.
    Permissive,
    /// v2 operational rule: the pair folds only when the continuation
    /// after the capture is mate modulo mudaai (recursively, exactly
    /// the `is_mate_modulo` criterion).
    ChainTerminal,
    /// Strictest reading: the pair folds only when the continuation
    /// after the capture is strictly mated.
    MatedOnly,
}

/// A complete interpretation of the §4/§6 semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NominalPolicy {
    pub yardstick: L0Yardstick,
    pub delta: PairDelta,
    pub empty_real_fold: EmptyRealFold,
}

impl NominalPolicy {
    /// §4 read literally: min yardstick, `+1` inequality, permissive
    /// terminal fold.
    pub const LITERAL_S4: NominalPolicy = NominalPolicy {
        yardstick: L0Yardstick::Min,
        delta: PairDelta::PlusOne,
        empty_real_fold: EmptyRealFold::Permissive,
    };
    /// The reading closest in spirit to the operational exclusion
    /// search: max yardstick, «no extension» inequality, chain
    /// terminal fold.
    pub const OPERATIONAL_ANALOG: NominalPolicy = NominalPolicy {
        yardstick: L0Yardstick::Max,
        delta: PairDelta::PlusTwo,
        empty_real_fold: EmptyRealFold::ChainTerminal,
    };

    /// All 12 interpretation combinations, in a deterministic order.
    pub fn all() -> Vec<NominalPolicy> {
        let mut out = Vec::new();
        for yardstick in [L0Yardstick::Min, L0Yardstick::Max] {
            for delta in [PairDelta::PlusOne, PairDelta::PlusTwo] {
                for empty_real_fold in [
                    EmptyRealFold::Permissive,
                    EmptyRealFold::ChainTerminal,
                    EmptyRealFold::MatedOnly,
                ] {
                    out.push(NominalPolicy {
                        yardstick,
                        delta,
                        empty_real_fold,
                    });
                }
            }
        }
        out
    }
}

/// Root verdict of the nominal oracle. Three-valued like
/// `oracle::OracleVerdict`, with the mate side split by certainty
/// grade: `Unknown` (適用外) never conceals an unproven claim behind a
/// mate verdict, and an `UpperBound` mate is always a *certified*
/// «mate within n» derivation, just possibly not the shortest one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NominalVerdict {
    /// Forced mate with exact `D_nominal` and exact `D_strict`.
    ExactMate { nominal: u32, strict: u32 },
    /// Certified «mate within `nominal` (modulo counting) / within
    /// `strict` plies», where `strict_exact` marks whether the
    /// strict length is exact (the strict side can be exact at low
    /// depth because its value equals its derivation depth; the
    /// nominal side cannot, see the module docs).
    UpperBoundMate {
        nominal: u32,
        strict: u32,
        strict_exact: bool,
    },
    /// Unbounded refutation: the defender avoids mate forever
    /// (escape or repetition) under the §3 model. Only ever returned
    /// on a completely enumerated closure.
    NoMate,
    /// 適用外: no certified claim within the node cap. `positions`
    /// is the number of positions enumerated when the cap hit.
    Unknown { positions: usize },
}

/// One interposition-pair classification, for differential analysis.
#[derive(Debug, Clone)]
pub struct CollapsiblePairRecord {
    /// Position key of the defender node where the interposition was
    /// played (`position_key`, 128-bit).
    pub defender_key: (u64, u64),
    /// The defender's interposition `a` (USI).
    pub interposition: String,
    /// The attacker's checking capture `c` (USI).
    pub capture: String,
    /// `L0(P)` under the policy yardstick; `None` when there is no
    /// real defence (`R(P) = ∅`).
    pub l0: Option<u32>,
    /// `D_strict` of the continuation `P_{a,c}`; `None` = no value
    /// within the current expansion.
    pub strict_after: Option<u32>,
    /// Whether this policy folds the pair (cost 0).
    pub folded: bool,
}

/// Why the oracle stopped and what the values mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopBasis {
    /// The reachable graph was enumerated completely: all values
    /// exact.
    ClosedClosure,
    /// No interposition exists anywhere reachable, so the nominal
    /// game coincides with the strict game; values exact via the
    /// strict oracle's depth identity plus the material depth rule.
    NoInterpositions,
    /// The node cap was reached with certified upper bounds.
    Capped,
}

/// Report of a nominal oracle run.
#[derive(Debug, Clone)]
pub struct NominalReport {
    pub verdict: NominalVerdict,
    /// The stopping basis (only meaningful for mate/no-mate
    /// verdicts).
    pub basis: Option<StopBasis>,
    /// Positions in the enumerated graph at stop.
    pub positions: usize,
    /// Pending-pair (`B`) nodes in the augmented graph at stop.
    pub b_nodes: usize,
    /// Expansion depth reached at stop (plies).
    pub depth: u32,
    /// Defender (non-king) material count at the root — the `M` of
    /// the material depth rule.
    pub defender_material: u32,
    /// Concrete witness line achieving the reported nominal bound
    /// (USI move strings; empty for non-mate verdicts). Folds on the
    /// line are played out as real moves; the folded ones are
    /// exactly the cost-0 `B`-walks.
    pub witness: Vec<String>,
    /// Strict ply count of the witness line.
    pub witness_strict_plies: usize,
    /// Number of folded (cost-0) pairs on the witness line.
    pub witness_folded_pairs: usize,
    /// Pair classifications of the last round (capped; see
    /// `MAX_PAIR_RECORDS`).
    pub pairs: Vec<CollapsiblePairRecord>,
    /// Total interposition-capture pairs examined in the last round.
    pub pairs_total: usize,
}

/// Cap on retained `CollapsiblePairRecord` entries.
pub const MAX_PAIR_RECORDS: usize = 10_000;

/// Defensive cap on witness-walk length. A value-consistent walk is
/// bounded by the nominal value plus twice the total material (every
/// folded pair consumes a defender piece); exceeding this cap means
/// an implementation bug, so the walk panics instead of looping.
const WITNESS_WALK_CAP: usize = 10_000;

/// Strictly-improving update test with `None` treated as ∞
/// (unvalued): a node may gain a value or improve an existing one,
/// never lose one. (Rust's derived `Option` ordering puts `None`
/// *below* `Some`, the opposite of the fixed-point semantics, so the
/// relaxation must use this helper instead of `<`.)
fn improves(new: Option<u32>, cur: Option<u32>) -> bool {
    match (new, cur) {
        (Some(n), Some(c)) => n < c,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ExactKey {
    hash: u64,
    squares: [Option<Piece>; 81],
    hand_black: [u8; 7],
    hand_white: [u8; 7],
    turn: Color,
}

impl ExactKey {
    fn from_board(b: &Board) -> Self {
        Self {
            // Containment (Codex Rust audit follow-up, REQ-002): the
            // key's hash is recomputed from the position itself, never
            // copied from `b.hash`. `Board`'s stored hash fields are
            // publicly writable, so a caller-supplied board can carry
            // a stored hash that disagrees with its own squares /
            // hands / turn; trusting it made `value_at` / `strict_at`
            // lookups miss for a query board whose stored hash was
            // flipped by one bit. For every honestly maintained board
            // `compute_hash() == b.hash` (asserted by the board
            // tests), so this changes no value — it only makes the
            // key a pure function of the position.
            hash: b.compute_hash(),
            squares: b.squares,
            hand_black: b.hand_black,
            hand_white: b.hand_white,
            turn: b.turn,
        }
    }
}

impl Hash for ExactKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash.hash(state);
    }
}

/// One pending-pair node: the defender interposed `move_a` from
/// `defender`; the attacker now chooses a response among `children`.
struct BNode {
    move_a: Move,
    /// `(cost, target A-node, response move)`. `cost` is 0 for a
    /// folded pair capture, 2 for every other response.
    children: Vec<(u32, usize, Move)>,
}

/// The enumerated game graph plus the augmented nominal game.
pub struct NominalOracle {
    attacker: Color,
    boards: Vec<Board>,
    kinds: Vec<NodeKind>,
    /// All edges of expanded nodes: `(move, child A-index)`. For
    /// defender nodes the first `real_count` entries are real
    /// defences, the rest are interpositions (target = the attacker
    /// node `P_a`).
    edges: Vec<Vec<(Move, usize)>>,
    real_count: Vec<usize>,
    mate_leaf: Vec<bool>,
    /// BFS depth at first discovery.
    depth: Vec<u32>,
    /// Whether the node's edges have been generated.
    expanded: Vec<bool>,
    /// Move cache for frontier nodes deferred by the depth limit.
    cached_moves: Vec<Option<(Vec<Move>, usize)>>,
    /// `B`-node index lists per defender node (parallel to the
    /// interposition edges); rebuilt every round.
    inter_b: Vec<Vec<usize>>,
    b_nodes: Vec<BNode>,
    /// `D_strict` per node from `oracle::solve_graph_with_frontier`
    /// (upper bounds on the true values; exact when `≤ depth`).
    strict: Vec<Option<u32>>,
    /// Nominal values per node (upper bounds; see the module docs).
    values: Vec<Option<u32>>,
    b_values: Vec<Option<u32>>,
    policy: NominalPolicy,
    /// Defender (non-king) material at the root: the `M` of the
    /// material depth rule.
    defender_material: u32,
    capped: bool,
    closed: bool,
    reached_depth: u32,
    pairs: Vec<CollapsiblePairRecord>,
    pairs_total: usize,
    index: HashMap<ExactKey, usize>,
}

impl NominalOracle {
    /// Enumerate the game graph from `board` incrementally and solve
    /// both the strict and the nominal game under `policy`. The
    /// attacker is the side to move, unless the mover is itself in
    /// check (a mid-line, defender-to-move root), in which case the
    /// non-mover is the attacker. Like `oracle_solve`, synthetic
    /// impossible roots from the existing test corpus (e.g. the side
    /// not to move already in check) are tolerated and processed
    /// with the same move policy as the strict oracle, so that
    /// differential parity with `oracle_solve` is testable; the
    /// legal-root domain of SEMANTICS.md §1 remains the intended
    /// input. See the module docs for the certainty grading of the
    /// verdict.
    pub fn build(board: &Board, cap: usize, policy: NominalPolicy) -> NominalOracle {
        // The attacker is the side to move, unless the mover is
        // itself in check (a mid-line, defender-to-move root): then
        // the non-mover is the attacker.
        let attacker = if in_check(board, board.turn) {
            board.turn.opp()
        } else {
            board.turn
        };
        let defender_material = count_material(board, attacker.opp());

        let n0 = {
            let mut o = NominalOracle {
                attacker,
                boards: Vec::new(),
                kinds: Vec::new(),
                edges: Vec::new(),
                real_count: Vec::new(),
                mate_leaf: Vec::new(),
                depth: Vec::new(),
                expanded: Vec::new(),
                cached_moves: Vec::new(),
                inter_b: Vec::new(),
                b_nodes: Vec::new(),
                strict: Vec::new(),
                values: Vec::new(),
                b_values: Vec::new(),
                policy,
                defender_material,
                capped: false,
                closed: false,
                reached_depth: 1,
                pairs: Vec::new(),
                pairs_total: 0,
                index: HashMap::new(),
            };
            o.push_fresh(board);
            o
        };

        n0.deepen_loop(cap)
    }

    fn push_fresh(&mut self, b: &Board) -> usize {
        debug_assert!(
            !self.index.contains_key(&ExactKey::from_board(b)),
            "push_fresh on a known position"
        );
        let i = self.boards.len();
        self.index.insert(ExactKey::from_board(b), i);
        self.boards.push(b.clone());
        self.kinds.push(if b.turn == self.attacker {
            NodeKind::Or
        } else {
            NodeKind::And
        });
        self.edges.push(Vec::new());
        self.real_count.push(0);
        self.mate_leaf.push(false);
        self.depth.push(0);
        self.expanded.push(false);
        self.cached_moves.push(None);
        self.inter_b.push(Vec::new());
        i
    }

    /// Moves of a node, with the real-defence count for defender
    /// nodes. Mirrors the move policy of `oracle::gen_oracle_moves`
    /// so the strict side matches the verified strict oracle.
    fn gen_moves(b: &Board, attacker: Color) -> (Vec<Move>, usize) {
        if b.turn == attacker {
            let m = checking_moves(b);
            (m, 0)
        } else if in_check(b, b.turn) {
            let (real, inters) = evasion_moves(b);
            let real_n = real.len();
            let mut all = real;
            all.extend(inters);
            (all, real_n)
        } else {
            // Defender not in check (only reachable from a defender
            // root, which the API excludes): every move is real.
            let m = legal_moves(b);
            let n = m.len();
            (m, n)
        }
    }

    fn deepen_loop(mut self, cap: usize) -> NominalOracle {
        let mut frontier: VecDeque<usize> = VecDeque::from([0]);
        let mut max_depth: u32 = 1;
        loop {
            // --- expansion round -------------------------------------
            let mut next_frontier: VecDeque<usize> = VecDeque::new();
            while let Some(u) = frontier.pop_front() {
                if self.boards.len() > cap {
                    self.capped = true;
                    break;
                }
                if self.expanded[u] {
                    continue;
                }
                let d = self.depth[u];
                let (moves, real_n) = match self.cached_moves[u].take() {
                    Some(cached) => cached,
                    None => Self::gen_moves(&self.boards[u], self.attacker),
                };
                if moves.is_empty() {
                    // Defender terminal: mated when in check, a dead
                    // end otherwise. Attacker nodes with no check are
                    // dead ends for the attacker (no children).
                    if self.kinds[u] == NodeKind::And {
                        self.mate_leaf[u] = in_check(&self.boards[u], self.boards[u].turn);
                    }
                    self.expanded[u] = true;
                    continue;
                }
                if d >= max_depth {
                    self.cached_moves[u] = Some((moves, real_n));
                    next_frontier.push_back(u);
                    continue;
                }
                self.expanded[u] = true;
                let mut edges: Vec<(Move, usize)> = Vec::with_capacity(moves.len());
                let mut hit_cap = false;
                for mv in moves {
                    let next = self.boards[u].apply(mv);
                    let key = ExactKey::from_board(&next);
                    let child = match self.index.get(&key) {
                        Some(&c) => c,
                        None => {
                            let c = self.boards.len();
                            if c > cap {
                                hit_cap = true;
                                break;
                            }
                            self.index.insert(key, c);
                            self.boards.push(next.clone());
                            self.kinds.push(if next.turn == self.attacker {
                                NodeKind::Or
                            } else {
                                NodeKind::And
                            });
                            self.edges.push(Vec::new());
                            self.real_count.push(0);
                            self.mate_leaf.push(false);
                            self.depth.push(d + 1);
                            self.expanded.push(false);
                            self.cached_moves.push(None);
                            self.inter_b.push(Vec::new());
                            frontier.push_back(c);
                            c
                        }
                    };
                    edges.push((mv, child));
                }
                if hit_cap {
                    // The node was only partially expanded: its edge
                    // list would be incomplete, which is unsound for
                    // defender nodes (a missing defence could escape).
                    // Leave the node unexpanded and stop the round.
                    self.capped = true;
                    self.expanded[u] = false;
                    break;
                }
                self.real_count[u] = real_n;
                self.edges[u] = edges;
            }

            // --- solve phase -----------------------------------------
            self.reached_depth = max_depth;
            self.solve_round(max_depth);

            // --- stopping rules --------------------------------------
            if self.capped {
                return self;
            }
            if next_frontier.is_empty() {
                // Closure complete: every value is exact, and the
                // existence invariant (the nominal game reprices the
                // same playout space, so the root has a nominal value
                // iff it has a strict one) is now a theorem about
                // complete values, not a property of truncated
                // rounds.
                self.closed = true;
                debug_assert_eq!(
                    self.strict[0].is_some(),
                    self.values[0].is_some(),
                    "strict/nominal existence mismatch on a closed closure"
                );
                return self;
            }
            let strict_root = self.strict[0];
            let nominal_root = self.values[0];
            let strict_exact = strict_root.is_some_and(|d| d <= max_depth);
            if strict_exact && nominal_root.is_some() {
                // Trivial-minimality floors: an attacker-to-move
                // root costs at least 1 nominal ply, and a
                // defender-to-move root at least 0. A certified
                // value at the floor cannot be improved, whatever
                // is hidden behind the frontier.
                let at_floor = match nominal_root {
                    Some(1) => self.kinds[0] == NodeKind::Or,
                    Some(0) => self.kinds[0] == NodeKind::And,
                    _ => false,
                };
                if at_floor {
                    return self;
                }
                // No-interposition exactness: when no *expanded*
                // defender node has an interposition edge and the
                // material depth rule holds, any hidden cheaper
                // derivation (nominal value < n, hence strict depth
                // <= 3(n-1) + 2M <= max_depth-2) is fully expanded,
                // visible, and fold-free — its value would be a
                // strict value >= D_strict >= n, a contradiction. So
                // the nominal root value is exact. (Defender captures
                // can replenish interposition fodder, which is why
                // even M = 0 needs the material term.)
                let no_inter = self.no_interposition_edges()
                    && nominal_root
                        .is_some_and(|n| 3 * n + 2 * self.defender_material <= max_depth + 1);
                if no_inter {
                    return self;
                }
            }
            frontier = next_frontier;
            max_depth += 2;
        }
    }

    /// True when no expanded defender node has an interposition edge.
    fn no_interposition_edges(&self) -> bool {
        (0..self.boards.len()).all(|i| {
            self.kinds[i] != NodeKind::And
                || !self.expanded[i]
                || self.edges[i].len() == self.real_count[i]
        })
    }

    /// One solve round at expansion depth `max_depth`: strict
    /// distances with the frontier mask, gated folds, and the
    /// nominal least fixed point.
    fn solve_round(&mut self, max_depth: u32) {
        let n = self.boards.len();
        // --- strict distances (verified strict oracle) ------------
        let graph = Graph {
            kinds: self.kinds.clone(),
            children: self
                .edges
                .iter()
                .map(|es| es.iter().map(|&(_, c)| c).collect())
                .collect(),
            mate_leaf: self.mate_leaf.clone(),
        };
        let frontier_mask: Vec<bool> = (0..n).map(|i| !self.expanded[i]).collect();
        self.strict = crate::oracle::solve_graph_with_frontier(&graph, &frontier_mask);

        // --- fold gates + B nodes ---------------------------------
        self.build_b_nodes(max_depth);

        // --- nominal least fixed point ----------------------------
        self.solve_nominal();
    }

    /// Evaluate the §4 collapsibility predicate for every defender
    /// interposition pair at the current expansion and (re)materialise
    /// the pending `B` nodes.
    ///
    /// Soundness gate: a pair at a node with real defences folds only
    /// when every real defence has a depth-exact strict value, so the
    /// `L0` side of the inequality is exact; the `P_{a,c}` side may
    /// be a truncated (inflated) upper bound, which only makes the
    /// check stricter, never looser. Every fold judgement is
    /// therefore valid for the true game, and truncated values can
    /// only over-estimate the defender's resistance.
    fn build_b_nodes(&mut self, max_depth: u32) {
        let mut fold_memo: HashMap<usize, bool> = HashMap::new();
        // Reset per-round state.
        for b in self.inter_b.iter_mut() {
            b.clear();
        }
        self.b_nodes.clear();
        self.pairs.clear();
        self.pairs_total = 0;

        let n = self.boards.len();
        for p in 0..n {
            if self.kinds[p] != NodeKind::And || !self.expanded[p] {
                continue;
            }
            let real_n = self.real_count[p];
            // Real-defence strict values and their depth-exactness
            // (the `L0` gate).
            let real_strict: Vec<Option<u32>> = self.edges[p][..real_n]
                .iter()
                .map(|&(_, c)| self.strict[c])
                .collect();
            let real_exact = real_strict
                .iter()
                .all(|d| d.is_some_and(|v| v <= max_depth));
            let l0: Option<u32> = if !real_exact {
                None
            } else {
                let ds = real_strict.iter().copied().flatten();
                let picked = match self.policy.yardstick {
                    L0Yardstick::Min => ds.reduce(u32::min),
                    L0Yardstick::Max => ds.reduce(u32::max),
                };
                picked.map(|v| v + 1)
            };

            let inter_edges: Vec<(Move, usize)> = self.edges[p][real_n..].to_vec();
            let mut bs = Vec::with_capacity(inter_edges.len());
            for (a, pa) in inter_edges {
                let mut children: Vec<(u32, usize, Move)> = Vec::new();
                for &(m, m_child) in &self.edges[pa] {
                    let captures_at = m.from.is_some() && m.to == a.to;
                    let folded = if !captures_at {
                        false
                    } else if real_n == 0 {
                        match self.policy.empty_real_fold {
                            // Structural rules; unexpanded
                            // continuations stay unvalued, so an
                            // optimistic fold cannot fabricate a
                            // value (its price is 0 + None = ∞).
                            EmptyRealFold::Permissive => true,
                            EmptyRealFold::MatedOnly => self.strict[m_child] == Some(0),
                            EmptyRealFold::ChainTerminal => {
                                self.chain_folds(m_child, &mut fold_memo)
                            }
                        }
                    } else {
                        // §4 inequality with the exactness-gated L0.
                        matches!((self.strict[m_child], l0),
                            (Some(d), Some(l)) if d + self.policy.delta.offset() <= l)
                    };
                    let cost = if folded { 0 } else { 2 };
                    children.push((cost, m_child, m));
                    self.pairs_total += 1;
                    if self.pairs.len() < MAX_PAIR_RECORDS {
                        self.pairs.push(CollapsiblePairRecord {
                            defender_key: self.boards[p].position_key(),
                            interposition: a.to_usi(),
                            capture: m.to_usi(),
                            l0,
                            strict_after: self.strict[m_child],
                            folded,
                        });
                    }
                }
                let b_idx = self.b_nodes.len();
                self.b_nodes.push(BNode {
                    move_a: a,
                    children,
                });
                bs.push(b_idx);
            }
            self.inter_b[p] = bs;
        }
    }

    /// The v2 mate-modulo recursion (`is_mate_modulo` structure) on
    /// the enumerated graph: every defence of `idx` is an
    /// interposition, and each has a checking capture whose
    /// continuation is again chain-foldable (strict mate at the
    /// base). Unexpanded nodes are NOT foldable (conservative).
    ///
    /// Well-founded: the recursion follows only pair captures, each
    /// of which consumes a defender piece (hand or board), so no
    /// recursion path can repeat a position; memoisation is safe.
    fn chain_folds(&self, idx: usize, memo: &mut HashMap<usize, bool>) -> bool {
        if let Some(&v) = memo.get(&idx) {
            return v;
        }
        let v = if self.kinds[idx] != NodeKind::And || !self.expanded[idx] || self.mate_leaf[idx] {
            // Unexpanded nodes are never foldable (conservative); a
            // non-defender node is not a defender terminal.
            self.mate_leaf[idx]
        } else if !in_check(&self.boards[idx], self.boards[idx].turn) || self.real_count[idx] > 0 {
            // Not in check (not a mate-modulo candidate) or a real
            // defence remains: not mate modulo.
            false
        } else {
            // Only interpositions: every one must have a checking
            // capture at its target square whose continuation folds.
            // A node with no defence at all is either a mate leaf
            // (above) or unexpanded (above).
            let real_n = self.real_count[idx];
            let inter_edges: Vec<(Move, usize)> = self.edges[idx][real_n..].to_vec();
            let mut all_fold = true;
            for (a, pa) in inter_edges {
                let this_folds = self.edges[pa].iter().any(|&(m, m_child)| {
                    m.from.is_some() && m.to == a.to && self.chain_folds(m_child, memo)
                });
                if !this_folds {
                    all_fold = false;
                    break;
                }
            }
            all_fold
        };
        memo.insert(idx, v);
        v
    }

    /// The nominal least fixed point by only-improving relaxation
    /// from the mated seeds. Unexpanded nodes have no edges, so they
    /// stay unvalued (conservative) without an explicit mask.
    fn solve_nominal(&mut self) {
        let n = self.boards.len();
        let mut values: Vec<Option<u32>> = vec![None; n];
        for i in 0..n {
            if self.mate_leaf[i] {
                values[i] = Some(0);
            }
        }
        let mut b_values: Vec<Option<u32>> = vec![None; self.b_nodes.len()];

        let mut changed = true;
        while changed {
            changed = false;

            // B nodes: min over the attacker's responses.
            for b in 0..self.b_nodes.len() {
                let mut cand: Option<u32> = None;
                for &(cost, child, _) in &self.b_nodes[b].children {
                    if let Some(v) = values[child].map(|v| cost + v) {
                        cand = Some(match cand {
                            None => v,
                            Some(c) => c.min(v),
                        });
                    }
                }
                if improves(cand, b_values[b]) {
                    b_values[b] = cand;
                    changed = true;
                }
            }

            for i in 0..n {
                if !self.expanded[i] {
                    continue; // no edges: stays unvalued (frontier)
                }
                match self.kinds[i] {
                    NodeKind::Or => {
                        // Attacker: min over checking moves, cost 1.
                        let mut cand: Option<u32> = None;
                        for &(_, child) in &self.edges[i] {
                            if let Some(v) = values[child].map(|v| v + 1) {
                                cand = Some(match cand {
                                    None => v,
                                    Some(c) => c.min(v),
                                });
                            }
                        }
                        if improves(cand, values[i]) {
                            values[i] = cand;
                            changed = true;
                        }
                    }
                    NodeKind::And => {
                        if self.mate_leaf[i] {
                            continue; // seeded at 0
                        }
                        // Defender: max over real defences (cost 1)
                        // and pending pairs (the B value). One
                        // unvalued option means no forced mate here.
                        let real_n = self.real_count[i];
                        let mut escape = false;
                        let mut cand: Option<u32> = None;
                        for &(_, child) in &self.edges[i][..real_n] {
                            match values[child].map(|v| v + 1) {
                                None => {
                                    escape = true;
                                    break;
                                }
                                Some(v) => {
                                    cand = Some(match cand {
                                        None => v,
                                        Some(c) => c.max(v),
                                    });
                                }
                            }
                        }
                        if !escape {
                            for &b in &self.inter_b[i] {
                                match b_values[b] {
                                    None => {
                                        escape = true;
                                        break;
                                    }
                                    Some(v) => {
                                        cand = Some(match cand {
                                            None => v,
                                            Some(c) => c.max(v),
                                        });
                                    }
                                }
                            }
                        }
                        let new_val =
                            if escape || (self.edges[i].is_empty() && self.inter_b[i].is_empty()) {
                                // An escaping option, or a defender
                                // dead end that is not a mate leaf: no
                                // forced mate from here.
                                None
                            } else {
                                cand
                            };
                        if improves(new_val, values[i]) {
                            values[i] = new_val;
                            changed = true;
                        }
                    }
                }
            }
        }

        self.values = values;
        self.b_values = b_values;
    }

    /// Whether graph enumeration exceeded the cap (適用外).
    pub fn capped(&self) -> bool {
        self.capped
    }

    /// Whether the reachable closure was enumerated completely.
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Number of enumerated positions.
    pub fn positions(&self) -> usize {
        self.boards.len()
    }

    /// The policy this oracle was built with.
    pub fn policy(&self) -> NominalPolicy {
        self.policy
    }

    /// Root verdict under the policy.
    pub fn verdict(&self) -> NominalVerdict {
        if self.capped {
            // A capped run may still hold certified upper bounds.
            return match (self.values[0], self.strict[0]) {
                (Some(nominal), Some(strict)) => NominalVerdict::UpperBoundMate {
                    nominal,
                    strict,
                    strict_exact: self.strict[0].is_some_and(|d| d <= self.reached_depth),
                },
                _ => NominalVerdict::Unknown {
                    positions: self.boards.len(),
                },
            };
        }
        match (self.values[0], self.strict[0]) {
            // Uncapped stops only happen on a completely enumerated
            // closure or on the verified no-interposition depth rule
            // (see `deepen_loop`), so both values are exact here.
            (Some(nominal), Some(strict)) => NominalVerdict::ExactMate { nominal, strict },
            (None, None) => NominalVerdict::NoMate,
            _ => unreachable!("strict/nominal existence invariant at the root"),
        }
    }

    /// Exact-position lookup of an enumerated node's index.
    fn find_index(&self, board: &Board) -> Option<usize> {
        self.index.get(&ExactKey::from_board(board)).copied()
    }

    /// Nominal value of an enumerated position. Outer `None`: the
    /// position is not in the enumerated graph; inner `None`: no
    /// value (not mated within the expansion, or unexpanded).
    pub fn value_at(&self, board: &Board) -> Option<Option<u32>> {
        self.find_index(board).map(|i| self.values[i])
    }

    /// `D_strict` (truncated upper bound; exact when `≤` the reached
    /// depth) of an enumerated position.
    pub fn strict_at(&self, board: &Board) -> Option<Option<u32>> {
        self.find_index(board).map(|i| self.strict[i])
    }

    /// Iterate `(board, nominal value)` over every enumerated
    /// defender node — for differential testing of the value-0 set
    /// against `mudaai::is_mate_modulo`.
    pub fn defender_nodes(&self) -> impl Iterator<Item = (&Board, Option<u32>)> + '_ {
        (0..self.boards.len()).filter_map(move |i| {
            if self.kinds[i] == NodeKind::And {
                Some((&self.boards[i], self.values[i]))
            } else {
                None
            }
        })
    }

    /// Full report for the root: verdict, certainty basis, witness
    /// line, and pair classifications.
    pub fn root_report(&self) -> NominalReport {
        let verdict = self.verdict();
        let (witness, folded_pairs) = match verdict {
            NominalVerdict::ExactMate { nominal, .. }
            | NominalVerdict::UpperBoundMate { nominal, .. } => self.extract_witness(nominal),
            _ => (Vec::new(), 0),
        };
        let basis = if self.closed {
            Some(StopBasis::ClosedClosure)
        } else if self.capped {
            Some(StopBasis::Capped)
        } else {
            Some(StopBasis::NoInterpositions)
        };
        NominalReport {
            verdict,
            basis,
            positions: self.boards.len(),
            b_nodes: self.b_nodes.len(),
            depth: self.reached_depth,
            defender_material: self.defender_material,
            witness_strict_plies: witness.len(),
            witness,
            witness_folded_pairs: folded_pairs,
            pairs: self.pairs.clone(),
            pairs_total: self.pairs_total,
        }
    }

    /// Walk the solved game from the root along value-consistent
    /// edges, returning the witness line (USI strings) and the number
    /// of folded pairs on it.
    fn extract_witness(&self, root_value: u32) -> (Vec<String>, usize) {
        let mut line: Vec<String> = Vec::new();
        let mut folded = 0usize;
        let mut cur = 0usize;
        let mut steps = 0usize;
        // The root is an attacker node (tsume root, attacker to move).
        loop {
            steps += 1;
            assert!(
                steps <= WITNESS_WALK_CAP,
                "witness walk exceeded the defensive cap (implementation bug)"
            );
            match self.kinds[cur] {
                NodeKind::Or => {
                    let val = self.values[cur].expect("walk entered an unvalued OR node");
                    let &(mv, child) = self.edges[cur]
                        .iter()
                        .find(
                            |&&(_, child)| matches!(self.values[child], Some(vc) if vc + 1 == val),
                        )
                        .expect("OR node value must have a witness edge");
                    line.push(mv.to_usi());
                    cur = child;
                }
                NodeKind::And => {
                    if self.mate_leaf[cur] {
                        break; // mated: the line is complete
                    }
                    let val = self.values[cur].expect("walk entered an unvalued AND node");
                    // Prefer a real defence achieving the max...
                    let real_n = self.real_count[cur];
                    if let Some(&(mv, child)) = self.edges[cur][..real_n].iter().find(
                        |&&(_, child)| matches!(self.values[child], Some(vc) if vc + 1 == val),
                    ) {
                        line.push(mv.to_usi());
                        cur = child;
                        continue;
                    }
                    // ...otherwise a pending pair whose B node
                    // carries the same value.
                    let b_idx = self.inter_b[cur]
                        .iter()
                        .copied()
                        .find(|&b| self.b_values[b] == Some(val))
                        .expect("AND node value must have a witness option");
                    let b = &self.b_nodes[b_idx];
                    line.push(b.move_a.to_usi());
                    let bval = self.b_values[b_idx].expect("picked B has a value");
                    let &(cost, child, mv) = b
                        .children
                        .iter()
                        .find(|&&(cost, child, _)| {
                            matches!(self.values[child], Some(vc) if cost + vc == bval)
                        })
                        .expect("B node value must have a witness edge");
                    if cost == 0 {
                        folded += 1;
                    }
                    line.push(mv.to_usi());
                    cur = child;
                }
            }
        }
        debug_assert_eq!(
            line.len() as u64,
            root_value as u64 + 2 * folded as u64,
            "witness modulo count must equal the nominal value"
        );
        (line, folded)
    }
}

/// Count the defender's (non-king) material: hand pieces plus own
/// pieces on the board. This is the `M` of the material depth rule.
fn count_material(board: &Board, color: Color) -> u32 {
    let hand: u32 = board.hand(color).iter().map(|&c| c as u32).sum();
    let on_board: u32 = board
        .squares
        .iter()
        .filter(|p| p.is_some_and(|p| p.color == color && p.kind != PieceKind::King))
        .count() as u32;
    hand + on_board
}

/// One-shot convenience wrapper: build the oracle and return the root
/// report.
pub fn nominal_solve(board: &Board, cap: usize, policy: NominalPolicy) -> NominalReport {
    NominalOracle::build(board, cap, policy).root_report()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;

    fn key_hash(k: &ExactKey) -> u64 {
        let mut h = DefaultHasher::new();
        k.hash(&mut h);
        h.finish()
    }

    /// Containment pin (Codex Rust audit follow-up, REQ-002): the
    /// exact key must be a pure function of the position. Two boards
    /// that differ only in the publicly writable stored hash fields
    /// must key identically; a genuinely different position must not.
    #[test]
    fn exact_key_ignores_stored_hash_fields() {
        let board = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let mut tampered = board.clone();
        tampered.hash ^= 1;
        tampered.board_hash ^= 1;
        tampered.board_hash2 ^= 1;
        assert!(ExactKey::from_board(&board) == ExactKey::from_board(&tampered));
        assert_eq!(
            key_hash(&ExactKey::from_board(&board)),
            key_hash(&ExactKey::from_board(&tampered))
        );
        let other = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
        assert!(ExactKey::from_board(&board) != ExactKey::from_board(&other));
    }
}
