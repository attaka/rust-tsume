//! Full-domain (exhaustive) verification, separated from the budget-bounded
//! composition check (REQ-005: 全域検証と慣習的評価の分離).
//!
//! The exhaustive game oracle ([`crate::oracle`]) enumerates the whole
//! reachable tsume graph, so results here are sound claims (bounded only by
//! the node `cap`), unlike the budget-bounded alternative checking in
//! `derive_sakui`.
//!
//! # Game semantics presupposed
//! The oracle models tsume as a finite reachability game over a *positional*
//! state key (board squares + hands + side to move); history is not part of
//! the key. Mate is the least fixed point: a cycle (repetition / sennichite)
//! is a defender escape, hence `NoMate`. This is a working model, not a
//! formally verified one — agreement with the shogi rules rests on
//! differential tests, and the GHI/千日手 treatment is a known open item,
//! not a proven property.

use crate::board::Board;
use crate::movegen::checking_moves;
use crate::oracle::{oracle_solve_as, OracleVerdict};

/// Strict first-move uniqueness, determined exhaustively (REQ-005:
/// 初手余詰を手数無制限で検証).
///
/// This is **strict** uniqueness: distinct USI moves are distinct candidates.
/// Essential uniqueness (equating 成/不成, 手順前後, 変同, …) is a separate
/// notion and is **not** what this classifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstMoveUniqueness {
    /// Exactly one mating first move; every other checking move is proven
    /// non-mate.
    Unique,
    /// At least two mating first moves (初手余詰). The enumeration is
    /// **not** exhaustive: this reports the *determination* that uniqueness
    /// fails, not the full set of side solutions (余詰全数は別機能).
    Multiple,
    /// Every checking first move is proven non-mate (defender avoids mate
    /// after each). Never produced from an unresolved check.
    NoMate,
    /// Some checking move could not be resolved within `cap`; no definite
    /// claim is made. Never conflated with `NoMate` or `Unique`.
    Unknown,
}

/// Classify the root's first move under the contract above.
///
/// Each checking move `mv` is resolved exhaustively via [`oracle_solve_as`]
/// on the defender-to-move child, from the attacker's perspective. The
/// determination: all children non-mate ⇒ `NoMate`; exactly one mate with the
/// rest non-mate ⇒ `Unique`; two or more mates ⇒ `Multiple`; otherwise (an
/// unresolved child with fewer than two mates found) ⇒ `Unknown`.
///
/// Soundness: an unresolved child (`Unknown`) never counts as `NoMate`, so
/// `Unique`/`NoMate` are only returned when *every* checking move resolved
/// definitively.
pub fn first_move_uniqueness(board: &Board, cap: usize) -> FirstMoveUniqueness {
    let attacker = board.turn;
    let mut mating = 0usize;
    let mut any_unknown = false;
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        match oracle_solve_as(&child, attacker, cap).0 {
            OracleVerdict::Mate(_) => {
                mating += 1;
                if mating >= 2 {
                    // Two mating moves suffice to disprove uniqueness; the
                    // remaining moves need not be resolved.
                    return FirstMoveUniqueness::Multiple;
                }
            }
            OracleVerdict::NoMate => {}
            OracleVerdict::Unknown => any_unknown = true,
        }
    }
    match (mating, any_unknown) {
        (0, false) => FirstMoveUniqueness::NoMate,
        (1, false) => FirstMoveUniqueness::Unique,
        _ => FirstMoveUniqueness::Unknown,
    }
}
