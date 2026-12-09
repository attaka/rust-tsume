//! Proof certificates for strict mate, and an independent checker
//! (Phase 0-D, 2026-12-01).
//!
//! A certificate is a complete AND/OR tree: at every defender node
//! it lists *every* legal defence with a sub-certificate, and at
//! every attacker node one checking move. The checker validates a
//! certificate using only the move-generation rules and full
//! position data -- no search, no proof numbers, and no hash-based
//! identity (positions are compared by applying moves to actual
//! boards; see ROADMAP D-3). A certificate that passes is a proof
//! of strict mate (SEMANTICS.md section 3) that does not depend on
//! the solver that produced it.
//!
//! The builder here is a straightforward exhaustive search with
//! memoisation, present so certificates can be produced for tests
//! and small positions. Extracting certificates from df-pn is a
//! separate step (the df-pn PV is a single line, not a tree).
//! Certificates for no-mate, minimality and no-yozume are future
//! work (Phase 0-D continues in ROADMAP.md); the structure is
//! designed to be serialisable into a form a Lean 4 checker could
//! consume later.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::movegen::{
    any_evasion, can_drop_interposition_of_kind, checking_moves, evasion_moves, in_check,
    legal_moves,
};
use crate::piece::{Color, HandKind, Piece, PieceKind};
use crate::tt_dfpn::{
    adjust_atk_hand_back_or, adjust_def_hand_back_and, hand_geq, pack_hand, unpack_hand, MAX_HAND,
};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

/// A strict-mate certificate. Nodes alternate: `Attack` at
/// attacker-to-move positions, `Defend` / `Mated` at
/// defender-to-move positions.
#[derive(Debug, Clone, PartialEq)]
pub enum Proof {
    /// Defender to move, in check, with no legal move.
    Mated,
    /// The attacker plays `mv` (a legal checking move); `child`
    /// certifies the resulting defender position.
    Attack { mv: Move, child: Box<Proof> },
    /// Defender to move: one sub-certificate for *every* legal
    /// defence. Completeness is checked, not trusted.
    Defend { replies: Vec<(Move, Proof)> },
}

/// Verify a certificate for `board` (attacker = side to move).
/// Pure validation: no search is performed.
pub fn check_proof(board: &Board, proof: &Proof) -> bool {
    check(board, proof, board.turn)
}

/// Verify a certificate for a mid-line position whose side to
/// move may be the defender, with the attacker colour given
/// explicitly (used when harvesting trees from a search arena).
pub fn check_proof_for(board: &Board, proof: &Proof, attacker: Color) -> bool {
    check(board, proof, attacker)
}

/// Result of integrated single-pass covering validation (Phase A-2):
/// verifies covering soundness under the *current* board, computes the
/// exact current-board forced-mate plies upper bound, and extracts a
/// longest mating line for the current hands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedProof {
    pub upper_bound: usize,
    pub pv: Vec<Move>,
    pub visited_nodes: u64,
}

/// Strict certificate validation under an explicit [`Control`] context.
/// Returns `Err(reason)` if budget/deadline/cancellation interrupted the
/// check before completion.
pub fn check_proof_for_controlled(
    board: &Board,
    proof: &Proof,
    attacker: Color,
    ctl: &mut Control,
) -> Result<bool, StopReason> {
    check_strict_ctl(board, proof, attacker, ctl)
}

/// Cancellable form of [`check_proof_for`]: returns `None` when
/// cancellation was requested mid-check, otherwise `Some(valid)`.
pub fn check_proof_for_cancellable(
    board: &Board,
    proof: &Proof,
    attacker: Color,
    stop: Option<&AtomicBool>,
    deadline: Option<Instant>,
) -> Option<bool> {
    let mut ctl = Control::new(stop, deadline, None);
    check_proof_for_controlled(board, proof, attacker, &mut ctl).ok()
}

fn check(board: &Board, proof: &Proof, attacker: Color) -> bool {
    let mut ctl = Control::unlimited();
    check_strict_ctl(board, proof, attacker, &mut ctl).unwrap_or(false)
}

/// Covering verification uses the same recursion depth cap as TT proof
/// extraction (`tt_dfpn::MAX_EXTRACT_DEPTH`). Deeper traversal returns
/// `Ok(None)`.
const MAX_VERIFY_DEPTH: usize = 2048;

/// Integrated single-pass covering validation, current-board upper-bound
/// computation, and longest-line extraction (Phase A-2).
///
/// At every `Defend` node, every *currently legal* defence must have a
/// stored sub-certificate; stored replies that are illegal on the current
/// board are skipped. A `Defend` node whose current legal set is empty
/// passes when the defender is in check (mated without a move, bound 0).
/// Every attacker move and `Mated` leaf is verified against the current
/// board. Returns `Ok(None)` if the proof does not cover the current
/// position, `Ok(Some(VerifiedProof))` when valid, or `Err(StopReason)`
/// if interrupted by `ctl`.
pub fn verify_proof_covering(
    board: &Board,
    proof: &Proof,
    attacker: Color,
    ctl: &mut Control,
) -> Result<Option<VerifiedProof>, StopReason> {
    let start_nodes = ctl.nodes_used();
    let Some((upper_bound, mut rev_pv)) = verify_covering_rec(board, proof, attacker, ctl, 0)?
    else {
        return Ok(None);
    };
    rev_pv.reverse();
    Ok(Some(VerifiedProof {
        upper_bound,
        pv: rev_pv,
        visited_nodes: ctl.nodes_used().saturating_sub(start_nodes),
    }))
}

fn verify_covering_rec(
    board: &Board,
    proof: &Proof,
    attacker: Color,
    ctl: &mut Control,
    depth: usize,
) -> Result<Option<(usize, Vec<Move>)>, StopReason> {
    if depth > MAX_VERIFY_DEPTH {
        return Ok(None);
    }
    ctl.step()?;
    match proof {
        Proof::Mated => {
            if board.turn == attacker.opp()
                && in_check(board, board.turn)
                && legal_moves(board).is_empty()
            {
                Ok(Some((0, Vec::new())))
            } else {
                Ok(None)
            }
        }
        Proof::Attack { mv, child } => {
            if board.turn != attacker || !checking_moves(board).contains(mv) {
                return Ok(None);
            }
            let Some((sub_ub, mut rev_pv)) =
                verify_covering_rec(&board.apply(*mv), child, attacker, ctl, depth + 1)?
            else {
                return Ok(None);
            };
            rev_pv.push(*mv);
            Ok(Some((1 + sub_ub, rev_pv)))
        }
        Proof::Defend { replies } => {
            if board.turn != attacker.opp() {
                return Ok(None);
            }
            let legal = legal_moves(board);
            if legal.is_empty() {
                return if in_check(board, board.turn) {
                    Ok(Some((0, Vec::new())))
                } else {
                    Ok(None)
                };
            }
            let mut best: Option<(usize, Move, Vec<Move>)> = None;
            for mv in legal {
                let Some((_, sub)) = replies.iter().find(|(rm, _)| *rm == mv) else {
                    return Ok(None);
                };
                let Some((sub_ub, sub_rev_pv)) =
                    verify_covering_rec(&board.apply(mv), sub, attacker, ctl, depth + 1)?
                else {
                    return Ok(None);
                };
                let cand_ub = 1 + sub_ub;
                if best.as_ref().is_none_or(|(b_ub, _, _)| cand_ub > *b_ub) {
                    best = Some((cand_ub, mv, sub_rev_pv));
                }
            }
            let Some((best_ub, best_mv, mut best_rev_pv)) = best else {
                return Ok(None);
            };
            best_rev_pv.push(best_mv);
            Ok(Some((best_ub, best_rev_pv)))
        }
    }
}

/// Covering validation (Phase 0.1-5): like [`check_proof_for`],
/// but a `Defend` node passes when every *currently legal*
/// defence has a stored sub-certificate.
pub fn check_proof_covering(board: &Board, proof: &Proof, attacker: Color) -> bool {
    let mut ctl = Control::unlimited();
    matches!(
        verify_proof_covering(board, proof, attacker, &mut ctl),
        Ok(Some(_))
    )
}

fn check_strict_ctl(
    board: &Board,
    proof: &Proof,
    attacker: Color,
    ctl: &mut Control,
) -> Result<bool, StopReason> {
    ctl.step()?;
    match proof {
        Proof::Mated => Ok(board.turn == attacker.opp()
            && in_check(board, board.turn)
            && legal_moves(board).is_empty()),
        Proof::Attack { mv, child } => {
            if board.turn != attacker || !checking_moves(board).contains(mv) {
                return Ok(false);
            }
            check_strict_ctl(&board.apply(*mv), child, attacker, ctl)
        }
        Proof::Defend { replies } => {
            if board.turn != attacker.opp() {
                return Ok(false);
            }
            let legal = legal_moves(board);
            if legal.is_empty() || replies.len() != legal.len() {
                return Ok(false);
            }
            let mut seen: Vec<Move> = Vec::with_capacity(replies.len());
            for (mv, sub) in replies {
                if !legal.contains(mv) || seen.contains(mv) {
                    return Ok(false);
                }
                seen.push(*mv);
                if !check_strict_ctl(&board.apply(*mv), sub, attacker, ctl)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }
}

fn clone_proof_counted(
    proof: &Proof,
    ctl: &mut Control,
    nodes: &mut u64,
) -> Result<Proof, StopReason> {
    ctl.step()?;
    *nodes += 1;
    match proof {
        Proof::Mated => Ok(Proof::Mated),
        Proof::Attack { mv, child } => Ok(Proof::Attack {
            mv: *mv,
            child: Box::new(clone_proof_counted(child, ctl, nodes)?),
        }),
        Proof::Defend { replies } => {
            let mut out = Vec::with_capacity(replies.len());
            for (mv, sub) in replies {
                out.push((*mv, clone_proof_counted(sub, ctl, nodes)?));
            }
            Ok(Proof::Defend { replies: out })
        }
    }
}

/// Clone a proof tree under [`Control`] so large tree copies respect
/// budgets and cancellation (Phase A-4).
pub fn clone_proof_controlled(proof: &Proof, ctl: &mut Control) -> Result<Proof, StopReason> {
    let mut nodes = 0u64;
    clone_proof_counted(proof, ctl, &mut nodes)
}

/// Number of plies (moves) in the longest certified line under [`Control`].
pub fn proof_plies_controlled(proof: &Proof, ctl: &mut Control) -> Result<usize, StopReason> {
    ctl.step()?;
    match proof {
        Proof::Mated => Ok(0),
        Proof::Attack { child, .. } => Ok(1 + proof_plies_controlled(child, ctl)?),
        Proof::Defend { replies } => {
            let mut max_sub = 0usize;
            for (_, sub) in replies {
                max_sub = max_sub.max(proof_plies_controlled(sub, ctl)?);
            }
            Ok(1 + max_sub)
        }
    }
}

/// Number of plies (moves) in the longest certified line.
pub fn proof_plies(proof: &Proof) -> usize {
    let mut ctl = Control::unlimited();
    proof_plies_controlled(proof, &mut ctl).unwrap_or(0)
}

/// Build a certificate by exhaustive search, bounded by
/// `max_plies` and an internal node budget. Returns `None` when no
/// certificate is found within those bounds -- which does *not*
/// prove no-mate (SEMANTICS.md section 8: that would need a
/// no-mate certificate, not yet implemented).
pub fn build_proof(board: &Board, max_plies: usize) -> Option<Proof> {
    build_proof_with_budget(board, max_plies, 4_000_000)
}

/// [`build_proof`] with an explicit internal node budget.
pub fn build_proof_with_budget(board: &Board, max_plies: usize, budget: u64) -> Option<Proof> {
    build_proof_for_with_budget(board, board.turn, max_plies, budget)
}

/// Role-explicit builder (Phase 0.1-1): `attacker` is the attacking
/// colour, stated by the caller. The position may be
/// defender-to-move (a mid-line node of a search), where taking
/// the attacker from `board.turn` would build a certificate for
/// the wrong side.
pub fn build_proof_for(board: &Board, attacker: Color, max_plies: usize) -> Option<Proof> {
    build_proof_for_with_budget(board, attacker, max_plies, 4_000_000)
}

/// [`build_proof_for`] with an explicit internal node budget.
pub fn build_proof_for_with_budget(
    board: &Board,
    attacker: Color,
    max_plies: usize,
    budget: u64,
) -> Option<Proof> {
    build_proof_for_controlled(board, attacker, max_plies, budget, None, None).proof
}

/// Internal work counters & timings of `build_proof_for_with_control` (Phase B-2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildStats {
    pub build_calls: u64,
    pub memo_hits: u64,
    pub clone_calls: u64,
    pub clone_nodes: u64,
    pub clone_us: u64,
    pub movegen_us: u64,
    pub sfen_key_us: u64,
}

/// Outcome of a controlled build: the certificate (if found), the
/// number of nodes actually consumed, whether the build stopped on
/// external cancellation/deadline, the exact [`StopReason`] if any,
/// and internal work breakdown [`BuildStats`].
#[derive(Debug)]
pub struct BuildOutcome {
    pub proof: Option<Proof>,
    pub nodes_used: u64,
    pub cancelled: bool,
    pub stop_reason: Option<StopReason>,
    pub stats: BuildStats,
}

/// [`build_proof_for`] under an explicit shared [`Control`] context
/// (Phase A-4).
pub fn build_proof_for_with_control(
    board: &Board,
    attacker: Color,
    max_plies: usize,
    ctl: &mut Control,
) -> BuildOutcome {
    let start_nodes = ctl.nodes_used();
    let mut builder = Builder {
        attacker,
        memo: HashMap::new(),
        ctl,
        build_calls: 0,
        memo_hits: 0,
        clone_calls: 0,
        clone_nodes: 0,
        clone_ns: 0,
        movegen_ns: 0,
        sfen_key_ns: 0,
    };
    let proof = builder.build(board, max_plies);
    let stop_reason = builder.ctl.stop_reason();
    let cancelled = matches!(
        stop_reason,
        Some(StopReason::Cancelled | StopReason::Deadline)
    );
    let nodes_used = builder.ctl.nodes_used().saturating_sub(start_nodes);
    let stats = BuildStats {
        build_calls: builder.build_calls,
        memo_hits: builder.memo_hits,
        clone_calls: builder.clone_calls,
        clone_nodes: builder.clone_nodes,
        clone_us: builder.clone_ns / 1000,
        movegen_us: builder.movegen_ns / 1000,
        sfen_key_us: builder.sfen_key_ns / 1000,
    };
    BuildOutcome {
        proof: if stop_reason.is_some() { None } else { proof },
        nodes_used,
        cancelled,
        stop_reason,
        stats,
    }
}

/// [`build_proof_for`] with a node budget plus cooperative
/// cancellation (stop flag and deadline, polled during the
/// recursion, not only before the start).
pub fn build_proof_for_controlled(
    board: &Board,
    attacker: Color,
    max_plies: usize,
    budget: u64,
    stop: Option<&AtomicBool>,
    deadline: Option<Instant>,
) -> BuildOutcome {
    let mut ctl = Control::new(stop, deadline, Some(budget));
    build_proof_for_with_control(board, attacker, max_plies, &mut ctl)
}

struct Builder<'a, 'b> {
    attacker: Color,
    memo: HashMap<(String, usize), Option<Proof>>,
    ctl: &'a mut Control<'b>,
    build_calls: u64,
    memo_hits: u64,
    clone_calls: u64,
    clone_nodes: u64,
    clone_ns: u64,
    movegen_ns: u64,
    sfen_key_ns: u64,
}

impl<'a, 'b> Builder<'a, 'b> {
    fn build(&mut self, board: &Board, plies_left: usize) -> Option<Proof> {
        if self.ctl.step().is_err() {
            return None;
        }
        self.build_calls += 1;
        let t_key = Instant::now();
        let key = (board.to_sfen(), plies_left);
        if let Some(hit) = self.memo.get(&key) {
            self.sfen_key_ns += t_key.elapsed().as_nanos() as u64;
            self.memo_hits += 1;
            return match hit {
                Some(p) => {
                    self.clone_calls += 1;
                    let t_c = Instant::now();
                    let cloned = clone_proof_counted(p, self.ctl, &mut self.clone_nodes).ok();
                    self.clone_ns += t_c.elapsed().as_nanos() as u64;
                    cloned
                }
                None => None,
            };
        }
        self.sfen_key_ns += t_key.elapsed().as_nanos() as u64;
        let result = self.build_uncached(board, plies_left);
        if self.ctl.stop_reason().is_some() {
            return None;
        }
        match &result {
            Some(p) => {
                self.clone_calls += 1;
                let t_c = Instant::now();
                let cloned_res = clone_proof_counted(p, self.ctl, &mut self.clone_nodes);
                self.clone_ns += t_c.elapsed().as_nanos() as u64;
                if let Ok(cloned) = cloned_res {
                    let t_ins = Instant::now();
                    self.memo.insert(key, Some(cloned));
                    self.sfen_key_ns += t_ins.elapsed().as_nanos() as u64;
                } else {
                    return None;
                }
            }
            None => {
                let t_ins = Instant::now();
                self.memo.insert(key, None);
                self.sfen_key_ns += t_ins.elapsed().as_nanos() as u64;
            }
        }
        result
    }

    fn build_uncached(&mut self, board: &Board, plies_left: usize) -> Option<Proof> {
        if board.turn == self.attacker {
            if plies_left == 0 {
                return None;
            }
            let t_mg = Instant::now();
            let checks = checking_moves(board);
            self.movegen_ns += t_mg.elapsed().as_nanos() as u64;
            for mv in checks {
                let next = board.apply(mv);
                if let Some(child) = self.build(&next, plies_left - 1) {
                    return Some(Proof::Attack {
                        mv,
                        child: Box::new(child),
                    });
                }
            }
            None
        } else {
            let t_mg = Instant::now();
            let legal = legal_moves(board);
            if legal.is_empty() {
                let mated = in_check(board, board.turn);
                self.movegen_ns += t_mg.elapsed().as_nanos() as u64;
                return if mated { Some(Proof::Mated) } else { None };
            }
            self.movegen_ns += t_mg.elapsed().as_nanos() as u64;
            if plies_left == 0 {
                return None;
            }
            let mut replies = Vec::with_capacity(legal.len());
            for mv in legal {
                let next = board.apply(mv);
                let sub = self.build(&next, plies_left - 1)?;
                replies.push((mv, sub));
            }
            Some(Proof::Defend { replies })
        }
    }
}

// =========================================================================
// Arena-based ProofDag representation, checkers, and DAG builder (Phase C-1)
// =========================================================================

/// Compact node handle inside a [`ProofDag`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProofId(pub u32);

/// Node inside an arena-allocated strict-mate proof DAG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProofDagNode {
    /// Defender to move, in check, with no legal move.
    Mated,
    /// Attacker plays `mv` (a legal checking move); `child` certifies the reply position.
    Attack { mv: Move, child: ProofId },
    /// Defender to move: one sub-certificate handle for every legal defence.
    Defend { replies: Vec<(Move, ProofId)> },
}

/// Arena-allocated strict-mate proof DAG (`MATED_ID == ProofId(0)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProofDag {
    pub nodes: Vec<ProofDagNode>,
    pub root: ProofId,
}

impl Default for ProofDag {
    fn default() -> Self {
        Self::new()
    }
}

impl ProofDag {
    pub const MATED_ID: ProofId = ProofId(0);

    pub fn new() -> Self {
        Self {
            nodes: vec![ProofDagNode::Mated],
            root: Self::MATED_ID,
        }
    }

    pub fn add_attack(&mut self, mv: Move, child: ProofId) -> ProofId {
        let id = ProofId(self.nodes.len() as u32);
        self.nodes.push(ProofDagNode::Attack { mv, child });
        id
    }

    pub fn add_defend(&mut self, replies: Vec<(Move, ProofId)>) -> ProofId {
        let id = ProofId(self.nodes.len() as u32);
        self.nodes.push(ProofDagNode::Defend { replies });
        id
    }

    pub fn set_root(&mut self, root: ProofId) {
        self.root = root;
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Approximate heap footprint of this DAG in bytes.
    pub fn estimated_bytes(&self) -> usize {
        let base = self.nodes.capacity() * std::mem::size_of::<ProofDagNode>();
        let replies: usize = self
            .nodes
            .iter()
            .map(|n| match n {
                ProofDagNode::Defend { replies } => {
                    replies.capacity() * std::mem::size_of::<(Move, ProofId)>()
                }
                _ => 0,
            })
            .sum();
        base + replies
    }

    /// Intern a tree [`Proof`] into a compact [`ProofDag`] preserving `Mated` sharing.
    pub fn from_proof(proof: &Proof) -> Self {
        fn rec(dag: &mut ProofDag, p: &Proof) -> ProofId {
            match p {
                Proof::Mated => ProofDag::MATED_ID,
                Proof::Attack { mv, child } => {
                    let c = rec(dag, child);
                    dag.add_attack(*mv, c)
                }
                Proof::Defend { replies } => {
                    let mut out = Vec::with_capacity(replies.len());
                    for (mv, sub) in replies {
                        out.push((*mv, rec(dag, sub)));
                    }
                    dag.add_defend(out)
                }
            }
        }
        let mut dag = ProofDag::new();
        let root = rec(&mut dag, proof);
        dag.set_root(root);
        dag
    }

    /// Copy the reachable acyclic sub-DAG rooted at `root` into a standalone `ProofDag`.
    /// Returns `None` on out-of-bounds `ProofId` references or cycles.
    pub fn extract_subgraph(&self, root: ProofId) -> Option<ProofDag> {
        fn copy_rec(
            src: &ProofDag,
            id: ProofId,
            dst: &mut ProofDag,
            map: &mut HashMap<ProofId, ProofId>,
            visiting: &mut Vec<bool>,
        ) -> Option<ProofId> {
            let idx = id.0 as usize;
            if idx >= src.nodes.len() || visiting[idx] {
                return None;
            }
            if let Some(&mapped) = map.get(&id) {
                return Some(mapped);
            }
            visiting[idx] = true;
            let res = match &src.nodes[idx] {
                ProofDagNode::Mated => Some(ProofDag::MATED_ID),
                ProofDagNode::Attack { mv, child } => {
                    let c = copy_rec(src, *child, dst, map, visiting)?;
                    Some(dst.add_attack(*mv, c))
                }
                ProofDagNode::Defend { replies } => {
                    let mut out = Vec::with_capacity(replies.len());
                    for (mv, sub) in replies {
                        out.push((*mv, copy_rec(src, *sub, dst, map, visiting)?));
                    }
                    Some(dst.add_defend(out))
                }
            };
            visiting[idx] = false;
            if let Some(mapped) = res {
                map.insert(id, mapped);
            }
            res
        }

        let mut dst = ProofDag::new();
        let mut map = HashMap::new();
        let mut visiting = vec![false; self.nodes.len()];
        let new_root = copy_rec(self, root, &mut dst, &mut map, &mut visiting)?;
        dst.set_root(new_root);
        Some(dst)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExactBoardKey {
    hash: u64,
    squares: [Option<Piece>; 81],
    hand_black: [u8; 7],
    hand_white: [u8; 7],
    turn: Color,
}

impl ExactBoardKey {
    pub(crate) fn from_board(b: &Board) -> Self {
        Self {
            hash: b.hash,
            squares: b.squares,
            hand_black: b.hand_black,
            hand_white: b.hand_white,
            turn: b.turn,
        }
    }

    /// Board-only hash pair of the keyed position (same values as
    /// `Board::compute_board_hashes`); used when seeding the BoundedTtDfpn
    /// transposition table from `SharedBounds`.
    pub(crate) fn board_hashes(&self) -> (u64, u64) {
        crate::board::board_hashes_from_squares(&self.squares, self.turn)
    }

    pub(crate) fn hand_black(&self) -> &[u8; 7] {
        &self.hand_black
    }

    pub(crate) fn hand_white(&self) -> &[u8; 7] {
        &self.hand_white
    }

    pub(crate) fn turn(&self) -> Color {
        self.turn
    }
}

impl Hash for ExactBoardKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash.hash(state);
    }
}

#[inline]
fn defend_legal_moves(board: &Board) -> Vec<Move> {
    if in_check(board, board.turn) {
        let (mut real, inter) = evasion_moves(board);
        real.extend(inter);
        // Preserve `legal_moves` tie-breaking order: board moves first (by origin
        // square, destination, promotion), then drops (by `HandKind::ALL` order,
        // then destination square). Deduplicate after sorting so the strict
        // `replies.len() == legal.len()` bijection holds unconditionally.
        real.sort_unstable_by_key(|mv| {
            (
                mv.from.is_none(),
                mv.from.unwrap_or(81),
                mv.drop_kind
                    .and_then(|k| k.as_hand_kind())
                    .map_or(7u8, |hk| hk as u8),
                mv.to,
                mv.promote,
            )
        });
        real.dedup();
        real
    } else {
        legal_moves(board)
    }
}

#[inline]
fn is_defend_mated(board: &Board, attacker: Color) -> bool {
    board.turn == attacker.opp() && in_check(board, board.turn) && !any_evasion(board)
}

/// Exact board-only key (squares + side to move, hands excluded) for sound
/// hand-dominance sharing and memoization inside `ProofDag` extraction and
/// independent verification. Equality compares every square and `turn` verbatim
/// (zero hash-collision trust).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct BoardCoreKey {
    bh1: u64,
    bh2: u64,
    squares: [Option<Piece>; 81],
    turn: Color,
}

impl BoardCoreKey {
    #[inline]
    pub(crate) fn from_board(b: &Board) -> Self {
        Self {
            bh1: b.board_hash,
            bh2: b.board_hash2,
            squares: b.squares,
            turn: b.turn,
        }
    }
}

impl Hash for BoardCoreKey {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.bh1.hash(state);
        self.bh2.hash(state);
    }
}

/// Sound hand-dominance envelope for a strictly verified `ProofDag` node at a
/// fixed `(squares, turn)`.
///
/// Any board with the exact same `(squares, turn)` whose attacker hand is
/// component-wise `>= atk_need` and whose defender hand lies component-wise in
/// `[def_min, def_max]` has the **exact same** legal moves at every `Defend`
/// node and every `Attack` move remains legal/non-uchifuzume (conservative
/// exact-hand fallback whenever `board.king_sq(attacker).is_some()`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StrictHandEnvelope {
    pub atk_need: u32,
    pub def_min: u32,
    pub def_max: u32,
}

impl StrictHandEnvelope {
    #[inline]
    pub(crate) fn exact(board: &Board, attacker: Color) -> Self {
        let a = pack_hand(board.hand(attacker));
        let d = pack_hand(board.hand(attacker.opp()));
        Self {
            atk_need: a,
            def_min: d,
            def_max: d,
        }
    }

    #[inline]
    pub(crate) fn covers(self, cur_atk: u32, cur_def: u32) -> bool {
        hand_geq(cur_atk, self.atk_need)
            && hand_geq(cur_def, self.def_min)
            && hand_geq(self.def_max, cur_def)
    }

    pub(crate) fn for_mated(board: &Board, attacker: Color) -> Self {
        if board.king_sq(attacker).is_some() {
            return Self::exact(board, attacker);
        }
        let cur_def = *board.hand(attacker.opp());
        let mut def_max = [0u8; 7];
        for (k, &hk) in HandKind::ALL.iter().enumerate() {
            def_max[k] = if cur_def[k] > 0 || !can_drop_interposition_of_kind(board, hk) {
                MAX_HAND[k]
            } else {
                0
            };
        }
        Self {
            atk_need: 0,
            def_min: 0,
            def_max: pack_hand(&def_max),
        }
    }

    pub(crate) fn for_attack(board: &Board, attacker: Color, mv: Move, child_env: Self) -> Self {
        if board.king_sq(attacker).is_some() {
            return Self::exact(board, attacker);
        }
        let captured = if mv.from.is_some() {
            board.squares[mv.to as usize]
        } else {
            None
        };
        let need = adjust_atk_hand_back_or(mv, captured, unpack_hand(child_env.atk_need));
        Self {
            atk_need: pack_hand(&need),
            def_min: child_env.def_min,
            def_max: child_env.def_max,
        }
    }

    pub(crate) fn for_defend(
        board: &Board,
        attacker: Color,
        replies_with_envs: &[(Move, Option<Piece>, Self)],
    ) -> Self {
        if board.king_sq(attacker).is_some() {
            return Self::exact(board, attacker);
        }
        let cur_def = *board.hand(attacker.opp());
        let mut atk_need = [0u8; 7];
        let mut def_min = [0u8; 7];
        let mut def_max = MAX_HAND;
        for &(mv, captured, cenv) in replies_with_envs {
            let ca = unpack_hand(cenv.atk_need);
            let cmin = adjust_def_hand_back_and(mv, captured, unpack_hand(cenv.def_min));
            let cmax = adjust_def_hand_back_and(mv, captured, unpack_hand(cenv.def_max));
            for k in 0..7 {
                if ca[k] > atk_need[k] {
                    atk_need[k] = ca[k];
                }
                if cmin[k] > def_min[k] {
                    def_min[k] = cmin[k];
                }
                if cmax[k] < def_max[k] {
                    def_max[k] = cmax[k];
                }
            }
            if mv.from.is_none() {
                if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
                    let k = hk as usize;
                    if def_min[k] < 1 {
                        def_min[k] = 1;
                    }
                }
            }
        }
        for (k, &hk) in HandKind::ALL.iter().enumerate() {
            if cur_def[k] == 0 && can_drop_interposition_of_kind(board, hk) {
                def_max[k] = 0;
            }
            // Clamp safety: never exclude the current board itself.
            if def_min[k] > cur_def[k] {
                def_min[k] = cur_def[k];
            }
            if def_max[k] < cur_def[k] {
                def_max[k] = cur_def[k];
            }
        }
        Self {
            atk_need: pack_hand(&atk_need),
            def_min: pack_hand(&def_min),
            def_max: pack_hand(&def_max),
        }
    }
}

#[inline(never)]
fn strict_memo_lookup(
    board: &Board,
    id: ProofId,
    attacker: Color,
    ok_memo: &HashMap<(ProofId, BoardCoreKey), Vec<StrictHandEnvelope>>,
    fail_memo: &HashSet<(ProofId, ExactBoardKey)>,
) -> Option<Option<StrictHandEnvelope>> {
    let core_key = (id, BoardCoreKey::from_board(board));
    let cur_atk = pack_hand(board.hand(attacker));
    let cur_def = pack_hand(board.hand(attacker.opp()));
    if let Some(envs) = ok_memo.get(&core_key) {
        for &env in envs {
            if env.covers(cur_atk, cur_def) {
                return Some(Some(env));
            }
        }
    }
    if !fail_memo.is_empty() && fail_memo.contains(&(id, ExactBoardKey::from_board(board))) {
        return Some(None);
    }
    None
}

#[inline(never)]
fn strict_memo_store_ok(
    board: &Board,
    id: ProofId,
    env: StrictHandEnvelope,
    ok_memo: &mut HashMap<(ProofId, BoardCoreKey), Vec<StrictHandEnvelope>>,
) {
    let slot = ok_memo
        .entry((id, BoardCoreKey::from_board(board)))
        .or_default();
    if slot.len() < 16 {
        slot.push(env);
    }
}

#[inline(never)]
fn strict_memo_store_fail(
    board: &Board,
    id: ProofId,
    fail_memo: &mut HashSet<(ProofId, ExactBoardKey)>,
) {
    fail_memo.insert((id, ExactBoardKey::from_board(board)));
}

#[allow(clippy::too_many_arguments)]
fn check_dag_strict_ctl(
    board: &mut Board,
    id: ProofId,
    dag: &ProofDag,
    attacker: Color,
    visiting: &mut [bool],
    ok_memo: &mut HashMap<(ProofId, BoardCoreKey), Vec<StrictHandEnvelope>>,
    fail_memo: &mut HashSet<(ProofId, ExactBoardKey)>,
    ctl: &mut Control,
) -> Result<Option<StrictHandEnvelope>, StopReason> {
    ctl.step()?;
    let idx = id.0 as usize;
    if idx >= dag.nodes.len() || visiting[idx] {
        return Ok(None);
    }
    if let Some(hit) = strict_memo_lookup(board, id, attacker, ok_memo, fail_memo) {
        return Ok(hit);
    }
    visiting[idx] = true;
    let res = match &dag.nodes[idx] {
        ProofDagNode::Mated => {
            if is_defend_mated(board, attacker) {
                Ok(Some(StrictHandEnvelope::for_mated(board, attacker)))
            } else {
                Ok(None)
            }
        }
        ProofDagNode::Attack { mv, child } => {
            if board.turn != attacker || !checking_moves(board).contains(mv) {
                Ok(None)
            } else {
                let undo = board.make_move(*mv);
                let sub = check_dag_strict_ctl(
                    board, *child, dag, attacker, visiting, ok_memo, fail_memo, ctl,
                );
                board.unmake_move(*mv, undo);
                match sub {
                    Ok(Some(cenv)) => Ok(Some(StrictHandEnvelope::for_attack(
                        board, attacker, *mv, cenv,
                    ))),
                    Ok(None) => Ok(None),
                    Err(e) => Err(e),
                }
            }
        }
        ProofDagNode::Defend { replies } => {
            if board.turn != attacker.opp() {
                Ok(None)
            } else {
                let legal = defend_legal_moves(board);
                if legal.is_empty() || replies.len() != legal.len() {
                    Ok(None)
                } else {
                    let mut seen: Vec<Move> = Vec::with_capacity(replies.len());
                    let mut envs: Vec<(Move, Option<Piece>, StrictHandEnvelope)> =
                        Vec::with_capacity(replies.len());
                    let mut all_ok = true;
                    let mut err: Option<StopReason> = None;
                    for (mv, sub) in replies {
                        if !legal.contains(mv) || seen.contains(mv) {
                            all_ok = false;
                            break;
                        }
                        seen.push(*mv);
                        let captured = if mv.from.is_some() {
                            board.squares[mv.to as usize]
                        } else {
                            None
                        };
                        let undo = board.make_move(*mv);
                        let sub_res = check_dag_strict_ctl(
                            board, *sub, dag, attacker, visiting, ok_memo, fail_memo, ctl,
                        );
                        board.unmake_move(*mv, undo);
                        match sub_res {
                            Ok(Some(cenv)) => envs.push((*mv, captured, cenv)),
                            Ok(None) => {
                                all_ok = false;
                                break;
                            }
                            Err(e) => {
                                err = Some(e);
                                break;
                            }
                        }
                    }
                    match err {
                        Some(e) => Err(e),
                        None if all_ok => {
                            Ok(Some(StrictHandEnvelope::for_defend(board, attacker, &envs)))
                        }
                        None => Ok(None),
                    }
                }
            }
        }
    };
    visiting[idx] = false;
    match res {
        Ok(Some(env)) => {
            strict_memo_store_ok(board, id, env, ok_memo);
            Ok(Some(env))
        }
        Ok(None) => {
            strict_memo_store_fail(board, id, fail_memo);
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// Independent strict certificate verification for [`ProofDag`] under
/// [`Control`]. Rejects cycles, out-of-bounds `ProofId` references,
/// illegal moves, missing defences, and duplicate defence replies, while
/// memoizing `(ProofId, BoardCoreKey)` with sound [`StrictHandEnvelope`]
/// across confluent nodes.
pub fn check_proof_dag_for_controlled(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    ctl: &mut Control,
) -> Result<bool, StopReason> {
    let mut visiting = vec![false; dag.nodes.len()];
    let mut ok_memo = HashMap::new();
    let mut fail_memo = HashSet::new();
    let mut work = board.clone();
    Ok(check_dag_strict_ctl(
        &mut work,
        dag.root,
        dag,
        attacker,
        &mut visiting,
        &mut ok_memo,
        &mut fail_memo,
        ctl,
    )?
    .is_some())
}

pub fn check_proof_dag(board: &Board, dag: &ProofDag) -> bool {
    let mut ctl = Control::unlimited();
    check_proof_dag_for_controlled(board, dag, board.turn, &mut ctl).unwrap_or(false)
}

pub fn check_proof_dag_for(board: &Board, dag: &ProofDag, attacker: Color) -> bool {
    let mut ctl = Control::unlimited();
    check_proof_dag_for_controlled(board, dag, attacker, &mut ctl).unwrap_or(false)
}

/// Specialize a covering `ProofDag` to `board`'s exact position under
/// `attacker` by filtering out defender replies that are not legal on
/// `board` (e.g., when transferring a cached proof DAG to a position
/// with a smaller defender hand). Preserves `ProofDag` sharing per
/// `(ProofId, ExactBoardKey)` and rejects cycles, illegal attacks, or
/// uncovered legal defences cleanly.
pub fn specialize_proof_dag_for_controlled(
    board: &Board,
    src: &ProofDag,
    attacker: Color,
    ctl: &mut Control,
) -> Result<Option<ProofDag>, StopReason> {
    #[allow(clippy::too_many_arguments)]
    fn rec(
        board: &mut Board,
        src_id: ProofId,
        src: &ProofDag,
        attacker: Color,
        out: &mut ProofDag,
        visiting: &mut [bool],
        memo: &mut HashMap<(ProofId, ExactBoardKey), Option<ProofId>>,
        ctl: &mut Control,
    ) -> Result<Option<ProofId>, StopReason> {
        ctl.step()?;
        let idx = src_id.0 as usize;
        if idx >= src.nodes.len() || visiting[idx] {
            return Ok(None);
        }
        let key = (src_id, ExactBoardKey::from_board(board));
        if let Some(&cached) = memo.get(&key) {
            return Ok(cached);
        }
        visiting[idx] = true;
        let res = match &src.nodes[idx] {
            ProofDagNode::Mated => {
                if is_defend_mated(board, attacker) {
                    Ok(Some(ProofDag::MATED_ID))
                } else {
                    Ok(None)
                }
            }
            ProofDagNode::Attack { mv, child } => {
                if board.turn != attacker || !checking_moves(board).contains(mv) {
                    Ok(None)
                } else {
                    let undo = board.make_move(*mv);
                    let sub = rec(board, *child, src, attacker, out, visiting, memo, ctl);
                    board.unmake_move(*mv, undo);
                    match sub {
                        Ok(Some(mapped_child)) => Ok(Some(out.add_attack(*mv, mapped_child))),
                        Ok(None) => Ok(None),
                        Err(e) => Err(e),
                    }
                }
            }
            ProofDagNode::Defend { replies } => {
                if board.turn != attacker.opp() {
                    Ok(None)
                } else {
                    let legal = defend_legal_moves(board);
                    if legal.is_empty() {
                        if in_check(board, board.turn) {
                            Ok(Some(ProofDag::MATED_ID))
                        } else {
                            Ok(None)
                        }
                    } else {
                        let mut out_replies = Vec::with_capacity(legal.len());
                        let mut ok = true;
                        let mut err: Option<StopReason> = None;
                        for mv in legal {
                            let Some(&(_, cid)) = replies.iter().find(|(rm, _)| *rm == mv) else {
                                ok = false;
                                break;
                            };
                            let undo = board.make_move(mv);
                            let sub = rec(board, cid, src, attacker, out, visiting, memo, ctl);
                            board.unmake_move(mv, undo);
                            match sub {
                                Ok(Some(mapped_cid)) => out_replies.push((mv, mapped_cid)),
                                Ok(None) => {
                                    ok = false;
                                    break;
                                }
                                Err(e) => {
                                    err = Some(e);
                                    break;
                                }
                            }
                        }
                        match err {
                            Some(e) => Err(e),
                            None if ok => Ok(Some(out.add_defend(out_replies))),
                            None => Ok(None),
                        }
                    }
                }
            }
        };
        visiting[idx] = false;
        let mapped = res?;
        memo.insert(key, mapped);
        Ok(mapped)
    }

    let mut out = ProofDag::new();
    let mut visiting = vec![false; src.nodes.len()];
    let mut memo = HashMap::new();
    let mut work = board.clone();
    match rec(
        &mut work,
        src.root,
        src,
        attacker,
        &mut out,
        &mut visiting,
        &mut memo,
        ctl,
    )? {
        Some(root_pid) => {
            out.set_root(root_pid);
            Ok(Some(out))
        }
        None => Ok(None),
    }
}

type CoveringMemoVal = Option<(usize, Option<(Move, ProofId)>)>;

#[allow(clippy::too_many_arguments)]
fn verify_dag_covering_rec(
    board: &mut Board,
    id: ProofId,
    dag: &ProofDag,
    attacker: Color,
    visiting: &mut [bool],
    memo: &mut HashMap<(ProofId, ExactBoardKey), CoveringMemoVal>,
    ctl: &mut Control,
    depth: usize,
) -> Result<Option<usize>, StopReason> {
    if depth > MAX_VERIFY_DEPTH {
        return Ok(None);
    }
    ctl.step()?;
    let idx = id.0 as usize;
    if idx >= dag.nodes.len() || visiting[idx] {
        return Ok(None);
    }
    let key = (id, ExactBoardKey::from_board(board));
    if let Some(cached) = memo.get(&key) {
        return Ok(cached.map(|(ub, _)| ub));
    }
    visiting[idx] = true;
    let computed: Result<CoveringMemoVal, StopReason> = match &dag.nodes[idx] {
        ProofDagNode::Mated => {
            if is_defend_mated(board, attacker) {
                Ok(Some((0, None)))
            } else {
                Ok(None)
            }
        }
        ProofDagNode::Attack { mv, child } => {
            if board.turn != attacker || !checking_moves(board).contains(mv) {
                Ok(None)
            } else {
                let undo = board.make_move(*mv);
                let sub = verify_dag_covering_rec(
                    board,
                    *child,
                    dag,
                    attacker,
                    visiting,
                    memo,
                    ctl,
                    depth + 1,
                );
                board.unmake_move(*mv, undo);
                match sub {
                    Ok(Some(sub_ub)) => Ok(Some((1 + sub_ub, Some((*mv, *child))))),
                    Ok(None) => Ok(None),
                    Err(e) => Err(e),
                }
            }
        }
        ProofDagNode::Defend { replies } => {
            if board.turn != attacker.opp() {
                Ok(None)
            } else {
                let legal = defend_legal_moves(board);
                if legal.is_empty() {
                    if in_check(board, board.turn) {
                        Ok(Some((0, None)))
                    } else {
                        Ok(None)
                    }
                } else {
                    let mut best: Option<(usize, Move, ProofId)> = None;
                    let mut failed = false;
                    let mut err: Option<StopReason> = None;
                    for mv in legal {
                        let Some(&(_, sub_id)) = replies.iter().find(|(rm, _)| *rm == mv) else {
                            failed = true;
                            break;
                        };
                        let undo = board.make_move(mv);
                        let sub = verify_dag_covering_rec(
                            board,
                            sub_id,
                            dag,
                            attacker,
                            visiting,
                            memo,
                            ctl,
                            depth + 1,
                        );
                        board.unmake_move(mv, undo);
                        let sub_ub = match sub {
                            Ok(Some(v)) => v,
                            Ok(None) => {
                                failed = true;
                                break;
                            }
                            Err(e) => {
                                err = Some(e);
                                break;
                            }
                        };
                        let cand_ub = 1 + sub_ub;
                        if best.as_ref().is_none_or(|(b_ub, _, _)| cand_ub > *b_ub) {
                            best = Some((cand_ub, mv, sub_id));
                        }
                    }
                    if let Some(e) = err {
                        Err(e)
                    } else if failed {
                        Ok(None)
                    } else if let Some((b_ub, b_mv, b_id)) = best {
                        Ok(Some((b_ub, Some((b_mv, b_id)))))
                    } else {
                        Ok(None)
                    }
                }
            }
        }
    };
    visiting[idx] = false;
    let val = computed?;
    memo.insert(key, val);
    Ok(val.map(|(ub, _)| ub))
}

/// Integrated single-pass covering validation, current-board upper-bound
/// computation, and longest-line extraction on a [`ProofDag`] (Phase C-1).
pub fn verify_proof_dag_covering(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    ctl: &mut Control,
) -> Result<Option<VerifiedProof>, StopReason> {
    let start_nodes = ctl.nodes_used();
    let mut visiting = vec![false; dag.nodes.len()];
    let mut memo: HashMap<(ProofId, ExactBoardKey), CoveringMemoVal> = HashMap::new();
    let mut work = board.clone();
    let Some(upper_bound) = verify_dag_covering_rec(
        &mut work,
        dag.root,
        dag,
        attacker,
        &mut visiting,
        &mut memo,
        ctl,
        0,
    )?
    else {
        return Ok(None);
    };
    let mut pv = Vec::with_capacity(upper_bound);
    let mut cur_board = board.clone();
    let mut cur_id = dag.root;
    while pv.len() <= upper_bound {
        let Some(Some((_, next_step))) = memo.get(&(cur_id, ExactBoardKey::from_board(&cur_board)))
        else {
            break;
        };
        let Some((mv, next_id)) = next_step else {
            break;
        };
        pv.push(*mv);
        cur_board.make_move(*mv);
        cur_id = *next_id;
    }
    Ok(Some(VerifiedProof {
        upper_bound,
        pv,
        visited_nodes: ctl.nodes_used().saturating_sub(start_nodes),
    }))
}

type StrictVerifyEntry = (StrictHandEnvelope, usize, Option<(Move, ProofId)>);
type StrictVerifyOkMap = HashMap<(ProofId, BoardCoreKey), Vec<StrictVerifyEntry>>;

const MAX_DAG_HINTS: usize = 32_768;

#[allow(clippy::too_many_arguments)]
fn verify_dag_strict_rec(
    board: &mut Board,
    id: ProofId,
    dag: &ProofDag,
    attacker: Color,
    visiting: &mut [bool],
    ok_memo: &mut StrictVerifyOkMap,
    pv_steps: &mut HashMap<(ProofId, ExactBoardKey), Option<(Move, ProofId)>>,
    fail_memo: &mut HashSet<(ProofId, ExactBoardKey)>,
    mut hints: Option<&mut HashMap<ExactBoardKey, DagNodeHint>>,
    ctl: &mut Control,
    depth: usize,
    depth_capped: &mut bool,
) -> Result<Option<(StrictHandEnvelope, usize)>, StopReason> {
    if depth > MAX_VERIFY_DEPTH {
        *depth_capped = true;
        return Ok(None);
    }
    ctl.step()?;
    let idx = id.0 as usize;
    if idx >= dag.nodes.len() || visiting[idx] {
        return Ok(None);
    }
    let core_key = (id, BoardCoreKey::from_board(board));
    let cur_atk = pack_hand(board.hand(attacker));
    let cur_def = pack_hand(board.hand(attacker.opp()));
    if let Some(entries) = ok_memo.get(&core_key) {
        for &(env, ub, _) in entries {
            if env.covers(cur_atk, cur_def) {
                return Ok(Some((env, ub)));
            }
        }
    }
    let bkey = ExactBoardKey::from_board(board);
    if !fail_memo.is_empty() && fail_memo.contains(&(id, bkey)) {
        return Ok(None);
    }
    let cap_before = *depth_capped;
    visiting[idx] = true;
    let computed: Result<Option<StrictVerifyEntry>, StopReason> = match &dag.nodes[idx] {
        ProofDagNode::Mated => {
            if is_defend_mated(board, attacker) {
                Ok(Some((
                    StrictHandEnvelope::for_mated(board, attacker),
                    0,
                    None,
                )))
            } else {
                Ok(None)
            }
        }
        ProofDagNode::Attack { mv, child } => {
            if board.turn != attacker || !checking_moves(board).contains(mv) {
                Ok(None)
            } else {
                let undo = board.make_move(*mv);
                let sub = verify_dag_strict_rec(
                    board,
                    *child,
                    dag,
                    attacker,
                    visiting,
                    ok_memo,
                    pv_steps,
                    fail_memo,
                    hints.as_deref_mut(),
                    ctl,
                    depth + 1,
                    depth_capped,
                );
                board.unmake_move(*mv, undo);
                match sub {
                    Ok(Some((cenv, sub_ub))) => Ok(Some((
                        StrictHandEnvelope::for_attack(board, attacker, *mv, cenv),
                        1 + sub_ub,
                        Some((*mv, *child)),
                    ))),
                    Ok(None) => Ok(None),
                    Err(e) => Err(e),
                }
            }
        }
        ProofDagNode::Defend { replies } => {
            if board.turn != attacker.opp() {
                Ok(None)
            } else {
                let legal = defend_legal_moves(board);
                if legal.is_empty() || replies.len() != legal.len() {
                    Ok(None)
                } else {
                    let mut best: Option<(usize, Move, ProofId)> = None;
                    let mut envs: Vec<(Move, Option<Piece>, StrictHandEnvelope)> =
                        Vec::with_capacity(replies.len());
                    let mut failed = false;
                    let mut err: Option<StopReason> = None;
                    // Reject duplicate moves in `replies` up front (combined with
                    // `replies.len() == legal.len()`, deduplicated `legal`, and
                    // finding every `mv in legal`, this enforces an exact bijection).
                    for i in 0..replies.len() {
                        if replies[i + 1..].iter().any(|(m, _)| *m == replies[i].0) {
                            failed = true;
                            break;
                        }
                    }
                    if !failed {
                        for mv in legal {
                            let Some(&(_, sub_id)) = replies.iter().find(|(rm, _)| *rm == mv)
                            else {
                                failed = true;
                                break;
                            };
                            let captured = if mv.from.is_some() {
                                board.squares[mv.to as usize]
                            } else {
                                None
                            };
                            let undo = board.make_move(mv);
                            let sub = verify_dag_strict_rec(
                                board,
                                sub_id,
                                dag,
                                attacker,
                                visiting,
                                ok_memo,
                                pv_steps,
                                fail_memo,
                                hints.as_deref_mut(),
                                ctl,
                                depth + 1,
                                depth_capped,
                            );
                            board.unmake_move(mv, undo);
                            let (cenv, sub_ub) = match sub {
                                Ok(Some(v)) => v,
                                Ok(None) => {
                                    failed = true;
                                    break;
                                }
                                Err(e) => {
                                    err = Some(e);
                                    break;
                                }
                            };
                            envs.push((mv, captured, cenv));
                            let cand_ub = 1 + sub_ub;
                            if best.as_ref().is_none_or(|(b_ub, _, _)| cand_ub > *b_ub) {
                                best = Some((cand_ub, mv, sub_id));
                            }
                        }
                    }
                    if let Some(e) = err {
                        Err(e)
                    } else if failed {
                        Ok(None)
                    } else if let Some((b_ub, b_mv, b_id)) = best {
                        Ok(Some((
                            StrictHandEnvelope::for_defend(board, attacker, &envs),
                            b_ub,
                            Some((b_mv, b_id)),
                        )))
                    } else {
                        Ok(None)
                    }
                }
            }
        }
    };
    visiting[idx] = false;
    let val = computed?;
    if let (Some((_, ub, next_step)), Some(hmap)) = (val, hints) {
        if hmap.len() < MAX_DAG_HINTS || hmap.contains_key(&bkey) {
            let attack_move = match &dag.nodes[idx] {
                ProofDagNode::Attack { .. } => next_step.map(|(mv, _)| mv),
                _ => None,
            };
            hmap.entry(bkey)
                .and_modify(|cur| {
                    if ub < cur.exact_plies {
                        *cur = DagNodeHint {
                            exact_plies: ub,
                            proof_id: id,
                            attack_move,
                        };
                    }
                })
                .or_insert(DagNodeHint {
                    exact_plies: ub,
                    proof_id: id,
                    attack_move,
                });
        }
    }
    // Avoid caching a depth-cap failure as a permanent failure, so shallower
    // visits to the same `(ProofId, ExactBoardKey)` are not poisoned.
    match val {
        Some((env, ub, next_step)) => {
            pv_steps.insert((id, bkey), next_step);
            let slot = ok_memo.entry(core_key).or_default();
            if slot.len() < 16 {
                slot.push((env, ub, next_step));
            }
            Ok(Some((env, ub)))
        }
        None => {
            if *depth_capped == cap_before {
                fail_memo.insert((id, bkey));
            }
            Ok(None)
        }
    }
}

fn verify_dag_strict_impl(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    hints: Option<&mut DagHintMap>,
    ctl: &mut Control,
) -> Result<Option<VerifiedProof>, StopReason> {
    let mut ok_memo: StrictVerifyOkMap = HashMap::new();
    verify_dag_strict_with_ok_memo(board, dag, attacker, hints, &mut ok_memo, ctl)
}

fn verify_dag_strict_with_ok_memo(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    hints: Option<&mut DagHintMap>,
    ok_memo: &mut StrictVerifyOkMap,
    ctl: &mut Control,
) -> Result<Option<VerifiedProof>, StopReason> {
    let start_nodes = ctl.nodes_used();
    let mut visiting = vec![false; dag.nodes.len()];
    let mut pv_steps: HashMap<(ProofId, ExactBoardKey), Option<(Move, ProofId)>> = HashMap::new();
    let mut fail_memo: HashSet<(ProofId, ExactBoardKey)> = HashSet::new();
    let mut work = board.clone();
    let mut depth_capped = false;
    let Some((_, upper_bound)) = verify_dag_strict_rec(
        &mut work,
        dag.root,
        dag,
        attacker,
        &mut visiting,
        ok_memo,
        &mut pv_steps,
        &mut fail_memo,
        hints,
        ctl,
        0,
        &mut depth_capped,
    )?
    else {
        return Ok(None);
    };
    let mut pv = Vec::with_capacity(upper_bound);
    let mut cur_board = board.clone();
    let mut cur_id = dag.root;
    while pv.len() <= upper_bound {
        let bkey = ExactBoardKey::from_board(&cur_board);
        let next_step = if let Some(&step) = pv_steps.get(&(cur_id, bkey)) {
            step
        } else {
            let cur_atk = pack_hand(cur_board.hand(attacker));
            let cur_def = pack_hand(cur_board.hand(attacker.opp()));
            ok_memo
                .get(&(cur_id, BoardCoreKey::from_board(&cur_board)))
                .and_then(|entries| {
                    entries
                        .iter()
                        .find(|&&(env, _, _)| env.covers(cur_atk, cur_def))
                        .and_then(|&(_, _, step)| step)
                })
        };
        let Some((mv, next_id)) = next_step else {
            break;
        };
        pv.push(mv);
        cur_board.make_move(mv);
        cur_id = next_id;
    }
    Ok(Some(VerifiedProof {
        upper_bound,
        pv,
        visited_nodes: ctl.nodes_used().saturating_sub(start_nodes),
    }))
}

pub(crate) type DagHintMap = HashMap<ExactBoardKey, DagNodeHint>;

/// Integrated single-pass strict certificate verification, upper-bound
/// computation, and longest-line extraction on a [`ProofDag`]. Equivalent
/// to `check_proof_dag_for_controlled` + `verify_proof_dag_covering` in
/// one traversal.
pub fn verify_proof_dag_strict(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    ctl: &mut Control,
) -> Result<Option<VerifiedProof>, StopReason> {
    verify_dag_strict_impl(board, dag, attacker, None, ctl)
}

/// Integrated single-pass strict certificate verification, upper-bound /
/// PV extraction, and interior node hint indexing on a [`ProofDag`].
pub(crate) fn verify_and_index_proof_dag_strict(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    ctl: &mut Control,
) -> Result<Option<(VerifiedProof, DagHintMap)>, StopReason> {
    let mut hints = DagHintMap::new();
    match verify_dag_strict_impl(board, dag, attacker, Some(&mut hints), ctl)? {
        Some(vp) => Ok(Some((vp, hints))),
        None => Ok(None),
    }
}

/// Interior node hint indexed from a strictly verified [`ProofDag`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DagNodeHint {
    pub exact_plies: usize,
    pub proof_id: ProofId,
    pub attack_move: Option<Move>,
}

/// Traverse a verified [`ProofDag`] once from `board` under [`Control`] and
/// map every reachable [`ExactBoardKey`] to its forced-mate `exact_plies`,
/// `ProofId`, and (at attacker nodes) `attack_move` hint.
#[allow(dead_code)]
pub(crate) fn index_proof_dag_controlled(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    ctl: &mut Control,
) -> Result<Option<HashMap<ExactBoardKey, DagNodeHint>>, StopReason> {
    #[allow(clippy::too_many_arguments)]
    fn rec(
        board: &Board,
        id: ProofId,
        dag: &ProofDag,
        attacker: Color,
        visiting: &mut [bool],
        memo: &mut HashMap<(ProofId, ExactBoardKey), Option<usize>>,
        hints: &mut HashMap<ExactBoardKey, DagNodeHint>,
        ctl: &mut Control,
    ) -> Result<Option<usize>, StopReason> {
        ctl.step()?;
        let idx = id.0 as usize;
        if idx >= dag.nodes.len() || visiting[idx] {
            return Ok(None);
        }
        let bkey = ExactBoardKey::from_board(board);
        let mkey = (id, bkey);
        if let Some(&cached) = memo.get(&mkey) {
            return Ok(cached);
        }
        visiting[idx] = true;
        let computed: Result<Option<(usize, Option<Move>)>, StopReason> = match &dag.nodes[idx] {
            ProofDagNode::Mated => {
                if board.turn == attacker.opp()
                    && in_check(board, board.turn)
                    && legal_moves(board).is_empty()
                {
                    Ok(Some((0, None)))
                } else {
                    Ok(None)
                }
            }
            ProofDagNode::Attack { mv, child } => {
                if board.turn != attacker || !checking_moves(board).contains(mv) {
                    Ok(None)
                } else if let Some(sub) = rec(
                    &board.apply(*mv),
                    *child,
                    dag,
                    attacker,
                    visiting,
                    memo,
                    hints,
                    ctl,
                )? {
                    Ok(Some((1 + sub, Some(*mv))))
                } else {
                    Ok(None)
                }
            }
            ProofDagNode::Defend { replies } => {
                if board.turn != attacker.opp() {
                    Ok(None)
                } else {
                    let legal = legal_moves(board);
                    if legal.is_empty() {
                        if in_check(board, board.turn) {
                            Ok(Some((0, None)))
                        } else {
                            Ok(None)
                        }
                    } else if replies.len() != legal.len() {
                        Ok(None)
                    } else {
                        let mut max_sub = 0usize;
                        let mut seen = Vec::with_capacity(replies.len());
                        let mut ok = true;
                        for (mv, sub_id) in replies {
                            if !legal.contains(mv) || seen.contains(mv) {
                                ok = false;
                                break;
                            }
                            seen.push(*mv);
                            let Some(sub) = rec(
                                &board.apply(*mv),
                                *sub_id,
                                dag,
                                attacker,
                                visiting,
                                memo,
                                hints,
                                ctl,
                            )?
                            else {
                                ok = false;
                                break;
                            };
                            if sub > max_sub {
                                max_sub = sub;
                            }
                        }
                        if ok {
                            Ok(Some((1 + max_sub, None)))
                        } else {
                            Ok(None)
                        }
                    }
                }
            }
        };
        visiting[idx] = false;
        let res = computed?;
        let exact = res.map(|(p, mv)| {
            hints
                .entry(bkey)
                .and_modify(|cur| {
                    if p < cur.exact_plies {
                        *cur = DagNodeHint {
                            exact_plies: p,
                            proof_id: id,
                            attack_move: mv,
                        };
                    }
                })
                .or_insert(DagNodeHint {
                    exact_plies: p,
                    proof_id: id,
                    attack_move: mv,
                });
            p
        });
        memo.insert(mkey, exact);
        Ok(exact)
    }

    let mut visiting = vec![false; dag.nodes.len()];
    let mut memo = HashMap::new();
    let mut hints = HashMap::new();
    match rec(
        board,
        dag.root,
        dag,
        attacker,
        &mut visiting,
        &mut memo,
        &mut hints,
        ctl,
    )? {
        Some(_) => Ok(Some(hints)),
        None => Ok(None),
    }
}

/// Copy a rooted sub-DAG from `src` (`src_id`) into `out`, preserving node
/// sharing via `map` and rejecting out-of-bounds or cyclic `ProofId`s.
pub(crate) fn copy_subdag_into(
    src: &ProofDag,
    src_id: ProofId,
    out: &mut ProofDag,
    map: &mut HashMap<ProofId, ProofId>,
    local_visiting: &mut std::collections::HashSet<ProofId>,
    ctl: &mut Control,
) -> Result<Option<ProofId>, StopReason> {
    let mut map_tracker = HashMemTracker::from_cap::<(ProofId, ProofId)>(map.capacity());
    let mut no_budget =
        |_out: &ProofDag, _map_bytes: usize, _lv_bytes: usize, _temp: usize, _add: usize| Ok(());
    copy_subdag_into_budgeted(
        src,
        src_id,
        out,
        map,
        &mut map_tracker,
        local_visiting,
        ctl,
        &mut no_budget,
    )
}

#[inline]
pub(crate) fn hash_buckets_for_cap(cap: usize) -> usize {
    if cap == 0 {
        0
    } else if cap <= 3 {
        4
    } else {
        cap.saturating_mul(8).div_ceil(7).next_power_of_two().max(4)
    }
}

#[inline]
pub(crate) fn hash_bucket_bytes<T>(buckets: usize) -> usize {
    if buckets == 0 {
        return 0;
    }
    let elem_bytes = buckets.saturating_mul(std::mem::size_of::<T>());
    let ctrl_and_pad = buckets
        .saturating_add(32)
        .saturating_add(std::mem::align_of::<T>());
    elem_bytes.saturating_add(ctrl_and_pad)
}

#[inline]
pub(crate) fn hash_physical_bytes<T>(cap: usize) -> usize {
    hash_bucket_bytes::<T>(hash_buckets_for_cap(cap))
}

#[inline]
pub(crate) fn hash_growth_peak_bytes_with_hwm<T>(
    len: usize,
    cap: usize,
    hwm_bytes: usize,
) -> usize {
    if cap == 0 && hwm_bytes == 0 {
        hash_bucket_bytes::<T>(4)
    } else if len >= cap {
        let cur_from_cap = hash_bucket_bytes::<T>(hash_buckets_for_cap(cap));
        let cur_bytes = hwm_bytes.max(cur_from_cap);
        cur_bytes.saturating_mul(2)
    } else {
        0
    }
}

/// Monotonic high-water mark tracker for `HashMap` / `HashSet` physical
/// bucket allocations. Never decreases on `remove()` (covering hashbrown
/// tombstones and retained buckets), and only resets/shrinks when a table is
/// replaced or explicitly shrunk.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct HashMemTracker {
    hwm_bytes: usize,
}

impl HashMemTracker {
    #[inline]
    pub(crate) fn new() -> Self {
        Self { hwm_bytes: 0 }
    }

    #[inline]
    pub(crate) fn from_cap<T>(cap: usize) -> Self {
        Self {
            hwm_bytes: hash_physical_bytes::<T>(cap),
        }
    }

    #[inline]
    pub(crate) fn bytes(&self) -> usize {
        self.hwm_bytes
    }

    #[inline]
    pub(crate) fn observe<T>(&mut self, cap: usize) -> usize {
        let cur = hash_physical_bytes::<T>(cap);
        if cur > self.hwm_bytes {
            self.hwm_bytes = cur;
        }
        self.hwm_bytes
    }

    #[inline]
    pub(crate) fn growth_peak<T>(&self, len: usize, cap: usize) -> usize {
        hash_growth_peak_bytes_with_hwm::<T>(len, cap, self.hwm_bytes)
    }

    #[inline]
    pub(crate) fn reset(&mut self) {
        self.hwm_bytes = 0;
    }

    #[inline]
    pub(crate) fn set_after_shrink<T>(&mut self, cap: usize) {
        self.hwm_bytes = hash_physical_bytes::<T>(cap);
    }
}

#[inline]
fn vec_growth_peak_bytes<T>(len: usize, cap: usize) -> usize {
    if len == cap {
        cap.max(4)
            .saturating_mul(2)
            .saturating_mul(std::mem::size_of::<T>())
    } else {
        0
    }
}

/// Budget-aware variant of [`copy_subdag_into`] that invokes
/// `reserve(out, map_hwm_bytes, lv_hwm_bytes, temp_bytes, additional_bytes)`
/// before every allocation/growth and reconciles with `additional_bytes == 0` afterward.
#[allow(clippy::too_many_arguments)]
pub(crate) fn copy_subdag_into_budgeted<F>(
    src: &ProofDag,
    src_id: ProofId,
    out: &mut ProofDag,
    map: &mut HashMap<ProofId, ProofId>,
    map_tracker: &mut HashMemTracker,
    local_visiting: &mut std::collections::HashSet<ProofId>,
    ctl: &mut Control,
    reserve: &mut F,
) -> Result<Option<ProofId>, StopReason>
where
    F: FnMut(&ProofDag, usize, usize, usize, usize) -> Result<(), StopReason>,
{
    let mut lv_tracker = HashMemTracker::from_cap::<ProofId>(local_visiting.capacity());
    copy_subdag_into_budgeted_rec(
        src,
        src_id,
        out,
        map,
        map_tracker,
        local_visiting,
        &mut lv_tracker,
        0,
        ctl,
        reserve,
    )
}

#[allow(clippy::too_many_arguments)]
fn copy_subdag_into_budgeted_rec<F>(
    src: &ProofDag,
    src_id: ProofId,
    out: &mut ProofDag,
    map: &mut HashMap<ProofId, ProofId>,
    map_tracker: &mut HashMemTracker,
    local_visiting: &mut std::collections::HashSet<ProofId>,
    lv_tracker: &mut HashMemTracker,
    temp_bytes: usize,
    ctl: &mut Control,
    reserve: &mut F,
) -> Result<Option<ProofId>, StopReason>
where
    F: FnMut(&ProofDag, usize, usize, usize, usize) -> Result<(), StopReason>,
{
    ctl.step()?;
    if src_id == ProofDag::MATED_ID {
        return Ok(Some(ProofDag::MATED_ID));
    }
    if let Some(&mapped) = map.get(&src_id) {
        return Ok(Some(mapped));
    }
    if local_visiting.contains(&src_id) {
        return Ok(None);
    }
    let lv_growth =
        lv_tracker.growth_peak::<ProofId>(local_visiting.len(), local_visiting.capacity());
    reserve(
        out,
        map_tracker.bytes(),
        lv_tracker.bytes(),
        temp_bytes,
        lv_growth,
    )?;
    local_visiting.insert(src_id);
    lv_tracker.observe::<ProofId>(local_visiting.capacity());
    reserve(out, map_tracker.bytes(), lv_tracker.bytes(), temp_bytes, 0)?;

    let Some(node) = src.nodes.get(src_id.0 as usize) else {
        local_visiting.remove(&src_id);
        return Ok(None);
    };
    let res = match node {
        ProofDagNode::Mated => Ok(Some(ProofDag::MATED_ID)),
        ProofDagNode::Attack { mv, child } => {
            match copy_subdag_into_budgeted_rec(
                src,
                *child,
                out,
                map,
                map_tracker,
                local_visiting,
                lv_tracker,
                temp_bytes,
                ctl,
                reserve,
            )? {
                Some(mapped_child) => {
                    let add_node = vec_growth_peak_bytes::<ProofDagNode>(
                        out.nodes.len(),
                        out.nodes.capacity(),
                    );
                    reserve(
                        out,
                        map_tracker.bytes(),
                        lv_tracker.bytes(),
                        temp_bytes,
                        add_node,
                    )?;
                    let pid = out.add_attack(*mv, mapped_child);
                    reserve(out, map_tracker.bytes(), lv_tracker.bytes(), temp_bytes, 0)?;
                    Ok(Some(pid))
                }
                None => Ok(None),
            }
        }
        ProofDagNode::Defend { replies } => {
            let req_replies_bytes = replies
                .len()
                .saturating_mul(std::mem::size_of::<(Move, ProofId)>());
            reserve(
                out,
                map_tracker.bytes(),
                lv_tracker.bytes(),
                temp_bytes,
                req_replies_bytes,
            )?;
            let mut out_replies = Vec::with_capacity(replies.len());
            let actual_replies_bytes = out_replies
                .capacity()
                .saturating_mul(std::mem::size_of::<(Move, ProofId)>());
            let child_temp_bytes = temp_bytes.saturating_add(actual_replies_bytes);
            reserve(
                out,
                map_tracker.bytes(),
                lv_tracker.bytes(),
                child_temp_bytes,
                0,
            )?;
            let mut ok = true;
            for &(mv, cid) in replies {
                match copy_subdag_into_budgeted_rec(
                    src,
                    cid,
                    out,
                    map,
                    map_tracker,
                    local_visiting,
                    lv_tracker,
                    child_temp_bytes,
                    ctl,
                    reserve,
                )? {
                    Some(mapped_cid) => out_replies.push((mv, mapped_cid)),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                let add_node =
                    vec_growth_peak_bytes::<ProofDagNode>(out.nodes.len(), out.nodes.capacity());
                reserve(
                    out,
                    map_tracker.bytes(),
                    lv_tracker.bytes(),
                    child_temp_bytes,
                    add_node,
                )?;
                let pid = out.add_defend(out_replies);
                reserve(out, map_tracker.bytes(), lv_tracker.bytes(), temp_bytes, 0)?;
                Ok(Some(pid))
            } else {
                drop(out_replies);
                reserve(out, map_tracker.bytes(), lv_tracker.bytes(), temp_bytes, 0)?;
                Ok(None)
            }
        }
    };
    local_visiting.remove(&src_id);
    if let Ok(Some(mapped)) = res {
        let map_growth = if !map.contains_key(&src_id) {
            map_tracker.growth_peak::<(ProofId, ProofId)>(map.len(), map.capacity())
        } else {
            0
        };
        reserve(
            out,
            map_tracker.bytes(),
            lv_tracker.bytes(),
            temp_bytes,
            map_growth,
        )?;
        map.insert(src_id, mapped);
        map_tracker.observe::<(ProofId, ProofId)>(map.capacity());
        reserve(out, map_tracker.bytes(), lv_tracker.bytes(), temp_bytes, 0)?;
    }
    res
}

fn hand_index(kind: PieceKind) -> Option<usize> {
    match kind {
        PieceKind::Pawn => Some(HandKind::Pawn as usize),
        PieceKind::Lance => Some(HandKind::Lance as usize),
        PieceKind::Knight => Some(HandKind::Knight as usize),
        PieceKind::Silver => Some(HandKind::Silver as usize),
        PieceKind::Gold => Some(HandKind::Gold as usize),
        PieceKind::Bishop => Some(HandKind::Bishop as usize),
        PieceKind::Rook => Some(HandKind::Rook as usize),
        _ => None,
    }
}

/// Attacker hand requirement of a [`ProofDag`] (minimum pieces needed in hand
/// along any path from `board`), rejecting cycles and out-of-bounds references.
pub fn dag_attacker_hand_requirement_controlled(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    ctl: &mut Control,
) -> Result<[u8; 7], StopReason> {
    let start = *board.hand(attacker);
    let mut need = [0u8; 7];
    let mut visiting = vec![false; dag.nodes.len()];
    let mut seen: HashSet<(ProofId, ExactBoardKey)> = HashSet::new();

    #[allow(clippy::too_many_arguments)]
    fn walk(
        board: &Board,
        id: ProofId,
        dag: &ProofDag,
        attacker: Color,
        start: &[u8; 7],
        need: &mut [u8; 7],
        visiting: &mut [bool],
        seen: &mut HashSet<(ProofId, ExactBoardKey)>,
        ctl: &mut Control,
    ) -> Result<(), StopReason> {
        ctl.step()?;
        let idx = id.0 as usize;
        if idx >= dag.nodes.len() || visiting[idx] {
            return Ok(());
        }
        let key = (id, ExactBoardKey::from_board(board));
        if !seen.insert(key) {
            return Ok(());
        }
        visiting[idx] = true;
        let res = match &dag.nodes[idx] {
            ProofDagNode::Mated => Ok(()),
            ProofDagNode::Attack { mv, child } => {
                if mv.from.is_none() {
                    if let Some(kind) = mv.drop_kind {
                        if let Some(i) = hand_index(kind) {
                            let in_hand = board.hand(attacker)[i] as i32;
                            let required = (start[i] as i32 - in_hand + 1).max(0) as u8;
                            if required > need[i] {
                                need[i] = required;
                            }
                        }
                    }
                }
                walk(
                    &board.apply(*mv),
                    *child,
                    dag,
                    attacker,
                    start,
                    need,
                    visiting,
                    seen,
                    ctl,
                )
            }
            ProofDagNode::Defend { replies } => {
                for (mv, sub) in replies {
                    walk(
                        &board.apply(*mv),
                        *sub,
                        dag,
                        attacker,
                        start,
                        need,
                        visiting,
                        seen,
                        ctl,
                    )?;
                }
                Ok(())
            }
        };
        visiting[idx] = false;
        res
    }

    walk(
        board,
        dag.root,
        dag,
        attacker,
        &start,
        &mut need,
        &mut visiting,
        &mut seen,
        ctl,
    )?;
    Ok(need)
}

/// Outcome of a controlled [`ProofDag`] build (Phase C-1).
#[derive(Debug)]
pub struct DagBuildOutcome {
    pub dag: Option<ProofDag>,
    pub nodes_used: u64,
    pub cancelled: bool,
    pub stop_reason: Option<StopReason>,
    pub stats: BuildStats,
}

/// Build an arena-backed [`ProofDag`] directly via bounded AND/OR search
/// using `ExactBoardKey` (zero `to_sfen()` allocations, zero tree cloning).
pub fn build_proof_dag_for_with_control(
    board: &Board,
    attacker: Color,
    max_plies: usize,
    ctl: &mut Control,
) -> DagBuildOutcome {
    struct DagBuilder<'a, 'b> {
        attacker: Color,
        dag: ProofDag,
        memo: HashMap<(ExactBoardKey, usize), Option<ProofId>>,
        ctl: &'a mut Control<'b>,
        build_calls: u64,
        memo_hits: u64,
        movegen_ns: u64,
        key_ns: u64,
    }

    impl<'a, 'b> DagBuilder<'a, 'b> {
        fn build(&mut self, board: &Board, plies_left: usize) -> Option<ProofId> {
            if self.ctl.step().is_err() {
                return None;
            }
            self.build_calls += 1;
            let t_k = Instant::now();
            let key = (ExactBoardKey::from_board(board), plies_left);
            if let Some(&hit) = self.memo.get(&key) {
                self.key_ns += t_k.elapsed().as_nanos() as u64;
                self.memo_hits += 1;
                return hit;
            }
            self.key_ns += t_k.elapsed().as_nanos() as u64;
            let res = self.build_uncached(board, plies_left);
            if self.ctl.stop_reason().is_some() {
                return None;
            }
            let t_ins = Instant::now();
            self.memo.insert(key, res);
            self.key_ns += t_ins.elapsed().as_nanos() as u64;
            res
        }

        fn build_uncached(&mut self, board: &Board, plies_left: usize) -> Option<ProofId> {
            if board.turn == self.attacker {
                if plies_left == 0 {
                    return None;
                }
                let t_mg = Instant::now();
                let checks = checking_moves(board);
                self.movegen_ns += t_mg.elapsed().as_nanos() as u64;
                for mv in checks {
                    let next = board.apply(mv);
                    if let Some(child) = self.build(&next, plies_left - 1) {
                        return Some(self.dag.add_attack(mv, child));
                    }
                }
                None
            } else {
                let t_mg = Instant::now();
                let legal = legal_moves(board);
                if legal.is_empty() {
                    let mated = in_check(board, board.turn);
                    self.movegen_ns += t_mg.elapsed().as_nanos() as u64;
                    return if mated {
                        Some(ProofDag::MATED_ID)
                    } else {
                        None
                    };
                }
                self.movegen_ns += t_mg.elapsed().as_nanos() as u64;
                if plies_left == 0 {
                    return None;
                }
                let mut replies = Vec::with_capacity(legal.len());
                for mv in legal {
                    let next = board.apply(mv);
                    let sub = self.build(&next, plies_left - 1)?;
                    replies.push((mv, sub));
                }
                Some(self.dag.add_defend(replies))
            }
        }
    }

    let start_nodes = ctl.nodes_used();
    let mut builder = DagBuilder {
        attacker,
        dag: ProofDag::new(),
        memo: HashMap::new(),
        ctl,
        build_calls: 0,
        memo_hits: 0,
        movegen_ns: 0,
        key_ns: 0,
    };
    let root_opt = builder.build(board, max_plies);
    let stop_reason = builder.ctl.stop_reason();
    let cancelled = matches!(
        stop_reason,
        Some(StopReason::Cancelled | StopReason::Deadline)
    );
    let nodes_used = builder.ctl.nodes_used().saturating_sub(start_nodes);
    let stats = BuildStats {
        build_calls: builder.build_calls,
        memo_hits: builder.memo_hits,
        clone_calls: 0,
        clone_nodes: 0,
        clone_us: 0,
        movegen_us: builder.movegen_ns / 1000,
        sfen_key_us: builder.key_ns / 1000,
    };
    let dag = if stop_reason.is_some() {
        None
    } else {
        root_opt.map(|root| {
            builder.dag.set_root(root);
            builder.dag
        })
    };
    DagBuildOutcome {
        dag,
        nodes_used,
        cancelled,
        stop_reason,
        stats,
    }
}

/// Wrap `ProofDag` cleanly for shared storage across caches.
pub type SharedProofDag = Arc<ProofDag>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn move_key(mv: Move) -> (Option<u8>, u8, bool, Option<u8>) {
        (mv.from, mv.to, mv.promote, mv.drop_kind.map(|k| k as u8))
    }

    #[test]
    fn defend_legal_moves_and_is_defend_mated_match_legal_moves_across_edge_cases() {
        let cases = [
            // Single-king sliding check with rich defender interpositions (after z147 check)
            ("9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1", true),
            // Double check (sliding Rook + Knight)
            ("4k4/9/3N5/9/4R4/9/9/9/9 w Gp 1", false),
            // Pinned defender piece + promotion zone captures/interpositions
            ("4k4/4r4/9/4R4/9/9/9/9/4B4 w GSp 1", false),
            // Sougyoku where defender pawn drop interposition would be uchifuzume on attacker king
            ("4k4/9/9/4R4/9/4K4/3ggg3/9/9 w p 1", false),
            // Sougyoku normal check
            ("4k4/9/4G4/9/9/9/9/9/4K4 w 2g2s2p 1", false),
            // Mated position
            ("4k4/4G4/4P4/9/9/9/9/9/9 w - 1", false),
            // Non-check defender position
            ("4k4/9/9/9/9/9/9/9/4K4 w Gp 1", false),
            // Kingless defender (malformed / synthetic)
            ("9/9/9/9/4R4/9/9/9/4K4 w Gp 1", false),
        ];

        for (sfen, expand_checks) in cases {
            let root = Board::from_sfen(sfen).unwrap();
            let mut boards = vec![root.clone()];
            if expand_checks {
                for mv in checking_moves(&root) {
                    boards.push(root.apply(mv));
                }
            }
            for b in boards {
                let expected: Vec<Move> = legal_moves(&b);
                let actual: Vec<Move> = defend_legal_moves(&b);

                // Exact set equality and zero duplicates in `defend_legal_moves`.
                let exp_set: BTreeSet<_> = expected.iter().copied().map(move_key).collect();
                let act_set: BTreeSet<_> = actual.iter().copied().map(move_key).collect();
                assert_eq!(
                    actual.len(),
                    act_set.len(),
                    "defend_legal_moves must not contain duplicates on {}",
                    b.to_sfen()
                );
                assert_eq!(
                    act_set,
                    exp_set,
                    "defend_legal_moves diverged from legal_moves on {}",
                    b.to_sfen()
                );

                for attacker in [Color::Black, Color::White] {
                    let expected_mated =
                        b.turn == attacker.opp() && in_check(&b, b.turn) && expected.is_empty();
                    assert_eq!(
                        is_defend_mated(&b, attacker),
                        expected_mated,
                        "is_defend_mated diverged on {} (attacker={attacker:?})",
                        b.to_sfen()
                    );
                }
            }
        }
    }

    #[test]
    fn verify_dag_strict_reconstructs_full_pv_even_when_ok_memo_is_saturated_at_16() {
        // 3-ply strict mate (toybox_01).
        let board = Board::from_sfen("3sks3/9/4+P4/9/9/+B8/9/9/9 b S2rb4gs4n4l17p 1").unwrap();
        let mut build_ctl = Control::new(None, None, Some(200_000));
        let dag = build_proof_dag_for_with_control(&board, Color::Black, 3, &mut build_ctl)
            .dag
            .expect("3-ply mate must build ProofDag");

        // Pre-saturate `ok_memo` for `(dag.root, BoardCoreKey)` with 16 distinct
        // non-covering exact envelopes so the 17th entry cannot be pushed into `ok_memo`.
        let mut ok_memo: StrictVerifyOkMap = HashMap::new();
        let core_key = (dag.root, BoardCoreKey::from_board(&board));
        let mut dummy_entries = Vec::with_capacity(16);
        for i in 1..=16u8 {
            let mut b_other = board.clone();
            b_other.hand_black[0] = i; // distinct pawn count, not covering `board` (0 pawns)
            b_other.hand_white[0] = i;
            dummy_entries.push((StrictHandEnvelope::exact(&b_other, Color::Black), 99, None));
        }
        ok_memo.insert(core_key, dummy_entries);

        let mut ctl = Control::unlimited();
        let vp = verify_dag_strict_with_ok_memo(
            &board,
            &dag,
            Color::Black,
            None,
            &mut ok_memo,
            &mut ctl,
        )
        .expect("verification must not stop")
        .expect("proof must verify");

        assert_eq!(vp.upper_bound, 3);
        assert_eq!(
            vp.pv.len(),
            3,
            "PV reconstruction must not truncate when ok_memo reaches its 16-entry cap"
        );
    }
}
