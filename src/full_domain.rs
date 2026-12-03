//! Full-domain (exhaustive) verification, separated from the budget-bounded
//! composition check (REQ-005: 全域検証と慣習的評価の分離).
//!
//! The exhaustive game oracle ([`crate::oracle`]) enumerates the whole
//! reachable tsume graph, so results here are sound claims (bounded only by
//! the node `cap`), unlike the budget-bounded alternative checking in
//! `derive_sakui`.

use crate::board::Board;
use crate::movegen::checking_moves;
use crate::oracle::{oracle_solve, oracle_solve_as, OracleVerdict};

/// Exhaustive first-move uniqueness (REQ-005: 初手余詰を手数無制限で検証).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstMoveUniqueness {
    /// Exactly one mating first move.
    Unique,
    /// Two or more mating first moves (初手余詰).
    Multiple,
    /// No mating first move (not a mate problem).
    NoMate,
    /// The exhaustive oracle exceeded its node cap.
    Unknown,
}

/// Determine, exhaustively, whether the root has a unique mating first move.
///
/// `Unique` is a sound claim of no first-move side solution: the oracle
/// completed over the whole reachable game graph (within `cap`) and exactly
/// one checking first move still forces mate against every defence.
pub fn first_move_uniqueness(board: &Board, cap: usize) -> FirstMoveUniqueness {
    let (root_verdict, _) = oracle_solve(board, cap);
    if !matches!(root_verdict, OracleVerdict::Mate(_)) {
        return match root_verdict {
            OracleVerdict::NoMate => FirstMoveUniqueness::NoMate,
            OracleVerdict::Unknown => FirstMoveUniqueness::Unknown,
            OracleVerdict::Mate(_) => unreachable!(),
        };
    }
    let attacker = board.turn;
    let mut mating = 0usize;
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        match oracle_solve_as(&child, attacker, cap).0 {
            OracleVerdict::Mate(_) => mating += 1,
            OracleVerdict::NoMate => {}
            OracleVerdict::Unknown => return FirstMoveUniqueness::Unknown,
        }
    }
    match mating {
        0 => FirstMoveUniqueness::NoMate,
        1 => FirstMoveUniqueness::Unique,
        _ => FirstMoveUniqueness::Multiple,
    }
}
