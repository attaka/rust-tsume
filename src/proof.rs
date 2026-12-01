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
use crate::movegen::{checking_moves, in_check, legal_moves};
use crate::piece::Color;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Cancellation control shared by the checker and the builder
/// (Phase 0.1-3): a stop flag and a deadline, polled at a fixed
/// interval of recursive calls rather than only before the start.
pub struct CancelCtl<'a> {
    stop: Option<&'a AtomicBool>,
    deadline: Option<Instant>,
    calls: u64,
    cancelled: bool,
}

impl<'a> CancelCtl<'a> {
    pub fn new(stop: Option<&'a AtomicBool>, deadline: Option<Instant>) -> CancelCtl<'a> {
        CancelCtl {
            stop,
            deadline,
            calls: 0,
            cancelled: false,
        }
    }

    /// Poll the stop conditions; call on every recursive step.
    /// Returns true once cancellation has been requested.
    fn poll(&mut self) -> bool {
        if self.cancelled {
            return true;
        }
        self.calls += 1;
        if self.calls == 1 || self.calls % 1024 == 0 {
            if let Some(s) = self.stop {
                if s.load(Ordering::Relaxed) {
                    self.cancelled = true;
                }
            }
            if let Some(d) = self.deadline {
                if Instant::now() >= d {
                    self.cancelled = true;
                }
            }
        }
        self.cancelled
    }

    pub fn was_cancelled(&self) -> bool {
        self.cancelled
    }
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
    let mut ctl = CancelCtl::new(stop, deadline);
    let ok = check_ctl(board, proof, attacker, &mut ctl, false);
    if ctl.was_cancelled() {
        None
    } else {
        Some(ok)
    }
}

fn check(board: &Board, proof: &Proof, attacker: Color) -> bool {
    let mut ctl = CancelCtl::new(None, None);
    check_ctl(board, proof, attacker, &mut ctl, false)
}

/// Covering validation (Phase 0.1-5): like [`check_proof_for`],
/// but a `Defend` node passes when every *currently legal*
/// defence has a stored sub-certificate -- stored replies that
/// are illegal at this board (for example interpositions the
/// defender can no longer drop) are skipped, not verified. A
/// `Defend` node whose current legal set is empty passes when
/// the defender is in check (mated without a move). Attacker
/// moves and `Mated` leaves are verified against the current
/// board exactly as in the strict checker, so a stored move
/// whose legality changed -- notably a pawn drop that became
/// uchifuzume -- still fails.
///
/// Soundness: reuse sites establish that the board squares are
/// identical and the defender's hand is component-wise no larger
/// than at proof time; along any stored line both hands evolve
/// identically, so at every node the current legal defences are
/// a subset of the defences the tree was built against.
pub fn check_proof_covering(board: &Board, proof: &Proof, attacker: Color) -> bool {
    let mut ctl = CancelCtl::new(None, None);
    check_ctl(board, proof, attacker, &mut ctl, true)
}

fn check_ctl(
    board: &Board,
    proof: &Proof,
    attacker: Color,
    ctl: &mut CancelCtl,
    covering: bool,
) -> bool {
    if ctl.poll() {
        return false;
    }
    match proof {
        Proof::Mated => {
            board.turn == attacker.opp()
                && in_check(board, board.turn)
                && legal_moves(board).is_empty()
        }
        Proof::Attack { mv, child } => {
            if board.turn != attacker {
                return false;
            }
            if !checking_moves(board).contains(mv) {
                return false;
            }
            check_ctl(&board.apply(*mv), child, attacker, ctl, covering)
        }
        Proof::Defend { replies } => {
            if board.turn != attacker.opp() {
                return false;
            }
            let legal = legal_moves(board);
            if covering {
                if legal.is_empty() {
                    // No defence exists now: sound only as a mate.
                    return in_check(board, board.turn);
                }
                // Every current legal defence must be covered by
                // a stored reply whose sub-certificate verifies.
                // (With duplicate stored replies the first match
                // decides; failure is conservative.)
                for mv in &legal {
                    let Some((_, sub)) = replies.iter().find(|(rm, _)| rm == mv) else {
                        return false;
                    };
                    if !check_ctl(&board.apply(*mv), sub, attacker, ctl, true) {
                        return false;
                    }
                }
                return true;
            }
            if legal.is_empty() || replies.len() != legal.len() {
                return false;
            }
            // Every legal defence must be present exactly once, and
            // each sub-certificate must verify. (Move equality is on
            // the full move data, and positions are re-derived by
            // applying moves to the actual board.)
            let mut seen: Vec<Move> = Vec::with_capacity(replies.len());
            for (mv, sub) in replies {
                if !legal.contains(mv) || seen.contains(mv) {
                    return false;
                }
                seen.push(*mv);
                if !check_ctl(&board.apply(*mv), sub, attacker, ctl, false) {
                    return false;
                }
            }
            true
        }
    }
}

/// Number of plies (moves) in the longest certified line.
pub fn proof_plies(proof: &Proof) -> usize {
    match proof {
        Proof::Mated => 0,
        Proof::Attack { child, .. } => 1 + proof_plies(child),
        Proof::Defend { replies } => {
            1 + replies
                .iter()
                .map(|(_, sub)| proof_plies(sub))
                .max()
                .unwrap_or(0)
        }
    }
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

/// Outcome of a controlled build: the certificate (if found), the
/// number of nodes actually consumed (Phase 0.1-3: callers charge
/// this, not the full allowance), and whether the build stopped
/// early on cancellation.
#[derive(Debug)]
pub struct BuildOutcome {
    pub proof: Option<Proof>,
    pub nodes_used: u64,
    pub cancelled: bool,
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
    let mut builder = Builder {
        attacker,
        memo: HashMap::new(),
        budget,
        ctl: CancelCtl::new(stop, deadline),
        spent: 0,
    };
    let proof = builder.build(board, max_plies);
    BuildOutcome {
        proof,
        nodes_used: builder.spent,
        cancelled: builder.ctl.was_cancelled(),
    }
}

struct Builder<'a> {
    attacker: Color,
    memo: HashMap<(String, usize), Option<Proof>>,
    budget: u64,
    ctl: CancelCtl<'a>,
    spent: u64,
}

impl<'a> Builder<'a> {
    fn build(&mut self, board: &Board, plies_left: usize) -> Option<Proof> {
        if self.budget == 0 {
            return None;
        }
        self.budget -= 1;
        self.spent += 1;
        if self.ctl.poll() {
            return None;
        }
        let key = (board.to_sfen(), plies_left);
        if let Some(hit) = self.memo.get(&key) {
            return hit.clone();
        }
        let result = self.build_uncached(board, plies_left);
        self.memo.insert(key, result.clone());
        result
    }

    fn build_uncached(&mut self, board: &Board, plies_left: usize) -> Option<Proof> {
        if board.turn == self.attacker {
            if plies_left == 0 {
                return None;
            }
            for mv in checking_moves(board) {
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
            let legal = legal_moves(board);
            if legal.is_empty() {
                return if in_check(board, board.turn) {
                    Some(Proof::Mated)
                } else {
                    None
                };
            }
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
