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
use crate::movegen::{checking_moves, in_check, legal_moves};
use crate::piece::Color;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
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
    let Some((upper_bound, mut rev_pv)) =
        verify_covering_rec(board, proof, attacker, ctl)?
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
) -> Result<Option<(usize, Vec<Move>)>, StopReason> {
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
                verify_covering_rec(&board.apply(*mv), child, attacker, ctl)?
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
                    verify_covering_rec(&board.apply(mv), sub, attacker, ctl)?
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
pub fn build_proof_with_budget(
    board: &Board,
    max_plies: usize,
    budget: u64,
) -> Option<Proof> {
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
