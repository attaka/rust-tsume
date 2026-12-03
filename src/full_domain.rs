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
//!
//! # Two first-move contracts (decided 2026-12-03)
//! The first-move classification is offered under two contracts, which
//! are *different mathematical queries*; neither may be substituted for
//! the other.
//!
//! * **Contract A — positional, fresh root** ([`first_move_uniqueness_fresh_root`]):
//!   each child of the root is evaluated as a fresh root with empty
//!   history in the positional game above.
//! * **Contract B — root-visited, first-repetition failure**
//!   ([`first_move_uniqueness_root_visited`]): the first move is fixed
//!   *before* play, with the original root already visited. Each child
//!   is evaluated in the game whose pre-visited set is `{root}`: a line
//!   that reaches the original root again is a first-repetition failure
//!   for the attacker. This is *not* the actual sennichite rule of
//!   shogi (fourfold repetition, perpetual check, …), and it covers no
//!   history other than the original root.
//!
//! [`first_move_uniqueness_both`] returns the two classifications
//! separately; a result obtained under one contract never stands in
//! for the other.

use crate::board::Board;
use crate::movegen::checking_moves;
use crate::oracle::{oracle_solve_as, oracle_solve_as_root_visited, OracleVerdict};

/// Strict first-move uniqueness, determined exhaustively (REQ-005:
/// 初手余詰を手数無制限で検証).
///
/// This enum is shared by both first-move contracts (A:
/// [`first_move_uniqueness_fresh_root`], B:
/// [`first_move_uniqueness_root_visited`]); the contract under which a
/// value was obtained is part of its meaning and is named by the entry
/// point that produced it.
///
/// This is **strict** uniqueness: distinct USI moves are distinct candidates.
/// Essential uniqueness (equating 成/不成, 手順前後, 変同, …) is a separate
/// notion and is **not** what this classifies. Neither contract's result
/// is a final verdict on a work's completeness (余詰・非限定・変化・
/// 駒余りの全域検証の結論); it is only the first-move classification
/// under the stated contract.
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

/// Aggregate per-child verdicts into a first-move classification.
///
/// The determination: all children non-mate ⇒ `NoMate`; exactly one mate
/// with the rest non-mate ⇒ `Unique`; two or more mates ⇒ `Multiple`
/// (returned as soon as the second mate is determined, without resolving
/// the remaining moves); otherwise (an unresolved child with fewer than
/// two mates found) ⇒ `Unknown`.
///
/// Soundness: an unresolved child (`Unknown`) never counts as `NoMate`, so
/// `Unique`/`NoMate` are only returned when *every* checking move resolved
/// definitively. With no checking moves at all, no child is evaluated
/// (no budget is consumed) and the result is `NoMate`.
fn classify_first_moves(
    board: &Board,
    mut evaluate: impl FnMut(&Board) -> OracleVerdict,
) -> FirstMoveUniqueness {
    let mut mating = 0usize;
    let mut any_unknown = false;
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        match evaluate(&child) {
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

/// Contract A: classify the root's first moves positionally, with each
/// child evaluated as a fresh root (empty history).
///
/// Each checking move `mv` is resolved exhaustively via
/// [`oracle_solve_as`] on the defender-to-move child, from the
/// attacker's perspective, with `cap` applied per checking move.
///
/// This is the query formerly named `first_move_uniqueness`; the old
/// name was retired so that no public API returns a contract-A result
/// under a name that does not state its contract.
pub fn first_move_uniqueness_fresh_root(board: &Board, cap: usize) -> FirstMoveUniqueness {
    let attacker = board.turn;
    classify_first_moves(board, |child| oracle_solve_as(child, attacker, cap).0)
}

/// Contract B: classify the root's first moves in the
/// first-repetition-failure game with the original root pre-visited.
///
/// Each checking move `mv` is resolved exhaustively via
/// [`oracle_solve_as_root_visited`] on the defender-to-move child, from
/// the attacker's perspective, with the root `board` itself as the
/// pre-visited state and `cap` applied per checking move. The
/// aggregation rule is identical to contract A's; only the child
/// evaluation differs. The value is computed independently of contract
/// A — a contract-A result is never used to infer a contract-B result.
pub fn first_move_uniqueness_root_visited(board: &Board, cap: usize) -> FirstMoveUniqueness {
    let attacker = board.turn;
    classify_first_moves(board, |child| {
        oracle_solve_as_root_visited(child, attacker, board, cap).0
    })
}

/// The first-move classifications under contract A and contract B,
/// kept separate. Neither field represents the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstMoveUniquenessPair {
    /// Contract A (positional, fresh root).
    pub fresh_root: FirstMoveUniqueness,
    /// Contract B (root-visited, first-repetition failure).
    pub root_visited: FirstMoveUniqueness,
}

/// Classify the root's first moves under both contracts. `cap` is
/// applied per checking move in each contract, as in the individual
/// entry points (how a combined budget would be split across the two
/// contracts is an open specification item; this entry point does not
/// split it).
pub fn first_move_uniqueness_both(board: &Board, cap: usize) -> FirstMoveUniquenessPair {
    FirstMoveUniquenessPair {
        fresh_root: first_move_uniqueness_fresh_root(board, cap),
        root_visited: first_move_uniqueness_root_visited(board, cap),
    }
}
