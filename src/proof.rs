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

fn check(board: &Board, proof: &Proof, attacker: Color) -> bool {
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
            check(&board.apply(*mv), child, attacker)
        }
        Proof::Defend { replies } => {
            if board.turn != attacker.opp() {
                return false;
            }
            let legal = legal_moves(board);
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
                if !check(&board.apply(*mv), sub, attacker) {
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
    let mut builder = Builder {
        attacker: board.turn,
        memo: HashMap::new(),
        budget,
    };
    builder.build(board, max_plies)
}

struct Builder {
    attacker: Color,
    memo: HashMap<(String, usize), Option<Proof>>,
    budget: u64,
}

impl Builder {
    fn build(&mut self, board: &Board, plies_left: usize) -> Option<Proof> {
        if self.budget == 0 {
            return None;
        }
        self.budget -= 1;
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
