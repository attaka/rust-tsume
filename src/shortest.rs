//! Phase S: KomoringHeights v1.1.0-inspired depth-bounded df-pn+
//! shortest-mate search with upper/lower ply-bound transposition tables,
//! finite vs unconditional disproof separation, GHI-safe repetition
//! provenance, and `ProofDag` guidance.

use crate::board::{Board, Move, Z_SQ, Z_TURN};
use crate::control::{Control, StopReason};
use crate::dfpn::frontier_witness::FrontierHints;
use crate::dfpn::{gen_moves, INF};
use crate::movegen::{checking_moves, in_check, is_mated};
use crate::piece::{Color, Piece};
use crate::proof::{
    check_proof_dag_for_controlled, copy_subdag_into, index_proof_dag_controlled,
    verify_proof_dag_covering, ExactBoardKey, Proof, ProofDag, ProofId,
};
use crate::solver::verify_pv_for;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

const EST_DEPTH: usize = 3;
const EST_BUDGET: u64 = 1200;
const EST_CLAMP: u32 = 1_000_000;
const BATCH: usize = 6;
const DEFAULT_ARENA_CAP: usize = 2_000_000;

fn sat_add(a: u32, b: u32) -> u32 {
    a.saturating_add(b).min(INF)
}

fn board_only_key(board: &Board) -> u64 {
    let mut h = 0u64;
    for (i, sq) in board.squares.iter().enumerate() {
        if let Some(p) = sq {
            h ^= Z_SQ[p.kind.index() * 2 + (p.color == Color::White) as usize][i];
        }
    }
    if board.turn == Color::White {
        h ^= Z_TURN;
    }
    h
}

fn hand_leq(a: &[u8; 7], b: &[u8; 7]) -> bool {
    a.iter().zip(b.iter()).all(|(&x, &y)| x <= y)
}

/// Depth / mate-length encoding modelled on KomoringHeights `MateLen`.
/// Internally stores `len + 1` so `-1` (`MINUS_1`), `0` (`ZERO`), finite
/// depths `1..UNBOUNDED_MAX`, and infinity (`UNBOUNDED`) share a single total order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MateLen(u16);

impl MateLen {
    pub const UNBOUNDED_MAX: usize = 60_000;
    pub const MINUS_1: Self = Self(0);
    pub const ZERO: Self = Self(1);
    pub const UNBOUNDED: Self = Self(Self::UNBOUNDED_MAX as u16 + 1);
    pub const UNBOUNDED_PLUS_1: Self = Self(Self::UNBOUNDED_MAX as u16 + 2);

    /// Encode `plies` (`>= UNBOUNDED_MAX` saturates to `UNBOUNDED`).
    pub fn from_plies(plies: usize) -> Self {
        if plies >= Self::UNBOUNDED_MAX {
            Self::UNBOUNDED
        } else {
            Self(plies as u16 + 1)
        }
    }

    /// True if this represents unbounded (`+infinity`).
    pub fn is_unbounded(self) -> bool {
        self.0 >= Self::UNBOUNDED.0
    }

    /// Returns finite ply count, or `None` for `MINUS_1` and `UNBOUNDED`.
    pub fn plies(self) -> Option<usize> {
        if self == Self::MINUS_1 || self.is_unbounded() {
            None
        } else {
            Some((self.0 - 1) as usize)
        }
    }

    /// Add `k` plies, preserving `UNBOUNDED` as a fixed point.
    pub fn add_plies(self, k: u16) -> Self {
        if self.is_unbounded() {
            self
        } else {
            Self(self.0.saturating_add(k).min(Self::UNBOUNDED.0))
        }
    }

    /// Subtract `k` plies, preserving `UNBOUNDED - k == UNBOUNDED` (KH invariant).
    pub fn sub_plies(self, k: u16) -> Self {
        if self.is_unbounded() {
            Self::UNBOUNDED
        } else {
            Self(self.0.saturating_sub(k))
        }
    }
}

/// Strategy controlling shortest-mate post-proof minimization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MinimizationPolicy {
    /// Phase S default: KH bounded df-pn+ seeded with `ProofDag` interior
    /// proven upper bounds + attack move-ordering hints (no pruning of
    /// shorter lines outside the initial DAG).
    #[default]
    ProofDagGuided,
    /// KomoringHeights-equivalent baseline: bounded df-pn+ with shared
    /// upper/lower TT bounds and hand dominance, without `ProofDag` seeding
    /// or move-ordering hints.
    KhBoundedDfpn,
    /// Legacy exhaustive AND/OR iterative deepening (`Solver::solve`),
    /// retained for controlled ablation.
    LegacyAndOr,
}

/// Policy controlling whether certified acyclic disproofs from the initial
/// df-pn arena may be seeded into `SharedBounds` before shortening (Item 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisproofSeedPolicy {
    /// Default: start minimization with an empty disproof table (completely immune
    /// to C5 stale/history-dependent flag leakage from initial df-pn).
    #[default]
    Off,
    /// Seed only strictly acyclic checkless-terminal fixpoint disproofs from the
    /// initial df-pn arena (never trusting `history_dependent`, `dom`, or `tt`).
    CertifiedAcyclic,
}

/// Statistics collected across bounded shortening iterations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShortestStats {
    pub iterations: usize,
    pub bounded_visits: u64,
    pub bounded_nodes: usize,
    pub est_nodes: u64,
    pub proof_reuse_hits: u64,
    pub disproof_reuse_hits: u64,
    pub disproof_entries: usize,
    pub proof_entries: usize,
    pub ghi_aborts: u64,
    pub ghi_repairs: u64,
    pub seeded_disproofs: usize,
}

/// Outcome of `minimize_strict_mate_*`.
#[derive(Debug, Clone)]
pub enum ShortestOutcome {
    /// `strict_plies` is proven both achievable (`proof_dag` strictly valid
    /// with max plies `== strict_plies`) and minimal (`strict_plies == 1` or
    /// path-independently disproven at `strict_plies - 2`).
    ExactMinimal {
        strict_plies: usize,
        pv: Vec<Move>,
        proof_dag: Arc<ProofDag>,
        stats: ShortestStats,
    },
    /// Minimization stopped before certifying minimality (resource cap,
    /// cancellation, deadline, GHI ambiguity, or invalid entry state).
    Incomplete {
        best_plies: usize,
        best_pv: Option<Vec<Move>>,
        best_proof: Option<Arc<ProofDag>>,
        stop_reason: Option<StopReason>,
        stats: ShortestStats,
    },
}

#[derive(Clone, Copy, Debug)]
struct BoundEntry {
    disproven_len: MateLen,
    proven_len: MateLen,
}

impl Default for BoundEntry {
    fn default() -> Self {
        Self {
            disproven_len: MateLen::MINUS_1,
            proven_len: MateLen::UNBOUNDED_PLUS_1,
        }
    }
}

#[derive(Clone)]
struct BoundedDomEntry {
    squares: [Option<Piece>; 81],
    turn: Color,
    atk: [u8; 7],
    def: [u8; 7],
    disproven_len: MateLen,
}

#[derive(Clone)]
struct IndexedProof {
    exact_plies: usize,
    dag: Arc<ProofDag>,
    proof_id: ProofId,
    attack_move: Option<Move>,
}

/// Persistent `(disproven_len, proven_len)` transposition table plus finite/unbounded
/// dominance disproof cache bound to a single `attacker: Color`.
///
/// Unverified external disproof insertion is intentionally disallowed: external callers
/// must use [`SharedBounds::record_verified_disproof`].
pub struct SharedBounds {
    attacker: Color,
    entries: HashMap<ExactBoardKey, BoundEntry>,
    dom: HashMap<u64, Vec<BoundedDomEntry>>,
    proofs: HashMap<ExactBoardKey, IndexedProof>,
    use_dominance: bool,
}

impl SharedBounds {
    pub fn new(attacker: Color, use_dominance: bool) -> Self {
        Self {
            attacker,
            entries: HashMap::new(),
            dom: HashMap::new(),
            proofs: HashMap::new(),
            use_dominance,
        }
    }

    pub fn attacker(&self) -> Color {
        self.attacker
    }

    /// Verify `board` cannot force mate for `self.attacker` within `dlen` plies
    /// (for finite `dlen`: via an isolated path-independent bounded search; for
    /// `MateLen::UNBOUNDED`: only when `board.turn == self.attacker` has zero legal
    /// checking moves), and record it only if verified.
    pub fn record_verified_disproof(
        &mut self,
        board: &Board,
        dlen: MateLen,
        ctl: &mut Control,
    ) -> Result<bool, StopReason> {
        ctl.check_now()?;
        if dlen == MateLen::MINUS_1 {
            return Ok(false);
        }
        if dlen.is_unbounded() {
            if board.turn == self.attacker && checking_moves(board).is_empty() {
                self.record_disproof(board, MateLen::UNBOUNDED);
                return Ok(true);
            }
            return Ok(false);
        }

        let root_is_attacker = board.turn == self.attacker;
        let mut isolated = SharedBounds::new(self.attacker, self.use_dominance);
        let mut checker =
            BoundedDfpn::new(board, root_is_attacker, dlen, &mut isolated, false, ctl);
        if checker.nodes[0].state != NodeState::Terminal && !checker.aborted {
            checker.search(0, INF, INF);
        }
        if let Some(reason) = checker.stop_reason {
            return Err(reason);
        }
        let verified = checker.nodes[0].dn == 0 && checker.nodes[0].rep_deps.is_empty();
        if verified {
            let final_dlen = checker.nodes[0].disproven_len.max(dlen);
            self.record_disproof(board, final_dlen);
        }
        Ok(verified)
    }

    pub(crate) fn record_certified_unbounded_disproof(&mut self, board: &Board) {
        self.record_disproof(board, MateLen::UNBOUNDED);
    }

    fn record_unbounded_disproof(&mut self, board: &Board) {
        self.record_disproof(board, MateLen::UNBOUNDED);
    }

    fn record_disproof(&mut self, board: &Board, dlen: MateLen) {
        if dlen == MateLen::MINUS_1 {
            return;
        }
        let key = ExactBoardKey::from_board(board);
        let entry = self.entries.entry(key).or_default();
        if entry.proven_len <= dlen {
            // Never violate disproven_len < proven_len.
            return;
        }
        if dlen > entry.disproven_len {
            entry.disproven_len = dlen;
        }
        if self.use_dominance {
            let bkey = board_only_key(board);
            let atk = *board.hand(self.attacker);
            let def = *board.hand(self.attacker.opp());
            let list = self.dom.entry(bkey).or_default();
            if list.len() < 16 {
                for existing in list.iter_mut() {
                    if existing.turn == board.turn
                        && existing.squares == board.squares
                        && existing.atk == atk
                        && existing.def == def
                    {
                        if dlen > existing.disproven_len {
                            existing.disproven_len = dlen;
                        }
                        return;
                    }
                }
                list.push(BoundedDomEntry {
                    squares: board.squares,
                    turn: board.turn,
                    atk,
                    def,
                    disproven_len: dlen,
                });
            }
        }
    }

    fn record_proven(
        &mut self,
        key: ExactBoardKey,
        plen: MateLen,
        dag: Option<(Arc<ProofDag>, ProofId, Option<Move>)>,
    ) {
        if plen.is_unbounded() {
            return;
        }
        let entry = self.entries.entry(key).or_default();
        if plen <= entry.disproven_len {
            return;
        }
        if plen < entry.proven_len {
            entry.proven_len = plen;
        }
        if let (Some(p), Some((dag, proof_id, attack_move))) = (plen.plies(), dag) {
            self.proofs
                .entry(key)
                .and_modify(|cur| {
                    if p < cur.exact_plies {
                        *cur = IndexedProof {
                            exact_plies: p,
                            dag: Arc::clone(&dag),
                            proof_id,
                            attack_move,
                        };
                    }
                })
                .or_insert(IndexedProof {
                    exact_plies: p,
                    dag,
                    proof_id,
                    attack_move,
                });
        }
    }

    /// Current known `(disproven_len, proven_len)` interval at `board` (`FinalRange`).
    /// Returns unknown interval if `attacker != self.attacker`.
    pub fn final_range(&self, board: &Board, attacker: Color) -> (MateLen, MateLen) {
        if attacker != self.attacker {
            return (MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1);
        }
        let key = ExactBoardKey::from_board(board);
        let (mut dlen, plen) = self
            .entries
            .get(&key)
            .map_or((MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1), |e| {
                (e.disproven_len, e.proven_len)
            });
        if self.use_dominance {
            let bkey = board_only_key(board);
            if let Some(list) = self.dom.get(&bkey) {
                let atk = board.hand(self.attacker);
                let def = board.hand(self.attacker.opp());
                for e in list {
                    if e.turn == board.turn
                        && e.squares == board.squares
                        && hand_leq(atk, &e.atk)
                        && hand_leq(&e.def, def)
                        && e.disproven_len > dlen
                    {
                        dlen = e.disproven_len;
                    }
                }
            }
        }
        (dlen, plen)
    }

    fn disproven_bound(&self, board: &Board, key: &ExactBoardKey) -> MateLen {
        let mut best = self
            .entries
            .get(key)
            .map_or(MateLen::MINUS_1, |e| e.disproven_len);
        if self.use_dominance {
            let bkey = board_only_key(board);
            if let Some(list) = self.dom.get(&bkey) {
                let atk = board.hand(self.attacker);
                let def = board.hand(self.attacker.opp());
                for e in list {
                    if e.turn == board.turn
                        && e.squares == board.squares
                        && hand_leq(atk, &e.atk)
                        && hand_leq(&e.def, def)
                        && e.disproven_len > best
                    {
                        best = e.disproven_len;
                    }
                }
            }
        }
        best
    }

    pub fn disproof_entries(&self) -> usize {
        self.entries
            .values()
            .filter(|e| e.disproven_len > MateLen::MINUS_1)
            .count()
    }

    pub fn proof_entries(&self) -> usize {
        self.proofs.len()
    }
}

#[derive(Clone)]
enum BoundedLeafProof {
    Mated,
    OnePly(Move),
    Tree(Proof),
    SubDag(Arc<ProofDag>, ProofId),
}

#[derive(Clone, PartialEq)]
enum NodeState {
    Unexpanded,
    Expanded {
        moves: Vec<Move>,
        children: Vec<(Move, usize)>,
    },
    Terminal,
}

#[derive(Clone)]
struct BNode {
    board: Board,
    key: ExactBoardKey,
    rem: MateLen,
    attacker: bool,
    pn: u32,
    dn: u32,
    state: NodeState,
    proven_len: MateLen,
    disproven_len: MateLen,
    /// Sorted-free set of `(recursion_depth, exact_board_key)` ancestors on the
    /// active stack whose path-repetition leaves contributed to this disproof.
    /// Empty iff the disproof is independent of all ancestors above this node.
    rep_deps: Vec<(usize, ExactBoardKey)>,
    leaf_proof: Option<BoundedLeafProof>,
}

struct EstOut {
    pn: u32,
    dn: u32,
    proof: Option<(usize, Proof)>,
    rep_deps: Vec<(usize, ExactBoardKey)>,
}

#[allow(clippy::too_many_arguments)]
fn bounded_estimate(
    board: &Board,
    attacker: bool,
    rem: MateLen,
    depth: usize,
    ctl: &mut Control,
    path_keys: &mut Vec<ExactBoardKey>,
    bounds: &SharedBounds,
    hints: &mut FrontierHints,
) -> EstOut {
    if ctl.step().is_err() {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    let bkey = ExactBoardKey::from_board(board);
    if let Some(rd) = path_keys.iter().position(|&k| k == bkey) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: vec![(rd, bkey)],
        };
    }
    if !attacker && is_mated(board) {
        return EstOut {
            pn: 0,
            dn: INF,
            proof: Some((0, Proof::Mated)),
            rep_deps: Vec::new(),
        };
    }
    if rem <= MateLen::ZERO {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if rem <= bounds.disproven_bound(board, &bkey) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if cfg!(feature = "research-frontier-witness")
        && depth == 0
        && rem > MateLen::ZERO
        && hints.has_witness(board, attacker)
    {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    let moves = gen_moves(board, attacker);
    hints.generated += 1;
    if cfg!(feature = "research-frontier-witness") && depth == 0 {
        hints.remember(board, attacker, &moves);
    }
    if moves.is_empty() {
        return if attacker {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: Vec::new(),
            }
        } else if in_check(board, board.turn) {
            EstOut {
                pn: 0,
                dn: INF,
                proof: Some((0, Proof::Mated)),
                rep_deps: Vec::new(),
            }
        } else {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: Vec::new(),
            }
        };
    }
    if !attacker && rem <= MateLen::from_plies(1) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if depth == 0 {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }

    let cur_depth = path_keys.len();
    path_keys.push(bkey);
    let rem_c = rem.sub_plies(1);
    let mut out = if attacker {
        let mut pn = INF;
        let mut dn = 0u32;
        let mut proven: Option<(usize, Proof)> = None;
        let mut all_reps: Vec<(usize, ExactBoardKey)> = Vec::new();
        let mut aborted_loop = false;
        for mv in moves {
            if ctl.stop_reason().is_some() {
                aborted_loop = true;
                break;
            }
            let cb = board.apply(mv);
            let c = bounded_estimate(&cb, false, rem_c, depth - 1, ctl, path_keys, bounds, hints);
            for dep in c.rep_deps {
                if dep.0 < cur_depth && !all_reps.contains(&dep) {
                    all_reps.push(dep);
                }
            }
            if ctl.stop_reason().is_some() {
                aborted_loop = true;
                break;
            }
            if c.pn == 0 {
                if let Some((cp, cproof)) = c.proof {
                    let cand = (
                        1 + cp,
                        Proof::Attack {
                            mv,
                            child: Box::new(cproof),
                        },
                    );
                    if proven.as_ref().is_none_or(|(bp, _)| cand.0 < *bp) {
                        proven = Some(cand);
                    }
                }
                pn = 0;
                dn = INF;
                break;
            }
            if c.pn < pn {
                pn = c.pn;
            }
            dn = sat_add(dn, c.dn);
        }
        if pn == 0 {
            EstOut {
                pn: 0,
                dn: INF,
                proof: proven,
                rep_deps: Vec::new(),
            }
        } else if dn == 0 && !aborted_loop {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: all_reps,
            }
        } else {
            EstOut {
                pn: pn.clamp(1, EST_CLAMP),
                dn: dn.clamp(1, EST_CLAMP),
                proof: None,
                rep_deps: Vec::new(),
            }
        }
    } else {
        let mut pn = 0u32;
        let mut dn = INF;
        let mut disproven_reps: Option<Vec<(usize, ExactBoardKey)>> = None;
        let mut all_proven = true;
        let mut max_plies = 0usize;
        let mut replies: Vec<(Move, Proof)> = Vec::with_capacity(moves.len());
        for mv in moves {
            if ctl.stop_reason().is_some() {
                all_proven = false;
                break;
            }
            let cb = board.apply(mv);
            let c = bounded_estimate(&cb, true, rem_c, depth - 1, ctl, path_keys, bounds, hints);
            if ctl.stop_reason().is_some() {
                all_proven = false;
                break;
            }
            if c.dn == 0 {
                let mut deps = Vec::new();
                for dep in c.rep_deps {
                    if dep.0 < cur_depth && !deps.contains(&dep) {
                        deps.push(dep);
                    }
                }
                disproven_reps = Some(deps);
                all_proven = false;
                break;
            }
            if c.dn < dn {
                dn = c.dn;
            }
            pn = sat_add(pn, c.pn);
            if c.pn == 0 {
                if let Some((cp, cproof)) = c.proof {
                    if 1 + cp > max_plies {
                        max_plies = 1 + cp;
                    }
                    replies.push((mv, cproof));
                } else {
                    all_proven = false;
                }
            } else {
                all_proven = false;
            }
        }
        if let Some(deps) = disproven_reps {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: deps,
            }
        } else if all_proven {
            EstOut {
                pn: 0,
                dn: INF,
                proof: Some((max_plies, Proof::Defend { replies })),
                rep_deps: Vec::new(),
            }
        } else {
            EstOut {
                pn: pn.clamp(1, EST_CLAMP),
                dn: dn.clamp(1, EST_CLAMP),
                proof: None,
                rep_deps: Vec::new(),
            }
        }
    };
    path_keys.pop();
    if out.pn == 0 && out.proof.is_none() {
        out.pn = 1;
        out.dn = 1;
    }
    out
}

struct BoundedDfpn<'a, 'c> {
    nodes: Vec<BNode>,
    arena_index: HashMap<(ExactBoardKey, MateLen), usize>,
    on_path: HashSet<usize>,
    path_keys: Vec<ExactBoardKey>,
    bounds: &'a mut SharedBounds,
    use_proof_guidance: bool,
    hints: FrontierHints,
    ctl: &'a mut Control<'c>,
    visits: u64,
    est_nodes: u64,
    proof_reuse_hits: u64,
    disproof_reuse_hits: u64,
    ghi_aborts: u64,
    ghi_repairs: u64,
    aborted: bool,
    stop_reason: Option<StopReason>,
}

impl<'a, 'c> BoundedDfpn<'a, 'c> {
    fn new(
        board: &Board,
        root_is_attacker: bool,
        rem: MateLen,
        bounds: &'a mut SharedBounds,
        use_proof_guidance: bool,
        ctl: &'a mut Control<'c>,
    ) -> Self {
        let mut s = Self {
            nodes: Vec::new(),
            arena_index: HashMap::new(),
            on_path: HashSet::new(),
            path_keys: Vec::new(),
            bounds,
            use_proof_guidance,
            hints: FrontierHints::default(),
            ctl,
            visits: 0,
            est_nodes: 0,
            proof_reuse_hits: 0,
            disproof_reuse_hits: 0,
            ghi_aborts: 0,
            ghi_repairs: 0,
            aborted: false,
            stop_reason: None,
        };
        let root_idx = s.create_node(board.clone(), root_is_attacker, rem, true);
        debug_assert_eq!(root_idx, 0);
        s
    }

    fn check_budget(&mut self) -> bool {
        if self.aborted {
            return false;
        }
        if self.nodes.len() > DEFAULT_ARENA_CAP {
            self.aborted = true;
            self.stop_reason = Some(StopReason::MemoryBudget);
            return false;
        }
        if let Err(reason) = self.ctl.step() {
            self.aborted = true;
            self.stop_reason = Some(reason);
            return false;
        }
        true
    }

    fn rep_deps_match_path(&self, deps: &[(usize, ExactBoardKey)]) -> bool {
        deps.iter()
            .all(|(rd, rkey)| self.path_keys.get(*rd) == Some(rkey))
    }

    fn get_or_make_child(&mut self, parent_idx: usize, mv: Move) -> usize {
        let child_board = self.nodes[parent_idx].board.apply(mv);
        let attacker = !self.nodes[parent_idx].attacker;
        let rem = self.nodes[parent_idx].rem.sub_plies(1);
        let key = ExactBoardKey::from_board(&child_board);

        // Path repetition takes precedence: repetition on current stack is a
        // path-dependent leaf anchored at its ancestor depth.
        if let Some(rd) = self.path_keys.iter().position(|&k| k == key) {
            let idx = self.nodes.len();
            self.nodes.push(BNode {
                board: child_board,
                key,
                rem,
                attacker,
                pn: INF,
                dn: 0,
                state: NodeState::Terminal,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: rem,
                rep_deps: vec![(rd, key)],
                leaf_proof: None,
            });
            return idx;
        }

        if let Some(&existing) = self.arena_index.get(&(key, rem)) {
            if self.nodes[existing].attacker == attacker {
                let valid =
                    if self.nodes[existing].dn == 0 && !self.nodes[existing].rep_deps.is_empty() {
                        self.rep_deps_match_path(&self.nodes[existing].rep_deps)
                    } else {
                        true
                    };
                if valid {
                    return existing;
                }
                // Cross-path repetition mismatch: create unshared node on this path.
                self.ghi_repairs += 1;
                return self.create_node(child_board, attacker, rem, false);
            }
        }

        self.create_node(child_board, attacker, rem, true)
    }

    fn create_node(&mut self, board: Board, attacker: bool, rem: MateLen, register: bool) -> usize {
        let key = ExactBoardKey::from_board(&board);
        let idx = self.nodes.len();

        let (
            mut pn,
            mut dn,
            mut state,
            mut proven_len,
            mut disproven_len,
            mut rep_deps,
            mut leaf_proof,
        ) = (
            1u32,
            1u32,
            NodeState::Unexpanded,
            MateLen::UNBOUNDED_PLUS_1,
            MateLen::MINUS_1,
            Vec::new(),
            None,
        );

        if !attacker && is_mated(&board) {
            pn = 0;
            dn = INF;
            state = NodeState::Terminal;
            proven_len = MateLen::ZERO;
            leaf_proof = Some(BoundedLeafProof::Mated);
        } else if rem <= MateLen::ZERO {
            pn = INF;
            dn = 0;
            state = NodeState::Terminal;
            disproven_len = MateLen::ZERO;
        } else if !attacker && rem <= MateLen::from_plies(1) {
            // Defender node has legal evasions only if not mated; wait: if mated
            // we returned above! Could defender stalemate without check? In tsume
            // defender is always in check at defender nodes, still double check `in_check`.
            let legal = crate::movegen::legal_moves(&board);
            if legal.is_empty() && in_check(&board, board.turn) {
                pn = 0;
                dn = INF;
                state = NodeState::Terminal;
                proven_len = MateLen::ZERO;
                leaf_proof = Some(BoundedLeafProof::Mated);
            } else {
                pn = INF;
                dn = 0;
                state = NodeState::Terminal;
                disproven_len = MateLen::from_plies(1);
            }
        } else if let Some(ip) = self.bounds.proofs.get(&key) {
            let ip_len = MateLen::from_plies(ip.exact_plies);
            if ip_len <= rem {
                pn = 0;
                dn = INF;
                state = NodeState::Terminal;
                proven_len = ip_len;
                leaf_proof = Some(BoundedLeafProof::SubDag(Arc::clone(&ip.dag), ip.proof_id));
                self.proof_reuse_hits += 1;
            }
        }

        if state == NodeState::Unexpanded {
            let dbound = self.bounds.disproven_bound(&board, &key);
            if rem <= dbound {
                pn = INF;
                dn = 0;
                state = NodeState::Terminal;
                disproven_len = dbound;
                self.disproof_reuse_hits += 1;
            } else if attacker && rem == MateLen::from_plies(1) {
                let checks = checking_moves(&board);
                let has_checks = !checks.is_empty();
                let mut found_mate = None;
                for mv in checks {
                    let nb = board.apply(mv);
                    if is_mated(&nb) {
                        found_mate = Some(mv);
                        break;
                    }
                }
                state = NodeState::Terminal;
                if let Some(mv) = found_mate {
                    pn = 0;
                    dn = INF;
                    proven_len = MateLen::from_plies(1);
                    leaf_proof = Some(BoundedLeafProof::OnePly(mv));
                } else {
                    pn = INF;
                    dn = 0;
                    if has_checks {
                        disproven_len = MateLen::from_plies(1);
                        if register {
                            self.bounds.record_disproof(&board, disproven_len);
                        }
                    } else {
                        disproven_len = MateLen::UNBOUNDED;
                        if register {
                            self.bounds.record_unbounded_disproof(&board);
                        }
                    }
                }
            } else if let Some(rem_plies) = rem.plies().or(Some(EST_DEPTH)) {
                let depth_cap = EST_DEPTH.min(rem_plies);
                let mut est_ctl = self.ctl.sub_budget(EST_BUDGET);
                let est = bounded_estimate(
                    &board,
                    attacker,
                    rem,
                    depth_cap,
                    &mut est_ctl,
                    &mut self.path_keys,
                    self.bounds,
                    &mut self.hints,
                );
                self.est_nodes += est_ctl.nodes_used();
                self.ctl.absorb_child(&est_ctl);
                if let Some(reason) = self.ctl.stop_reason() {
                    self.aborted = true;
                    self.stop_reason = Some(reason);
                }
                pn = est.pn;
                dn = est.dn;
                if pn == 0 {
                    if let Some((plies, p)) = est.proof {
                        let plen = MateLen::from_plies(plies);
                        if plen <= rem {
                            state = NodeState::Terminal;
                            proven_len = plen;
                            leaf_proof = Some(BoundedLeafProof::Tree(p));
                        } else {
                            pn = 1;
                            dn = 1;
                        }
                    } else {
                        pn = 1;
                        dn = 1;
                    }
                } else if dn == 0 {
                    let depth_here = self.path_keys.len();
                    let deps: Vec<_> = est
                        .rep_deps
                        .into_iter()
                        .filter(|&(rd, _)| rd < depth_here)
                        .collect();
                    rep_deps = deps;
                    state = NodeState::Terminal;
                    disproven_len = rem;
                    if rep_deps.is_empty() && register {
                        self.bounds.record_disproof(&board, disproven_len);
                    }
                }
            }
        }

        self.nodes.push(BNode {
            board,
            key,
            rem,
            attacker,
            pn,
            dn,
            state,
            proven_len,
            disproven_len,
            rep_deps,
            leaf_proof,
        });
        if register {
            self.arena_index.insert((key, rem), idx);
        }
        idx
    }

    fn expand(&mut self, idx: usize) {
        let board = self.nodes[idx].board.clone();
        let attacker = self.nodes[idx].attacker;
        let rem = self.nodes[idx].rem;
        let key = self.nodes[idx].key;
        let mut moves = gen_moves(&board, attacker);
        if moves.is_empty() {
            if !attacker && in_check(&board, board.turn) {
                self.nodes[idx].pn = 0;
                self.nodes[idx].dn = INF;
                self.nodes[idx].proven_len = MateLen::ZERO;
                self.nodes[idx].leaf_proof = Some(BoundedLeafProof::Mated);
            } else {
                self.nodes[idx].pn = INF;
                self.nodes[idx].dn = 0;
                self.nodes[idx].disproven_len = MateLen::UNBOUNDED;
                self.bounds.record_unbounded_disproof(&board);
            }
            self.nodes[idx].state = NodeState::Terminal;
            return;
        }
        if attacker && self.use_proof_guidance {
            if let Some(ip) = self.bounds.proofs.get(&key) {
                if let Some(hint_mv) = ip.attack_move {
                    if let Some(pos) = moves.iter().position(|&m| m == hint_mv) {
                        if pos != 0 {
                            moves.swap(0, pos);
                        }
                    }
                }
            }
        }
        // Extra safety: non-mated defender with <= 1 ply left cannot mate.
        if !attacker && rem <= MateLen::from_plies(1) {
            self.nodes[idx].pn = INF;
            self.nodes[idx].dn = 0;
            self.nodes[idx].disproven_len = rem;
            self.nodes[idx].state = NodeState::Terminal;
            self.bounds.record_disproof(&board, rem);
            return;
        }

        let first_n = moves.len().min(BATCH);
        let mut children = Vec::with_capacity(first_n);
        for &mv in &moves[..first_n] {
            let c = self.get_or_make_child(idx, mv);
            children.push((mv, c));
        }
        self.nodes[idx].state = NodeState::Expanded { moves, children };
    }

    fn create_batch(&mut self, idx: usize) {
        let (start, end, batch) = match &self.nodes[idx].state {
            NodeState::Expanded { moves, children } => {
                let s = children.len();
                let e = moves.len().min(s + BATCH);
                (s, e, moves[s..e].to_vec())
            }
            _ => return,
        };
        if start >= end {
            return;
        }
        let mut added = Vec::with_capacity(batch.len());
        for mv in batch {
            let c = self.get_or_make_child(idx, mv);
            added.push((mv, c));
        }
        if let NodeState::Expanded { children, .. } = &mut self.nodes[idx].state {
            children.extend(added);
        }
    }

    fn search(&mut self, idx: usize, thpn: u32, thdn: u32) {
        self.visits += 1;
        if !self.check_budget() {
            return;
        }
        if self.nodes[idx].state == NodeState::Terminal
            || self.nodes[idx].pn == 0
            || (self.nodes[idx].dn == 0 && self.rep_deps_match_path(&self.nodes[idx].rep_deps))
        {
            return;
        }
        let key = self.nodes[idx].key;
        self.path_keys.push(key);
        self.on_path.insert(idx);
        self.search_inner(idx, thpn, thdn);
        self.on_path.remove(&idx);
        self.path_keys.pop();
    }

    fn search_inner(&mut self, idx: usize, thpn: u32, thdn: u32) {
        let attacker = self.nodes[idx].attacker;
        let rem = self.nodes[idx].rem;
        let my_depth = self.path_keys.len() - 1;

        loop {
            if !self.check_budget() {
                return;
            }
            if self.nodes[idx].state == NodeState::Unexpanded {
                self.expand(idx);
                if self.nodes[idx].state == NodeState::Terminal {
                    return;
                }
            }

            // Verify any cached/shared dn==0 children that depended on repetition
            // ancestors still match the active path.
            let mut repaired = false;
            if let NodeState::Expanded { children, .. } = &self.nodes[idx].state {
                let snapshot: Vec<(usize, Move, usize)> = children
                    .iter()
                    .enumerate()
                    .map(|(i, &(m, c))| (i, m, c))
                    .collect();
                for (slot, mv, c) in snapshot {
                    if self.nodes[c].dn == 0
                        && !self.nodes[c].rep_deps.is_empty()
                        && !self.rep_deps_match_path(&self.nodes[c].rep_deps)
                    {
                        let child_board = self.nodes[idx].board.apply(mv);
                        let rem_c = rem.sub_plies(1);
                        self.ghi_repairs += 1;
                        let fresh = self.create_node(child_board, !attacker, rem_c, false);
                        if let NodeState::Expanded { children, .. } = &mut self.nodes[idx].state {
                            children[slot].1 = fresh;
                        }
                        repaired = true;
                        break;
                    }
                }
            }
            if repaired {
                continue;
            }

            let (total_moves, children) = match &self.nodes[idx].state {
                NodeState::Expanded { moves, children } => (moves.len(), children.clone()),
                NodeState::Terminal => return,
                NodeState::Unexpanded => unreachable!(),
            };
            let pending = total_moves - children.len();

            // Treat any child whose key already appears on the active path as a
            // virtual repetition leaf (pn = INF, dn = 0, finite disproof = rem - 1)
            // without mutating shared arena entries.
            let (mut pn_n, mut dn_n) = if attacker {
                let mut min_pn = INF;
                let mut sum_dn = 0u32;
                for &(_, c) in &children {
                    if self.path_keys.contains(&self.nodes[c].key) {
                        min_pn = min_pn.min(INF);
                        sum_dn = sat_add(sum_dn, 0);
                    } else {
                        min_pn = min_pn.min(self.nodes[c].pn);
                        sum_dn = sat_add(sum_dn, self.nodes[c].dn);
                    }
                }
                for _ in 0..pending {
                    min_pn = min_pn.min(1);
                    sum_dn = sat_add(sum_dn, 1);
                }
                (min_pn, sum_dn)
            } else {
                let mut sum_pn = 0u32;
                let mut min_dn = INF;
                for &(_, c) in &children {
                    if self.path_keys.contains(&self.nodes[c].key) {
                        sum_pn = INF;
                        min_dn = 0;
                    } else {
                        sum_pn = sat_add(sum_pn, self.nodes[c].pn);
                        min_dn = min_dn.min(self.nodes[c].dn);
                    }
                }
                for _ in 0..pending {
                    sum_pn = sat_add(sum_pn, 1);
                    min_dn = min_dn.min(1);
                }
                (sum_pn, min_dn)
            };

            // If every generated child on an OR node failed with dn == 0 while
            // pending == 0, aggregate rep_deps + bounded disproven_len.
            if pn_n == 0 {
                let plen = if attacker {
                    children
                        .iter()
                        .filter(|&&(_, c)| {
                            self.nodes[c].pn == 0 && !self.path_keys.contains(&self.nodes[c].key)
                        })
                        .map(|&(_, c)| self.nodes[c].proven_len.add_plies(1))
                        .min()
                        .unwrap_or(rem)
                } else {
                    children
                        .iter()
                        .map(|&(_, c)| self.nodes[c].proven_len.add_plies(1))
                        .max()
                        .unwrap_or(rem)
                };
                self.nodes[idx].pn = 0;
                self.nodes[idx].dn = INF;
                self.nodes[idx].proven_len = plen;
                self.nodes[idx].rep_deps.clear();
                self.bounds.record_proven(self.nodes[idx].key, plen, None);
                return;
            }
            if dn_n == 0 {
                let mut deps: Vec<(usize, ExactBoardKey)> = Vec::new();
                let mut all_unbounded = true;
                let mut best_dlen = if attacker {
                    MateLen::UNBOUNDED
                } else {
                    MateLen::MINUS_1
                };
                if attacker {
                    for &(_, c) in &children {
                        if let Some(rd) =
                            self.path_keys.iter().position(|&k| k == self.nodes[c].key)
                        {
                            all_unbounded = false;
                            if rem < best_dlen {
                                best_dlen = rem;
                            }
                            if rd < my_depth {
                                let d = (rd, self.nodes[c].key);
                                if !deps.contains(&d) {
                                    deps.push(d);
                                }
                            }
                            continue;
                        }
                        for &d in &self.nodes[c].rep_deps {
                            if d.0 < my_depth && !deps.contains(&d) {
                                deps.push(d);
                            }
                        }
                        if !self.nodes[c].disproven_len.is_unbounded() {
                            all_unbounded = false;
                            let cand = self.nodes[c].disproven_len.add_plies(1);
                            if cand < best_dlen {
                                best_dlen = cand;
                            }
                        }
                    }
                } else {
                    // Pick a disproven (or on-path cycle) child; prefer one without rep_deps.
                    let chosen = children
                        .iter()
                        .filter_map(|&(_, c)| {
                            let cyc = self.path_keys.iter().position(|&k| k == self.nodes[c].key);
                            if cyc.is_none() && self.nodes[c].dn != 0 {
                                return None;
                            }
                            let has_deps = if let Some(rd) = cyc {
                                rd < my_depth
                            } else {
                                !self.nodes[c].rep_deps.is_empty()
                            };
                            let unbounded =
                                cyc.is_none() && self.nodes[c].disproven_len.is_unbounded();
                            Some((has_deps, !unbounded, c, cyc))
                        })
                        .min_by_key(|&(has_deps, not_unbounded, _, _)| (has_deps, not_unbounded));
                    if let Some((_, _, c, cyc)) = chosen {
                        if let Some(rd) = cyc {
                            all_unbounded = false;
                            best_dlen = rem;
                            if rd < my_depth {
                                deps.push((rd, self.nodes[c].key));
                            }
                        } else {
                            for &d in &self.nodes[c].rep_deps {
                                if d.0 < my_depth && !deps.contains(&d) {
                                    deps.push(d);
                                }
                            }
                            if !self.nodes[c].disproven_len.is_unbounded() {
                                all_unbounded = false;
                                best_dlen = self.nodes[c].disproven_len.add_plies(1);
                            }
                        }
                    }
                }
                let final_dlen = if all_unbounded {
                    MateLen::UNBOUNDED
                } else {
                    best_dlen.max(rem)
                };
                self.nodes[idx].pn = INF;
                self.nodes[idx].dn = 0;
                self.nodes[idx].disproven_len = final_dlen;
                self.nodes[idx].rep_deps = deps;
                if self.nodes[idx].rep_deps.is_empty() {
                    let b = self.nodes[idx].board.clone();
                    self.bounds.record_disproof(&b, final_dlen);
                }
                return;
            }

            self.nodes[idx].pn = pn_n;
            self.nodes[idx].dn = dn_n;

            if pn_n >= thpn || dn_n >= thdn {
                return;
            }

            let key_val = |s: &Self, c: usize| {
                if s.path_keys.contains(&s.nodes[c].key) {
                    if attacker {
                        INF
                    } else {
                        0
                    }
                } else if attacker {
                    s.nodes[c].pn
                } else {
                    s.nodes[c].dn
                }
            };
            let mut best = usize::MAX;
            let mut best_key = INF;
            for &(_, c) in &children {
                if self.nodes[c].state == NodeState::Terminal
                    || self.nodes[c].pn == 0
                    || self.nodes[c].dn == 0
                    || self.on_path.contains(&c)
                    || self.path_keys.contains(&self.nodes[c].key)
                {
                    continue;
                }
                let k = key_val(self, c);
                if k < best_key {
                    best_key = k;
                    best = c;
                }
            }
            if pending > 0 && (best == usize::MAX || best_key > 1) {
                self.create_batch(idx);
                continue;
            }
            if best == usize::MAX {
                return;
            }
            let mut second_val = if pending > 0 { 1 } else { INF };
            for &(_, c) in &children {
                if c == best {
                    continue;
                }
                let k = key_val(self, c);
                if k < second_val {
                    second_val = k;
                }
            }
            let (bpn, bdn) = (self.nodes[best].pn, self.nodes[best].dn);
            let (thpn_c, thdn_c) = if attacker {
                (
                    thpn.min(second_val.saturating_add(1).min(INF)),
                    thdn.saturating_sub(dn_n).saturating_add(bdn).min(INF),
                )
            } else {
                (
                    thpn.saturating_sub(pn_n).saturating_add(bpn).min(INF),
                    thdn.min(second_val.saturating_add(1).min(INF)),
                )
            };
            if bpn >= thpn_c || bdn >= thdn_c {
                // Local stall (rare under virtual=1): refresh thresholds once by
                // re-reading or returning.
                pn_n = self.nodes[idx].pn;
                dn_n = self.nodes[idx].dn;
                if pn_n >= thpn || dn_n >= thdn {
                    return;
                }
                return;
            }
            self.search(best, thpn_c, thdn_c);
            if self.aborted {
                return;
            }
        }
    }

    fn extract_proof_dag(&self, ctl: &mut Control) -> Result<Option<ProofDag>, StopReason> {
        struct ExtractCtx<'e, 'c> {
            out: &'e mut ProofDag,
            arena_cache: &'e mut HashMap<usize, ProofId>,
            subdag_maps: &'e mut HashMap<usize, HashMap<ProofId, ProofId>>,
            visiting: &'e mut HashSet<usize>,
            ctl: &'e mut Control<'c>,
        }

        fn rec(
            solver: &BoundedDfpn<'_, '_>,
            idx: usize,
            depth: usize,
            ctx: &mut ExtractCtx<'_, '_>,
        ) -> Result<Option<ProofId>, StopReason> {
            ctx.ctl.step()?;
            if depth > 400 {
                return Ok(None);
            }
            if let Some(&pid) = ctx.arena_cache.get(&idx) {
                return Ok(Some(pid));
            }
            let node = &solver.nodes[idx];
            if node.pn != 0 {
                return Ok(None);
            }
            if !ctx.visiting.insert(idx) {
                return Ok(None);
            }
            let res = match &node.state {
                NodeState::Terminal | NodeState::Unexpanded => {
                    if !node.attacker && is_mated(&node.board) {
                        Ok(Some(ProofDag::MATED_ID))
                    } else {
                        match &node.leaf_proof {
                            Some(BoundedLeafProof::Mated) => Ok(Some(ProofDag::MATED_ID)),
                            Some(BoundedLeafProof::OnePly(mv)) => {
                                Ok(Some(ctx.out.add_attack(*mv, ProofDag::MATED_ID)))
                            }
                            Some(BoundedLeafProof::Tree(p)) => Ok(Some(intern_tree(ctx.out, p))),
                            Some(BoundedLeafProof::SubDag(src, src_id)) => {
                                let map = ctx
                                    .subdag_maps
                                    .entry(Arc::as_ptr(src) as usize)
                                    .or_default();
                                let mut lv = HashSet::new();
                                copy_subdag_into(src, *src_id, ctx.out, map, &mut lv, ctx.ctl)
                            }
                            None => Ok(None),
                        }
                    }
                }
                NodeState::Expanded { moves, children } => {
                    if !node.attacker && moves.is_empty() && is_mated(&node.board) {
                        Ok(Some(ProofDag::MATED_ID))
                    } else if !node.attacker && children.len() != moves.len() {
                        Ok(None)
                    } else if node.attacker {
                        // Pick proven child with smallest proven_len first.
                        let mut cands: Vec<(MateLen, Move, usize)> = children
                            .iter()
                            .filter(|&&(_, c)| solver.nodes[c].pn == 0)
                            .map(|&(mv, c)| (solver.nodes[c].proven_len, mv, c))
                            .collect();
                        cands.sort_by_key(|&(len, _, _)| len);
                        let mut found = None;
                        for (_, mv, c) in cands {
                            if let Some(sub) = rec(solver, c, depth + 1, ctx)? {
                                found = Some(ctx.out.add_attack(mv, sub));
                                break;
                            }
                        }
                        Ok(found)
                    } else {
                        let mut replies = Vec::with_capacity(children.len());
                        let mut ok = true;
                        for &(mv, c) in children {
                            if solver.nodes[c].pn != 0 {
                                ok = false;
                                break;
                            }
                            match rec(solver, c, depth + 1, ctx)? {
                                Some(sub) => replies.push((mv, sub)),
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            Ok(Some(ctx.out.add_defend(replies)))
                        } else {
                            Ok(None)
                        }
                    }
                }
            };
            ctx.visiting.remove(&idx);
            if let Ok(Some(pid)) = res {
                ctx.arena_cache.insert(idx, pid);
            }
            res
        }

        fn intern_tree(out: &mut ProofDag, p: &Proof) -> ProofId {
            match p {
                Proof::Mated => ProofDag::MATED_ID,
                Proof::Attack { mv, child } => {
                    let cid = intern_tree(out, child);
                    out.add_attack(*mv, cid)
                }
                Proof::Defend { replies } => {
                    let out_replies = replies
                        .iter()
                        .map(|(mv, sub)| (*mv, intern_tree(out, sub)))
                        .collect();
                    out.add_defend(out_replies)
                }
            }
        }

        let mut out = ProofDag::new();
        let mut arena_cache = HashMap::new();
        let mut subdag_maps = HashMap::new();
        let mut visiting = HashSet::new();
        let root_opt = {
            let mut ctx = ExtractCtx {
                out: &mut out,
                arena_cache: &mut arena_cache,
                subdag_maps: &mut subdag_maps,
                visiting: &mut visiting,
                ctl,
            };
            rec(self, 0, 0, &mut ctx)?
        };
        match root_opt {
            Some(root_pid) => {
                out.set_root(root_pid);
                Ok(Some(out))
            }
            None => Ok(None),
        }
    }
}

/// Convenience wrapper creating a fresh [`SharedBounds`] with dominance enabled.
pub fn minimize_strict_mate_controlled(
    board: &Board,
    attacker: Color,
    initial_upper_bound: usize,
    initial_proof: Option<&Arc<ProofDag>>,
    policy: MinimizationPolicy,
    ctl: &mut Control,
) -> ShortestOutcome {
    let mut bounds = SharedBounds::new(attacker, true);
    minimize_strict_mate_with_bounds(
        board,
        attacker,
        initial_upper_bound,
        initial_proof,
        &mut bounds,
        policy,
        ctl,
    )
}

/// Top-down KomoringHeights-style 2-ply shortening using an explicit
/// [`SharedBounds`] table and caller [`Control`].
pub fn minimize_strict_mate_with_bounds(
    board: &Board,
    attacker: Color,
    initial_upper_bound: usize,
    initial_proof: Option<&Arc<ProofDag>>,
    bounds: &mut SharedBounds,
    policy: MinimizationPolicy,
    ctl: &mut Control,
) -> ShortestOutcome {
    let mut stats = ShortestStats::default();
    if board.turn != attacker || initial_upper_bound == 0 || bounds.attacker() != attacker {
        return ShortestOutcome::Incomplete {
            best_plies: initial_upper_bound,
            best_pv: None,
            best_proof: None,
            stop_reason: ctl.check_now().err(),
            stats,
        };
    }

    // Legacy exhaustive AND/OR fallback for ablation.
    if policy == MinimizationPolicy::LegacyAndOr {
        return run_legacy_andor_ablation(
            board,
            attacker,
            initial_upper_bound,
            initial_proof,
            ctl,
            stats,
        );
    }

    let mut norm_ub = if initial_upper_bound.is_multiple_of(2) {
        initial_upper_bound.saturating_sub(1).max(1)
    } else {
        initial_upper_bound
    };

    // Validate caller-supplied `initial_proof` strictly; never trust blindly.
    let mut best_proof: Option<Arc<ProofDag>> = None;
    let mut best_pv: Option<Vec<Move>> = None;
    let mut best_plies: usize = norm_ub;
    let use_guidance = policy == MinimizationPolicy::ProofDagGuided;

    if let Some(cand) = initial_proof {
        match check_proof_dag_for_controlled(board, cand, attacker, ctl) {
            Ok(true) => match verify_proof_dag_covering(board, cand, attacker, ctl) {
                Ok(Some(vp)) if vp.upper_bound <= norm_ub && vp.upper_bound >= 1 => {
                    best_plies = if vp.upper_bound.is_multiple_of(2) {
                        vp.upper_bound - 1
                    } else {
                        vp.upper_bound
                    };
                    best_pv = Some(vp.pv);
                    best_proof = Some(Arc::clone(cand));
                    if use_guidance {
                        if let Ok(Some(hints)) =
                            index_proof_dag_controlled(board, cand, attacker, ctl)
                        {
                            for (k, h) in hints {
                                bounds.record_proven(
                                    k,
                                    MateLen::from_plies(h.exact_plies),
                                    Some((Arc::clone(cand), h.proof_id, h.attack_move)),
                                );
                            }
                        }
                    }
                }
                Err(r) => {
                    stats.disproof_entries = bounds.disproof_entries();
                    stats.proof_entries = bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
                _ => {}
            },
            Err(r) => {
                stats.disproof_entries = bounds.disproof_entries();
                stats.proof_entries = bounds.proof_entries();
                return ShortestOutcome::Incomplete {
                    best_plies,
                    best_pv,
                    best_proof,
                    stop_reason: Some(r),
                    stats,
                };
            }
            Ok(false) => {}
        }
    }

    // If best_proof is ready and best_plies == 1, already exact minimal!
    if best_plies == 1 {
        if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
            if verify_pv_for(board, &pv, attacker) {
                stats.disproof_entries = bounds.disproof_entries();
                stats.proof_entries = bounds.proof_entries();
                return ShortestOutcome::ExactMinimal {
                    strict_plies: 1,
                    pv,
                    proof_dag,
                    stats,
                };
            }
        }
    }

    // Main KH loop: first obtain a verified proof at `norm_ub` if none was
    // valid on entry, then repeatedly probe `best_plies - 2`.
    let mut need_initial_verify = best_proof.is_none();
    loop {
        if let Err(r) = ctl.check_now() {
            stats.disproof_entries = bounds.disproof_entries();
            stats.proof_entries = bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: Some(r),
                stats,
            };
        }
        let target_plies = if need_initial_verify {
            norm_ub
        } else {
            if best_plies <= 1 {
                if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
                    stats.disproof_entries = bounds.disproof_entries();
                    stats.proof_entries = bounds.proof_entries();
                    return ShortestOutcome::ExactMinimal {
                        strict_plies: best_plies,
                        pv,
                        proof_dag,
                        stats,
                    };
                }
                norm_ub = 1;
                need_initial_verify = true;
                1
            } else {
                best_plies - 2
            }
        };

        let rem = MateLen::from_plies(target_plies);
        stats.iterations += 1;

        let mut solver = BoundedDfpn::new(board, true, rem, bounds, use_guidance, ctl);
        // Re-allow learned proof reuse inside `KhBoundedDfpn` for subproofs
        // produced during shortening (only initial_proof indexing was skipped in KH).
        let (
            pn,
            dn,
            stop_reason,
            root_reps,
            visits,
            nodes_len,
            est_n,
            p_hits,
            d_hits,
            g_aborts,
            g_repairs,
        ) = {
            if solver.nodes[0].state != NodeState::Terminal && !solver.aborted {
                solver.search(0, INF, INF);
            }
            (
                solver.nodes[0].pn,
                solver.nodes[0].dn,
                solver.stop_reason,
                solver.nodes[0].rep_deps.clone(),
                solver.visits,
                solver.nodes.len(),
                solver.est_nodes,
                solver.proof_reuse_hits,
                solver.disproof_reuse_hits,
                solver.ghi_aborts,
                solver.ghi_repairs,
            )
        };
        stats.bounded_visits += visits;
        stats.bounded_nodes = stats.bounded_nodes.max(nodes_len);
        stats.est_nodes += est_n;
        stats.proof_reuse_hits += p_hits;
        stats.disproof_reuse_hits += d_hits;
        stats.ghi_aborts += g_aborts;
        stats.ghi_repairs += g_repairs;

        if let Some(reason) = stop_reason {
            stats.disproof_entries = solver.bounds.disproof_entries();
            stats.proof_entries = solver.bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: Some(reason),
                stats,
            };
        }

        if pn == 0 {
            let mut ext_ctl = solver.ctl.sub_budget(1_000_000);
            let extracted = solver.extract_proof_dag(&mut ext_ctl);
            solver.ctl.absorb_child(&ext_ctl);
            let dag = match extracted {
                Ok(Some(d)) => Arc::new(d),
                Ok(None) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
                        stats,
                    };
                }
                Err(r) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
            };
            let checked = check_proof_dag_for_controlled(board, &dag, attacker, solver.ctl);
            let covered = match checked {
                Ok(true) => verify_proof_dag_covering(board, &dag, attacker, solver.ctl),
                Ok(false) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
                        stats,
                    };
                }
                Err(r) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
            };
            let vp = match covered {
                Ok(Some(v)) if v.upper_bound <= target_plies && v.upper_bound >= 1 => v,
                Err(r) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
                _ => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
                        stats,
                    };
                }
            };
            best_plies = if vp.upper_bound.is_multiple_of(2) {
                vp.upper_bound - 1
            } else {
                vp.upper_bound
            };
            best_pv = Some(vp.pv);
            best_proof = Some(Arc::clone(&dag));
            need_initial_verify = false;

            if let Ok(Some(hints)) = index_proof_dag_controlled(board, &dag, attacker, solver.ctl) {
                for (k, h) in hints {
                    solver.bounds.record_proven(
                        k,
                        MateLen::from_plies(h.exact_plies),
                        Some((Arc::clone(&dag), h.proof_id, h.attack_move)),
                    );
                }
            }
            if best_plies == 1 {
                if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
                    if verify_pv_for(board, &pv, attacker) {
                        stats.disproof_entries = solver.bounds.disproof_entries();
                        stats.proof_entries = solver.bounds.proof_entries();
                        return ShortestOutcome::ExactMinimal {
                            strict_plies: 1,
                            pv,
                            proof_dag,
                            stats,
                        };
                    }
                }
            }
        } else if dn == 0 {
            // Item 4 invariant: internal cycles anchored at `my_depth == 0` are
            // eliminated (`d.0 < 0` is always false) because a cycle back to the
            // root on attacker-escapes-to-cycle means all root-reachable repetitions
            // genuinely belong to the subproblem rooted at 0 (no external ancestor).
            // Cross-path pollution between sibling subtrees is prevented dynamically by
            // `rep_deps_match_path` unsharing/repair (`ghi_repairs`).
            debug_assert!(
                root_reps.is_empty(),
                "root rep_deps must be empty at my_depth == 0"
            );
            if !root_reps.is_empty() {
                stats.ghi_aborts += 1;
                stats.disproof_entries = solver.bounds.disproof_entries();
                stats.proof_entries = solver.bounds.proof_entries();
                return ShortestOutcome::Incomplete {
                    best_plies,
                    best_pv,
                    best_proof,
                    stop_reason: None,
                    stats,
                };
            }
            if need_initial_verify {
                // Disproven at `norm_ub` when no valid initial proof existed.
                stats.disproof_entries = solver.bounds.disproof_entries();
                stats.proof_entries = solver.bounds.proof_entries();
                return ShortestOutcome::Incomplete {
                    best_plies,
                    best_pv: None,
                    best_proof: None,
                    stop_reason: None,
                    stats,
                };
            }
            // Path-independently disproven at `best_plies - 2` while `best_proof`
            // is strictly verified at `best_plies` -> exact minimal!
            if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
                if verify_pv_for(board, &pv, attacker) {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::ExactMinimal {
                        strict_plies: best_plies,
                        pv,
                        proof_dag,
                        stats,
                    };
                }
            }
            stats.disproof_entries = solver.bounds.disproof_entries();
            stats.proof_entries = solver.bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: None,
                stats,
            };
        } else {
            stats.disproof_entries = solver.bounds.disproof_entries();
            stats.proof_entries = solver.bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: None,
                stats,
            };
        }
    }
}

fn run_legacy_andor_ablation(
    board: &Board,
    attacker: Color,
    initial_upper_bound: usize,
    initial_proof: Option<&Arc<ProofDag>>,
    ctl: &mut Control,
    mut stats: ShortestStats,
) -> ShortestOutcome {
    if board.turn != attacker || initial_upper_bound == 0 {
        return ShortestOutcome::Incomplete {
            best_plies: initial_upper_bound,
            best_pv: None,
            best_proof: None,
            stop_reason: ctl.check_now().err(),
            stats,
        };
    }
    let remaining_budget = ctl.remaining_budget().unwrap_or(100_000_000);
    let mut andor = crate::solver::Solver::new(remaining_budget);
    andor.set_exclude_mudaai(false);
    // Approximate deadline propagation via remaining check.
    let deadline_approx = ctl.check_now().err().map(|_| Instant::now());
    andor.set_cancellation(None, deadline_approx);
    stats.iterations = 1;
    let res = andor.solve(board, initial_upper_bound);
    match res {
        crate::solver::SolveResult::Mate { plies, pv, nodes } => {
            stats.bounded_visits = nodes;
            if let Some(proof_dag) = initial_proof {
                if check_proof_dag_for_controlled(board, proof_dag, attacker, ctl) == Ok(true)
                    && plies <= initial_upper_bound
                    && verify_pv_for(board, &pv, attacker)
                {
                    // Legacy solver confirmed minimal plies, keep initial_proof or rebuild.
                    return ShortestOutcome::ExactMinimal {
                        strict_plies: plies,
                        pv,
                        proof_dag: Arc::clone(proof_dag),
                        stats,
                    };
                }
            }
            ShortestOutcome::Incomplete {
                best_plies: plies,
                best_pv: Some(pv),
                best_proof: initial_proof.cloned(),
                stop_reason: None,
                stats,
            }
        }
        crate::solver::SolveResult::Unknown { nodes } => {
            stats.bounded_visits = nodes;
            ShortestOutcome::Incomplete {
                best_plies: initial_upper_bound,
                best_pv: None,
                best_proof: initial_proof.cloned(),
                stop_reason: Some(StopReason::NodeBudget),
                stats,
            }
        }
        crate::solver::SolveResult::NoMateWithinDepth { nodes } => {
            stats.bounded_visits = nodes;
            ShortestOutcome::Incomplete {
                best_plies: initial_upper_bound,
                best_pv: None,
                best_proof: initial_proof.cloned(),
                stop_reason: None,
                stats,
            }
        }
    }
}

/// Abstract AND/OR graph mirror of `BoundedDfpn` + `SharedBounds` + `rep_deps`
/// for massive differential verification against `crate::soundness` (Item 4).
pub mod graph_model {
    use super::{sat_add, MateLen, INF};
    use crate::oracle::{Graph, NodeKind};
    use std::collections::{HashMap, HashSet};

    /// Outcome of a depth-bounded search on a `Graph` under `graph_model`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum GraphVerdict {
        Proven(u32),
        DisprovenWithin { root_reps_empty: bool },
        Unknown,
    }

    /// Detailed result from `solve_graph_within`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct GraphOutcome {
        pub verdict: GraphVerdict,
        pub visits: u64,
        pub ghi_repairs: u64,
        pub ghi_aborts: u64,
        /// N1: reuses served by stored single-Req disproof certificates.
        pub cert_hits: u64,
        /// N1: certificates extracted, verified and stored by this call.
        pub certs_stored: usize,
        /// N1: detach events converted into verified certificate reuse
        /// instead of a detach + re-search.
        pub cert_conversions: u64,
        /// N1 v2: hits on certificates admitted during the same solve.
        pub intra_hits: u64,
        /// N1 v2: hits on certificates admitted by earlier solves.
        pub inter_hits: u64,
        /// N1 v2: derivation-walk nodes spent (generation cost).
        pub extract_nodes: u64,
        /// N1 v2: checker-walk nodes spent (verification cost).
        pub check_nodes: u64,
        /// N1 v2: find_cert lookups performed during this solve.
        pub find_calls: u64,
        /// N1 v2: certificate entries scanned by those lookups.
        pub find_scanned: u64,
    }

    /// N1 (minimal configuration): one extracted disproof derivation
    /// tree. See docs/research/muse/N1_DESIGN.md section 3.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum CertTree {
        /// Remaining horizon exhausted here ("no mate within 0 more plies").
        Bounded,
        /// The graph node has no children (unbounded disproof leaf).
        Empty,
        /// Repetition leaf: the repeated node's gid.
        Rep(usize),
        /// Dep-free bounds-table leaf carrying that table entry's dlen.
        Bound(MateLen),
        /// Leaf justified by a previously admitted stored certificate
        /// whose Req is contained in this cert's req plus walk ancestors.
        CertRef,
        /// Disproof at an Or node requires ALL children disproven.
        Or { gid: usize, children: Vec<(usize, CertTree)> },
        /// Disproof at an And node requires ONE deciding child.
        And { gid: usize, child: Box<(usize, CertTree)> },
    }

    impl CertTree {
        /// Memory proxy: number of stored words (nodes + payload).
        pub fn words(&self) -> usize {
            match self {
                CertTree::Bounded | CertTree::Empty | CertTree::CertRef => 1,
                CertTree::Rep(_) | CertTree::Bound(_) => 2,
                CertTree::Or { children, .. } => {
                    2 + children.iter().map(|(_, t)| 1 + t.words()).sum::<usize>()
                }
                CertTree::And { child, .. } => 2 + child.1.words(),
            }
        }
    }

    /// N1: a persistent, independently verified, history-conditioned
    /// disproof certificate with a SINGLE Req set (no antichain).
    /// Claim: "from `gid` the attacker cannot force mate within
    /// `horizon` plies, on any path whose ancestor gid set is a
    /// superset of `req`" (C11 theory T1; see N1_DESIGN.md).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct DisproofCert {
        pub gid: usize,
        pub horizon: MateLen,
        pub req: Vec<usize>,
        pub tree: CertTree,
        /// N1 v2 accounting: sequence number of the solve that
        /// admitted this certificate (intra- vs inter-search reuse).
        pub birth: u64,
    }

    impl DisproofCert {
        pub fn words(&self) -> usize {
            4 + self.req.len() + self.tree.words()
        }
    }

    /// N1 independent checker: walks a fixed derivation tree and
    /// verifies it against the graph and the dep-free bounds ranges.
    /// Shares no code with the solver's aggregation. `req` is the
    /// claimed external ancestor set; a repetition leaf is genuine
    /// iff its target is in `req` or among the walk's own ancestors.
    pub fn check_cert_tree(
        graph: &Graph,
        bounds: &GraphSharedBounds,
        tree: &CertTree,
        expected_gid: usize,
        horizon: MateLen,
        req: &[usize],
    ) -> bool {
        check_cert_tree_counted(graph, bounds, tree, expected_gid, horizon, req).0
    }

    /// N1 v2 accounting: as `check_cert_tree`, also returning the
    /// number of tree nodes the walk visited (verification cost).
    pub fn check_cert_tree_counted(
        graph: &Graph,
        bounds: &GraphSharedBounds,
        tree: &CertTree,
        expected_gid: usize,
        horizon: MateLen,
        req: &[usize],
    ) -> (bool, u64) {
        if expected_gid >= graph.kinds.len() || graph.mate_leaf[expected_gid] {
            // A mate_leaf is mate in 0 plies: no disproof certificate
            // can ever be genuine for it, whatever the tree shape.
            return (false, 0);
        }
        let req_set: HashSet<usize> = req.iter().copied().collect();
        let mut ancestors: Vec<usize> = Vec::new();
        let remaining: Option<i64> = if horizon.is_unbounded() {
            None
        } else {
            match horizon.plies() {
                Some(p) => Some(p as i64),
                None => return (false, 0), // MINUS_1 horizon certifies nothing
            }
        };
        let mut walked = 0u64;
        let ok = check_cert_rec(
            graph,
            bounds,
            tree,
            expected_gid,
            remaining,
            &req_set,
            &mut ancestors,
            &mut walked,
        );
        (ok, walked)
    }

    #[allow(clippy::too_many_arguments)]
    fn check_cert_rec(
        graph: &Graph,
        bounds: &GraphSharedBounds,
        tree: &CertTree,
        expected_gid: usize,
        remaining: Option<i64>,
        req_set: &HashSet<usize>,
        ancestors: &mut Vec<usize>,
        walked: &mut u64,
    ) -> bool {
        *walked += 1;
        match tree {
            CertTree::Bounded => {
                remaining == Some(0) && !graph.mate_leaf[expected_gid]
            }
            CertTree::Empty => {
                graph.children[expected_gid].is_empty() && !graph.mate_leaf[expected_gid]
            }
            CertTree::Rep(t) => {
                // Adversarial-review hardening (2026-12-02): a mate_leaf
                // can never be a disproof leaf, in any variant. The
                // extraction pipeline never emits this, but the checker
                // is the standalone soundness gate and must not rely on
                // that implicit invariant.
                *t == expected_gid
                    && !graph.mate_leaf[expected_gid]
                    && (req_set.contains(t) || ancestors.contains(t))
            }
            CertTree::CertRef => {
                // Justified by an already-admitted stored cert for this
                // gid whose horizon covers the remaining plies and whose
                // Req is contained in this cert's req plus walk ancestors.
                !graph.mate_leaf[expected_gid]
                    && bounds.certs.iter().any(|c| {
                    c.gid == expected_gid
                        && match remaining {
                            None => c.horizon.is_unbounded(),
                            Some(r) => {
                                c.horizon.is_unbounded()
                                    || c.horizon.plies().map(|p| p as i64).unwrap_or(-1) >= r
                            }
                        }
                        && c.req
                            .iter()
                            .all(|g| req_set.contains(g) || ancestors.contains(g))
                })
            }
            CertTree::Bound(_d) => {
                // Justified by the CURRENT dep-free bounds entry for
                // this gid (bounds only strengthen monotonically, so a
                // justification valid now stays valid).
                if graph.mate_leaf[expected_gid] {
                    return false;
                }
                let (dbound, _) = bounds.range(expected_gid);
                if dbound.is_unbounded() {
                    true
                } else {
                    match remaining {
                        None => false,
                        Some(r) => dbound.plies().map(|p| p as i64).unwrap_or(-1) >= r,
                    }
                }
            }
            CertTree::Or { gid, children } => {
                if *gid != expected_gid
                    || graph.kinds[*gid] != NodeKind::Or
                    || remaining == Some(0)
                {
                    return false;
                }
                let mut want: Vec<usize> = graph.children[*gid].clone();
                let mut got: Vec<usize> = children.iter().map(|(g, _)| *g).collect();
                want.sort_unstable();
                got.sort_unstable();
                if want != got {
                    return false;
                }
                ancestors.push(*gid);
                let child_rem = remaining.map(|r| r - 1);
                let ok = children.iter().all(|(cg, ct)| {
                    check_cert_rec(graph, bounds, ct, *cg, child_rem, req_set, ancestors, walked)
                });
                ancestors.pop();
                ok
            }
            CertTree::And { gid, child } => {
                if *gid != expected_gid
                    || graph.kinds[*gid] != NodeKind::And
                    || remaining == Some(0)
                {
                    return false;
                }
                if !graph.children[*gid].contains(&child.0) {
                    return false;
                }
                ancestors.push(*gid);
                let ok = check_cert_rec(
                    graph,
                    bounds,
                    &child.1,
                    child.0,
                    remaining.map(|r| r - 1),
                    req_set,
                    ancestors,
                    walked,
                );
                ancestors.pop();
                ok
            }
        }
    }

    /// Structural identity of a [`Graph`] used to bind a [`GraphSharedBounds`]
    /// instance against cross-graph proof/disproof cache contamination.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct GraphIdentity {
        kinds: Vec<NodeKind>,
        children: Vec<Vec<usize>>,
        mate_leaf: Vec<bool>,
    }

    impl GraphIdentity {
        fn from_graph(graph: &Graph) -> Self {
            Self {
                kinds: graph.kinds.clone(),
                children: graph.children.clone(),
                mate_leaf: graph.mate_leaf.clone(),
            }
        }

        fn matches(&self, graph: &Graph) -> bool {
            self.kinds == graph.kinds
                && self.children == graph.children
                && self.mate_leaf == graph.mate_leaf
        }
    }

    /// Persistent `(disproven_len, proven_len)` interval table bound to a single [`Graph`].
    #[derive(Debug, Clone)]
    pub struct GraphSharedBounds {
        identity: GraphIdentity,
        entries: HashMap<usize, (MateLen, MateLen)>,
        /// N1: verified single-Req disproof certificates (empty unless enabled).
        certs: Vec<DisproofCert>,
        certs_enabled: bool,
        /// N1 v2 accounting: number of solves run against this table.
        solve_seq: u64,
        /// N1 v2 accounting: find_cert call count (lookup cost).
        find_calls: std::cell::Cell<u64>,
        /// N1 v2 accounting: cert entries scanned by find_cert.
        find_scanned: std::cell::Cell<u64>,
    }

    impl GraphSharedBounds {
        /// Create a bounds table bound to `graph`.
        pub fn for_graph(graph: &Graph) -> Self {
            Self {
                identity: GraphIdentity::from_graph(graph),
                entries: HashMap::new(),
                certs: Vec::new(),
                certs_enabled: false,
                solve_seq: 0,
                find_calls: std::cell::Cell::new(0),
                find_scanned: std::cell::Cell::new(0),
            }
        }

        /// N1: enable or disable certificate extraction/storage/reuse.
        /// Default is disabled, which reproduces the baseline exactly.
        pub fn set_certs_enabled(&mut self, on: bool) {
            self.certs_enabled = on;
        }

        pub fn certs_enabled(&self) -> bool {
            self.certs_enabled
        }

        pub fn cert_len(&self) -> usize {
            self.certs.len()
        }

        /// N1: read-only view of the stored certificates (tests/audits).
        pub fn certs(&self) -> &[DisproofCert] {
            &self.certs
        }

        /// N1 memory proxy: total stored words of all certificates.
        pub fn cert_words(&self) -> usize {
            self.certs.iter().map(|c| c.words()).sum()
        }

        /// Find a stored cert for `gid` covering `rem` whose Req set is
        /// contained in `ancestors` (the current path's gid set).
        fn find_cert(
            &self,
            gid: usize,
            rem: MateLen,
            ancestors: &HashSet<usize>,
        ) -> Option<&DisproofCert> {
            self.find_calls.set(self.find_calls.get() + 1);
            let mut scanned = 0u64;
            let hit = self.certs.iter().find(|c| {
                scanned += 1;
                c.gid == gid
                    && rem <= c.horizon
                    && c.req.iter().all(|g| ancestors.contains(g))
            });
            self.find_scanned.set(self.find_scanned.get() + scanned);
            hit
        }

        /// Admit a verified cert. Keeps the store bounded: per gid a new
        /// cert replaces an old one when it is at least as strong
        /// (horizon no smaller, req no larger); otherwise both are kept
        /// up to a global cap (overflow drops the new cert).
        fn admit_cert(&mut self, cert: DisproofCert) {
            const MAX_CERTS: usize = 4096;
            for old in self.certs.iter_mut() {
                if old.gid == cert.gid
                    && cert.horizon >= old.horizon
                    && cert.req.len() <= old.req.len()
                    && cert.req.iter().all(|g| old.req.contains(g))
                {
                    *old = cert;
                    return;
                }
            }
            if self.certs.len() < MAX_CERTS {
                self.certs.push(cert);
            }
        }

        /// Returns true iff this table is bound to a graph structurally identical to `graph`.
        pub fn matches_graph(&self, graph: &Graph) -> bool {
            self.identity.matches(graph)
        }

        pub fn clear(&mut self) {
            self.entries.clear();
            self.certs.clear();
        }

        fn range(&self, gid: usize) -> (MateLen, MateLen) {
            self.entries
                .get(&gid)
                .copied()
                .unwrap_or((MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1))
        }

        fn record_disproof(&mut self, gid: usize, dlen: MateLen) {
            if dlen == MateLen::MINUS_1 {
                return;
            }
            let e = self
                .entries
                .entry(gid)
                .or_insert((MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1));
            if e.1 <= dlen {
                return;
            }
            if dlen > e.0 {
                e.0 = dlen;
            }
        }

        fn record_proven(&mut self, gid: usize, plen: MateLen) {
            if plen.is_unbounded() {
                return;
            }
            let e = self
                .entries
                .entry(gid)
                .or_insert((MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1));
            if plen <= e.0 {
                return;
            }
            if plen < e.1 {
                e.1 = plen;
            }
        }
    }

    struct GNode {
        gid: usize,
        rem: MateLen,
        pn: u32,
        dn: u32,
        expanded: bool,
        terminal: bool,
        children: Vec<usize>,
        proven_len: MateLen,
        disproven_len: MateLen,
        rep_deps: Vec<(usize, usize)>,
        /// N1: this node is a terminal justified by a stored certificate.
        cert_leaf: bool,
    }

    struct GraphBoundedDfpn<'a> {
        graph: &'a Graph,
        bounds: &'a mut GraphSharedBounds,
        nodes: Vec<GNode>,
        arena_index: HashMap<(usize, MateLen), usize>,
        on_path: HashSet<usize>,
        path_nodes: Vec<usize>,
        visits: u64,
        budget: u64,
        ghi_repairs: u64,
        aborted: bool,
        cert_hits: u64,
        /// N1: detach events converted to verified cert reuse.
        cert_conversions: u64,
        /// N1: conversion attempts (budget-capped per solve).
        cert_convert_attempts: u64,
        /// N1: gids that suffered a detach or conversion in this solve
        /// (demand set for certificate harvest).
        repaired_gids: HashSet<usize>,
        /// N1 v2 accounting: this solve's sequence number in the table.
        solve_seq: u64,
        /// N1 v2 accounting: hits on certs born in THIS solve.
        intra_hits: u64,
        /// N1 v2 accounting: hits on certs born in EARLIER solves.
        inter_hits: u64,
        /// N1 v2 accounting: derivation-walk nodes (generation cost).
        extract_nodes: u64,
        /// N1 v2 accounting: checker-walk nodes (verification cost).
        check_nodes: u64,
    }

    impl<'a> GraphBoundedDfpn<'a> {
        fn new(
            graph: &'a Graph,
            root: usize,
            rem: MateLen,
            bounds: &'a mut GraphSharedBounds,
            budget: u64,
        ) -> Self {
            let solve_seq = bounds.solve_seq;
            let mut s = Self {
                graph,
                bounds,
                nodes: Vec::new(),
                arena_index: HashMap::new(),
                on_path: HashSet::new(),
                path_nodes: Vec::new(),
                visits: 0,
                budget,
                ghi_repairs: 0,
                aborted: false,
                cert_hits: 0,
                cert_conversions: 0,
                cert_convert_attempts: 0,
                repaired_gids: HashSet::new(),
                solve_seq,
                intra_hits: 0,
                inter_hits: 0,
                extract_nodes: 0,
                check_nodes: 0,
            };
            let r = s.create_node(root, rem, true);
            debug_assert_eq!(r, 0);
            s
        }

        fn rep_deps_match_path(&self, deps: &[(usize, usize)]) -> bool {
            deps.iter()
                .all(|(rd, gid)| self.path_nodes.get(*rd) == Some(gid))
        }

        fn get_or_make_child(&mut self, parent_idx: usize, target_gid: usize) -> usize {
            let rem = self.nodes[parent_idx].rem.sub_plies(1);
            if let Some(rd) = self.path_nodes.iter().position(|&g| g == target_gid) {
                let idx = self.nodes.len();
                self.nodes.push(GNode {
                    gid: target_gid,
                    rem,
                    pn: INF,
                    dn: 0,
                    expanded: true,
                    terminal: true,
                    children: Vec::new(),
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: rem,
                    rep_deps: vec![(rd, target_gid)],
                    cert_leaf: false,
                });
                return idx;
            }
            if let Some(&existing) = self.arena_index.get(&(target_gid, rem)) {
                let valid =
                    if self.nodes[existing].dn == 0 && !self.nodes[existing].rep_deps.is_empty() {
                        self.rep_deps_match_path(&self.nodes[existing].rep_deps)
                    } else {
                        true
                    };
                if valid {
                    return existing;
                }
                self.repaired_gids.insert(target_gid);
                if self.bounds.certs_enabled() {
                    let path = self.path_nodes.clone();
                    if let Some(n) = self.try_convert(existing, &path) {
                        return n;
                    }
                }
                self.ghi_repairs += 1;
                return self.create_node(target_gid, rem, false);
            }
            self.create_node(target_gid, rem, true)
        }

        fn create_node(&mut self, gid: usize, rem: MateLen, register: bool) -> usize {
            let idx = self.nodes.len();
            let (mut pn, mut dn, mut terminal, mut proven_len, mut disproven_len) = (
                1u32,
                1u32,
                false,
                MateLen::UNBOUNDED_PLUS_1,
                MateLen::MINUS_1,
            );
            let mut cert_deps: Vec<(usize, usize)> = Vec::new();
            let mut is_cert_leaf = false;
            if self.graph.mate_leaf[gid] {
                pn = 0;
                dn = INF;
                terminal = true;
                proven_len = MateLen::ZERO;
            } else if rem <= MateLen::ZERO {
                pn = INF;
                dn = 0;
                terminal = true;
                disproven_len = MateLen::ZERO;
            } else {
                let (dbound, pbound) = self.bounds.range(gid);
                if pbound <= rem {
                    pn = 0;
                    dn = INF;
                    terminal = true;
                    proven_len = pbound;
                } else if rem <= dbound {
                    pn = INF;
                    dn = 0;
                    terminal = true;
                    disproven_len = dbound;
                } else if self.bounds.certs_enabled() {
                    // N1: reuse a stored single-Req disproof certificate
                    // when its Req set is contained in the current path.
                    let ancestors: HashSet<usize> = self.path_nodes.iter().copied().collect();
                    if let Some(cert) = self.bounds.find_cert(gid, rem, &ancestors) {
                        pn = INF;
                        dn = 0;
                        terminal = true;
                        disproven_len = cert.horizon;
                        cert_deps = cert
                            .req
                            .iter()
                            .filter_map(|g| {
                                self.path_nodes
                                    .iter()
                                    .position(|p| p == g)
                                    .map(|rd| (rd, *g))
                            })
                            .collect();
                        is_cert_leaf = true;
                        self.cert_hits += 1;
                        if cert.birth == self.solve_seq {
                            self.intra_hits += 1;
                        } else {
                            self.inter_hits += 1;
                        }
                    }
                }
            }
            self.nodes.push(GNode {
                gid,
                rem,
                pn,
                dn,
                expanded: terminal,
                terminal,
                children: Vec::new(),
                proven_len,
                disproven_len,
                rep_deps: cert_deps,
                cert_leaf: is_cert_leaf,
            });
            if register {
                self.arena_index.insert((gid, rem), idx);
            }
            idx
        }

        /// N1 (amendment 6b): at a detach point, try to convert the
        /// shared disproof node `existing` into a verified certificate
        /// reuse under the CURRENT path. Succeeds only if the node's
        /// Req set (its dep gids) is contained in the current path's
        /// gid set (T1 inclusion) AND the walk-extracted derivation
        /// passes the independent checker. On success, returns a fresh
        /// terminal cert node whose rep_deps are rebuilt in current
        /// path coordinates; the shared node is never mutated. On any
        /// failure returns None and the caller performs the baseline
        /// detach + re-search.
        fn try_convert(&mut self, existing: usize, path_nodes: &[usize]) -> Option<usize> {
            if self.cert_convert_attempts >= 4096 {
                return None;
            }
            self.cert_convert_attempts += 1;
            let node = &self.nodes[existing];
            let gid = node.gid;
            let rem = node.rem;
            let disproven_len = node.disproven_len;
            let mut req: Vec<usize> = node.rep_deps.iter().map(|d| d.1).collect();
            req.sort_unstable();
            req.dedup();
            if req.is_empty() {
                return None;
            }
            if !req.iter().all(|g| path_nodes.contains(g)) {
                return None;
            }
            let req_set: HashSet<usize> = req.iter().copied().collect();
            let mut path: Vec<usize> = Vec::new();
            let mut budget = 4096usize;
            let tree = self.extract_cert_tree(existing, &req_set, &mut path, &mut budget);
            self.extract_nodes += (4096 - budget) as u64;
            let tree = tree?;
            let (ok, walked) =
                check_cert_tree_counted(self.graph, self.bounds, &tree, gid, rem, &req);
            self.check_nodes += walked;
            if !ok {
                return None;
            }
            let mut deps: Vec<(usize, usize)> = req
                .iter()
                .map(|g| (path_nodes.iter().position(|p| p == g).unwrap(), *g))
                .collect();
            deps.sort_unstable();
            let idx_new = self.nodes.len();
            self.nodes.push(GNode {
                gid,
                rem,
                pn: INF,
                dn: 0,
                expanded: true,
                terminal: true,
                children: Vec::new(),
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len,
                rep_deps: deps,
                cert_leaf: true,
            });
            self.bounds.admit_cert(DisproofCert {
                gid,
                horizon: rem,
                req,
                tree,
                birth: self.solve_seq,
            });
            self.cert_conversions += 1;
            Some(idx_new)
        }

        /// N1: walk-extract the fixed disproof derivation of arena node
        /// `idx` as a CertTree. `path` holds the gids of the derivation
        /// ancestors of `idx` (not including `idx` itself); `req_set`
        /// holds the cert root's external ancestor set. Returns None if
        /// the derivation cannot be extracted faithfully (fail-safe:
        /// the cert is simply not stored).
        fn extract_cert_tree(
            &self,
            idx: usize,
            req_set: &HashSet<usize>,
            path: &mut Vec<usize>,
            budget: &mut usize,
        ) -> Option<CertTree> {
            if *budget == 0 {
                return None;
            }
            *budget -= 1;
            let node = &self.nodes[idx];
            let gid = node.gid;
            if node.cert_leaf {
                return Some(CertTree::CertRef);
            }
            if node.terminal {
                if node.pn == 0 {
                    return None; // proof side: not a disproof leaf
                }
                if node.rem <= MateLen::ZERO {
                    return Some(CertTree::Bounded);
                }
                if node.children.is_empty() && node.expanded && node.rep_deps.is_empty() {
                    if self.graph.children[gid].is_empty() {
                        return Some(CertTree::Empty);
                    }
                    // Terminal justified by the dep-free bounds table
                    // (its recorded dlen may be UNBOUNDED for a node
                    // whose children are themselves all disproven).
                    return Some(CertTree::Bound(node.disproven_len));
                }
                return None;
            }
            // Internal node: follow deciding children.
            let is_or = self.graph.kinds[gid] == NodeKind::Or;
            path.push(gid);
            let result = if is_or {
                let mut out = Vec::with_capacity(node.children.len());
                let mut ok = true;
                for &c in &node.children {
                    let cg = self.nodes[c].gid;
                    if path.contains(&cg) || req_set.contains(&cg) {
                        out.push((cg, CertTree::Rep(cg)));
                    } else if self.nodes[c].dn == 0 {
                        match self.extract_cert_tree(c, req_set, path, budget) {
                            Some(t) => out.push((cg, t)),
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    Some(CertTree::Or { gid, children: out })
                } else {
                    None
                }
            } else {
                let mut found = None;
                for &c in &node.children {
                    let cg = self.nodes[c].gid;
                    if path.contains(&cg) || req_set.contains(&cg) {
                        found = Some(CertTree::And {
                            gid,
                            child: Box::new((cg, CertTree::Rep(cg))),
                        });
                        break;
                    }
                    if self.nodes[c].dn == 0 {
                        if let Some(t) = self.extract_cert_tree(c, req_set, path, budget) {
                            found = Some(CertTree::And {
                                gid,
                                child: Box::new((cg, t)),
                            });
                            break;
                        }
                    }
                }
                found
            };
            path.pop();
            result
        }

        /// N1: extract + verify certs for all finalized history-dependent
        /// disproofs in the arena. Verified certs are returned; the
        /// caller admits them into the bounds table after this solver
        /// is dropped.
        fn harvest_certs(&self) -> (Vec<DisproofCert>, u64, u64) {
            let mut out = Vec::new();
            let (mut extract_nodes, mut check_nodes) = (0u64, 0u64);
            for idx in 0..self.nodes.len() {
                let node = &self.nodes[idx];
                if node.dn != 0 || node.rep_deps.is_empty() || node.terminal || !node.expanded {
                    continue;
                }
                // Demand-driven admission (amendment 6b): only gids
                // that suffered a detach or conversion in this solve.
                if !self.repaired_gids.contains(&node.gid) {
                    continue;
                }
                let mut req: Vec<usize> = node.rep_deps.iter().map(|d| d.1).collect();
                req.sort_unstable();
                req.dedup();
                let req_set: HashSet<usize> = req.iter().copied().collect();
                let mut path: Vec<usize> = Vec::new();
                let mut budget = 4096usize;
                let tree = self.extract_cert_tree(idx, &req_set, &mut path, &mut budget);
                extract_nodes += (4096 - budget) as u64;
                let tree = match tree {
                    Some(t) => t,
                    None => continue,
                };
                // Horizon promotion only for leaf-pure unbounded derivations.
                fn leaf_pure_unbounded(t: &CertTree) -> bool {
                    match t {
                        CertTree::Empty | CertTree::Rep(_) => true,
                        CertTree::Or { children, .. } => {
                            children.iter().all(|(_, c)| leaf_pure_unbounded(c))
                        }
                        CertTree::And { child, .. } => leaf_pure_unbounded(&child.1),
                        _ => false,
                    }
                }
                let horizon = if node.disproven_len.is_unbounded() && leaf_pure_unbounded(&tree) {
                    MateLen::UNBOUNDED
                } else {
                    node.rem
                };
                let (ok, walked) =
                    check_cert_tree_counted(self.graph, self.bounds, &tree, node.gid, horizon, &req);
                check_nodes += walked;
                if ok {
                    out.push(DisproofCert {
                        gid: node.gid,
                        horizon,
                        req,
                        tree,
                        birth: self.solve_seq,
                    });
                }
            }
            (out, extract_nodes, check_nodes)
        }

        fn expand(&mut self, idx: usize) {
            let gid = self.nodes[idx].gid;
            let raw_children = self.graph.children[gid].clone();
            if raw_children.is_empty() {
                // Both an empty OR node and a non-mate_leaf empty AND node have no
                // path to `mate_leaf` at any horizon -> unbounded disproof.
                self.nodes[idx].pn = INF;
                self.nodes[idx].dn = 0;
                self.nodes[idx].disproven_len = MateLen::UNBOUNDED;
                self.nodes[idx].expanded = true;
                self.nodes[idx].terminal = true;
                self.bounds.record_disproof(gid, MateLen::UNBOUNDED);
                return;
            }
            let mut cs = Vec::with_capacity(raw_children.len());
            for child_gid in raw_children {
                cs.push(self.get_or_make_child(idx, child_gid));
            }
            self.nodes[idx].children = cs;
            self.nodes[idx].expanded = true;
        }

        fn search(&mut self, idx: usize, thpn: u32, thdn: u32) {
            self.visits += 1;
            if self.visits > self.budget {
                self.aborted = true;
                return;
            }
            if self.nodes[idx].terminal
                || self.nodes[idx].pn == 0
                || (self.nodes[idx].dn == 0 && self.rep_deps_match_path(&self.nodes[idx].rep_deps))
            {
                return;
            }
            let gid = self.nodes[idx].gid;
            self.path_nodes.push(gid);
            self.on_path.insert(idx);
            self.search_inner(idx, thpn, thdn);
            self.on_path.remove(&idx);
            self.path_nodes.pop();
        }

        fn search_inner(&mut self, idx: usize, thpn: u32, thdn: u32) {
            let gid = self.nodes[idx].gid;
            let is_or = self.graph.kinds[gid] == NodeKind::Or;
            let rem = self.nodes[idx].rem;
            let my_depth = self.path_nodes.len() - 1;

            loop {
                if self.aborted {
                    return;
                }
                if !self.nodes[idx].expanded {
                    self.expand(idx);
                    if self.nodes[idx].terminal {
                        return;
                    }
                }

                // Repair any cached/shared dn == 0 children whose repetition
                // ancestors no longer match the active stack.
                let mut repaired = false;
                let snapshot = self.nodes[idx].children.clone();
                for (slot, c) in snapshot.into_iter().enumerate() {
                    if self.nodes[c].dn == 0
                        && !self.nodes[c].rep_deps.is_empty()
                        && !self.rep_deps_match_path(&self.nodes[c].rep_deps)
                    {
                        let cg = self.nodes[c].gid;
                        let rem_c = rem.sub_plies(1);
                        self.repaired_gids.insert(cg);
                        let converted = if self.bounds.certs_enabled() {
                            let path = self.path_nodes.clone();
                            self.try_convert(c, &path)
                        } else {
                            None
                        };
                        match converted {
                            Some(n) => {
                                self.nodes[idx].children[slot] = n;
                            }
                            None => {
                                self.ghi_repairs += 1;
                                let fresh = self.create_node(cg, rem_c, false);
                                self.nodes[idx].children[slot] = fresh;
                            }
                        }
                        repaired = true;
                        break;
                    }
                }
                if repaired {
                    continue;
                }

                let children = self.nodes[idx].children.clone();
                let (pn_n, dn_n) = if is_or {
                    let mut min_pn = INF;
                    let mut sum_dn = 0u32;
                    for &c in &children {
                        if self.path_nodes.contains(&self.nodes[c].gid) {
                            sum_dn = sat_add(sum_dn, 0);
                        } else {
                            min_pn = min_pn.min(self.nodes[c].pn);
                            sum_dn = sat_add(sum_dn, self.nodes[c].dn);
                        }
                    }
                    (min_pn, sum_dn)
                } else {
                    let mut sum_pn = 0u32;
                    let mut min_dn = INF;
                    for &c in &children {
                        if self.path_nodes.contains(&self.nodes[c].gid) {
                            sum_pn = INF;
                            min_dn = 0;
                        } else {
                            sum_pn = sat_add(sum_pn, self.nodes[c].pn);
                            min_dn = min_dn.min(self.nodes[c].dn);
                        }
                    }
                    (sum_pn, min_dn)
                };

                if pn_n == 0 {
                    let plen = if is_or {
                        children
                            .iter()
                            .filter(|&&c| {
                                self.nodes[c].pn == 0
                                    && !self.path_nodes.contains(&self.nodes[c].gid)
                            })
                            .map(|&c| self.nodes[c].proven_len.add_plies(1))
                            .min()
                            .unwrap_or(rem)
                    } else {
                        children
                            .iter()
                            .map(|&c| self.nodes[c].proven_len.add_plies(1))
                            .max()
                            .unwrap_or(rem)
                    };
                    self.nodes[idx].pn = 0;
                    self.nodes[idx].dn = INF;
                    self.nodes[idx].proven_len = plen;
                    self.nodes[idx].rep_deps.clear();
                    self.bounds.record_proven(gid, plen);
                    return;
                }

                if dn_n == 0 {
                    let mut deps: Vec<(usize, usize)> = Vec::new();
                    let mut all_unbounded = true;
                    let mut best_dlen = if is_or {
                        MateLen::UNBOUNDED
                    } else {
                        MateLen::MINUS_1
                    };
                    if is_or {
                        for &c in &children {
                            if let Some(rd) =
                                self.path_nodes.iter().position(|&g| g == self.nodes[c].gid)
                            {
                                all_unbounded = false;
                                if rem < best_dlen {
                                    best_dlen = rem;
                                }
                                if rd < my_depth {
                                    let d = (rd, self.nodes[c].gid);
                                    if !deps.contains(&d) {
                                        deps.push(d);
                                    }
                                }
                                continue;
                            }
                            for &d in &self.nodes[c].rep_deps {
                                if d.0 < my_depth && !deps.contains(&d) {
                                    deps.push(d);
                                }
                            }
                            if !self.nodes[c].disproven_len.is_unbounded() {
                                all_unbounded = false;
                                let cand = self.nodes[c].disproven_len.add_plies(1);
                                if cand < best_dlen {
                                    best_dlen = cand;
                                }
                            }
                        }
                    } else {
                        let chosen = children
                            .iter()
                            .filter_map(|&c| {
                                let cyc =
                                    self.path_nodes.iter().position(|&g| g == self.nodes[c].gid);
                                if cyc.is_none() && self.nodes[c].dn != 0 {
                                    return None;
                                }
                                let has_deps = if let Some(rd) = cyc {
                                    rd < my_depth
                                } else {
                                    !self.nodes[c].rep_deps.is_empty()
                                };
                                let unbounded =
                                    cyc.is_none() && self.nodes[c].disproven_len.is_unbounded();
                                Some((has_deps, !unbounded, c, cyc))
                            })
                            .min_by_key(|&(has_deps, not_unbounded, _, _)| {
                                (has_deps, not_unbounded)
                            });
                        if let Some((_, _, c, cyc)) = chosen {
                            if let Some(rd) = cyc {
                                all_unbounded = false;
                                best_dlen = rem;
                                if rd < my_depth {
                                    deps.push((rd, self.nodes[c].gid));
                                }
                            } else {
                                for &d in &self.nodes[c].rep_deps {
                                    if d.0 < my_depth && !deps.contains(&d) {
                                        deps.push(d);
                                    }
                                }
                                if !self.nodes[c].disproven_len.is_unbounded() {
                                    all_unbounded = false;
                                    best_dlen = self.nodes[c].disproven_len.add_plies(1);
                                }
                            }
                        }
                    }
                    let final_dlen = if all_unbounded {
                        MateLen::UNBOUNDED
                    } else {
                        best_dlen.max(rem)
                    };
                    self.nodes[idx].pn = INF;
                    self.nodes[idx].dn = 0;
                    self.nodes[idx].disproven_len = final_dlen;
                    self.nodes[idx].rep_deps = deps;
                    if self.nodes[idx].rep_deps.is_empty() {
                        self.bounds.record_disproof(gid, final_dlen);
                    }
                    return;
                }

                self.nodes[idx].pn = pn_n;
                self.nodes[idx].dn = dn_n;

                if pn_n >= thpn || dn_n >= thdn {
                    return;
                }

                let key_val = |s: &Self, c: usize| {
                    if s.path_nodes.contains(&s.nodes[c].gid) {
                        if is_or {
                            INF
                        } else {
                            0
                        }
                    } else if is_or {
                        s.nodes[c].pn
                    } else {
                        s.nodes[c].dn
                    }
                };
                let mut best = usize::MAX;
                let mut best_key = INF;
                for &c in &children {
                    if self.nodes[c].terminal
                        || self.nodes[c].pn == 0
                        || self.nodes[c].dn == 0
                        || self.on_path.contains(&c)
                        || self.path_nodes.contains(&self.nodes[c].gid)
                    {
                        continue;
                    }
                    let k = key_val(self, c);
                    if k < best_key {
                        best_key = k;
                        best = c;
                    }
                }
                if best == usize::MAX {
                    return;
                }
                let mut second_val = INF;
                for &c in &children {
                    if c == best {
                        continue;
                    }
                    let k = key_val(self, c);
                    if k < second_val {
                        second_val = k;
                    }
                }
                let (bpn, bdn) = (self.nodes[best].pn, self.nodes[best].dn);
                let (thpn_c, thdn_c) = if is_or {
                    (
                        thpn.min(second_val.saturating_add(1).min(INF)),
                        thdn.saturating_sub(dn_n).saturating_add(bdn).min(INF),
                    )
                } else {
                    (
                        thpn.saturating_sub(pn_n).saturating_add(bpn).min(INF),
                        thdn.min(second_val.saturating_add(1).min(INF)),
                    )
                };
                if bpn >= thpn_c || bdn >= thdn_c {
                    return;
                }
                self.search(best, thpn_c, thdn_c);
                if self.aborted {
                    return;
                }
            }
        }
    }

    /// Solve whether `root` can force a leaf within `max_depth` steps on `graph`.
    ///
    /// Returns [`GraphVerdict::Unknown`] (never panicking or polluting `bounds`) if
    /// `graph` fails [`crate::soundness::graph_shape_ok`], `root` is out of range,
    /// or `bounds` is bound to a different graph.
    pub fn solve_graph_within(
        graph: &Graph,
        root: usize,
        max_depth: u32,
        bounds: &mut GraphSharedBounds,
        budget: u64,
    ) -> GraphOutcome {
        if !crate::soundness::graph_shape_ok(graph)
            || root >= graph.kinds.len()
            || !bounds.matches_graph(graph)
        {
            return GraphOutcome {
                verdict: GraphVerdict::Unknown,
                visits: 0,
                ghi_repairs: 0,
                ghi_aborts: 0,
                cert_hits: 0,
                certs_stored: 0,
                cert_conversions: 0,
                intra_hits: 0,
                inter_hits: 0,
                extract_nodes: 0,
                check_nodes: 0,
                find_calls: 0,
                find_scanned: 0,
            };
        }
        let rem = MateLen::from_plies(max_depth as usize);
        let certs_on = bounds.certs_enabled();
        bounds.solve_seq += 1;
        let find0 = (bounds.find_calls.get(), bounds.find_scanned.get());
        let (
            verdict,
            visits,
            ghi_repairs,
            ghi_aborts,
            cert_hits,
            cert_conversions,
            intra_hits,
            inter_hits,
            extract_nodes,
            check_nodes,
            harvested,
        ) = {
            let mut solver = GraphBoundedDfpn::new(graph, root, rem, bounds, budget);
            if !solver.nodes[0].terminal && !solver.aborted {
                solver.search(0, INF, INF);
            }
            if solver.aborted {
                (
                    GraphVerdict::Unknown,
                    solver.visits,
                    solver.ghi_repairs,
                    0u64,
                    solver.cert_hits,
                    solver.cert_conversions,
                    solver.intra_hits,
                    solver.inter_hits,
                    solver.extract_nodes,
                    solver.check_nodes,
                    Vec::new(),
                )
            } else {
                let pn = solver.nodes[0].pn;
                let dn = solver.nodes[0].dn;
                let root_reps_empty = solver.nodes[0].rep_deps.is_empty();
                debug_assert!(
                    !(dn == 0 && !root_reps_empty),
                    "root rep_deps must be empty at my_depth == 0"
                );
                let verdict = if pn == 0 {
                    let plen = solver.nodes[0]
                        .proven_len
                        .plies()
                        .map(|p| p as u32)
                        .unwrap_or(max_depth);
                    GraphVerdict::Proven(plen)
                } else if dn == 0 {
                    GraphVerdict::DisprovenWithin { root_reps_empty }
                } else {
                    GraphVerdict::Unknown
                };
                let (harvested, h_extract, h_check) = if certs_on {
                    solver.harvest_certs()
                } else {
                    (Vec::new(), 0, 0)
                };
                (
                    verdict,
                    solver.visits,
                    solver.ghi_repairs,
                    if matches!(verdict, GraphVerdict::DisprovenWithin { root_reps_empty } if !root_reps_empty) {
                        1
                    } else {
                        0
                    },
                    solver.cert_hits,
                    solver.cert_conversions,
                    solver.intra_hits,
                    solver.inter_hits,
                    solver.extract_nodes + h_extract,
                    solver.check_nodes + h_check,
                    harvested,
                )
            }
        };
        let certs_stored = harvested.len();
        for cert in harvested {
            bounds.admit_cert(cert);
        }
        GraphOutcome {
            verdict,
            visits,
            ghi_repairs,
            ghi_aborts,
            cert_hits,
            certs_stored,
            cert_conversions,
            intra_hits,
            inter_hits,
            extract_nodes,
            check_nodes,
            find_calls: bounds.find_calls.get() - find0.0,
            find_scanned: bounds.find_scanned.get() - find0.1,
        }
    }

    /// Iterative bounded shortening on general `Graph` (`d -> d - 1`), sharing
    /// `GraphSharedBounds` across iterations just like KH minimization.
    /// Returns `(None, 0, true)` safely without panicking on malformed graphs or
    /// out-of-range `root`.
    pub fn minimize_graph_mate(
        graph: &Graph,
        root: usize,
        upper_bound: u32,
        budget: u64,
    ) -> (Option<u32>, u64, bool) {
        if !crate::soundness::graph_shape_ok(graph) || root >= graph.kinds.len() {
            return (None, 0, true);
        }
        let mut bounds = GraphSharedBounds::for_graph(graph);
        let mut best: Option<u32> = None;
        let mut total_repairs = 0u64;
        let mut all_empty = true;
        let mut target = upper_bound;
        loop {
            let out = solve_graph_within(graph, root, target, &mut bounds, budget);
            total_repairs += out.ghi_repairs;
            match out.verdict {
                GraphVerdict::Proven(p) => {
                    best = Some(p);
                    if p == 0 {
                        return (Some(0), total_repairs, all_empty);
                    }
                    target = p - 1;
                }
                GraphVerdict::DisprovenWithin { root_reps_empty } => {
                    all_empty &= root_reps_empty;
                    if !root_reps_empty {
                        return (None, total_repairs, false);
                    }
                    return (best, total_repairs, all_empty);
                }
                GraphVerdict::Unknown => {
                    return (None, total_repairs, all_empty);
                }
            }
        }
    }
}
