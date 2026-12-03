//! Board-level tests for contract B (root-visited, first-repetition
//! failure), the production query implemented by
//! [`rust_tsume::oracle::oracle_solve_as_root_visited`] and
//! [`rust_tsume::full_domain::first_move_uniqueness_root_visited`].
//!
//! The abstract counterexamples that separate contract A from
//! contract B live at the graph level (`tests/oracle_history_contract_tests.rs`);
//! whether the contracts ever differ on a legal shogi position is an
//! open research question. The positions below are therefore chosen
//! for the properties that *can* be pinned at board level: budget
//! behaviour, the no-checking-moves case, agreement with contract A
//! where no child can reach the original root, and the (proven, but
//! implementation-independent) child-level inclusion M_B ⊆ M_A.

use rust_tsume::board::Board;
use rust_tsume::full_domain::{
    first_move_uniqueness_both, first_move_uniqueness_fresh_root,
    first_move_uniqueness_root_visited, FirstMoveUniqueness,
};
use rust_tsume::movegen::checking_moves;
use rust_tsume::oracle::{oracle_solve_as, oracle_solve_as_root_visited, OracleVerdict};

/// Lone king + a lone gold in hand: every gold-drop check is
/// capturable, leaving no mating material (contract A: `NoMate`).
const NOMATE_SFEN: &str = "9/9/9/9/4k4/9/9/9/9 b G 1";
/// G*1b and G*2b both mate at once (contract A: `Multiple`).
const MULTIPLE_SFEN: &str = "8k/9/7PP/9/9/9/9/9/4K4 b 2G 1";
/// Both kings, empty hands: no legal checking move at all.
const NO_CHECKS_SFEN: &str = "9/9/9/9/4k4/9/9/9/4K4 b - 1";
/// Exactly one mating move (G*5b), but the other checking gold drops
/// have NoMate proofs exceeding a 100k cap (contract A: `Unknown`).
const ONE_MATE_PLUS_UNKNOWN_SFEN: &str = "4k4/9/4P4/9/9/9/9/9/4K4 b G 1";

#[test]
fn root_visited_zero_checking_moves_is_nomate() {
    // No checking move at all: no child is evaluated (no budget is
    // consumed) and contract B, like contract A, returns NoMate.
    let board = Board::from_sfen(NO_CHECKS_SFEN).unwrap();
    assert_eq!(
        first_move_uniqueness_root_visited(&board, 100_000),
        FirstMoveUniqueness::NoMate
    );
    // Even a zero budget cannot change this: there is nothing to resolve.
    assert_eq!(
        first_move_uniqueness_root_visited(&board, 0),
        FirstMoveUniqueness::NoMate
    );
}

#[test]
fn cap_zero_is_unknown_for_both_contracts() {
    // With checking moves present and cap = 0, no child can be
    // resolved, so both contracts return Unknown — never NoMate
    // (which requires proving *every* check non-mate) and never
    // Unique. This holds even when a child is in fact an immediate
    // mate (MULTIPLE_SFEN): the budget is checked before any verdict.
    for sfen in [NOMATE_SFEN, MULTIPLE_SFEN] {
        let board = Board::from_sfen(sfen).unwrap();
        assert_eq!(
            first_move_uniqueness_fresh_root(&board, 0),
            FirstMoveUniqueness::Unknown,
            "contract A, {sfen}"
        );
        assert_eq!(
            first_move_uniqueness_root_visited(&board, 0),
            FirstMoveUniqueness::Unknown,
            "contract B, {sfen}"
        );
    }
}

#[test]
fn root_visited_agrees_with_fresh_root_when_root_is_unreachable() {
    // In both positions every checking move is a gold drop. After the
    // drop the gold is on the board; returning to the exact root state
    // would require the gold back in the attacker's hand, which needs
    // the defender to capture it (it then sits in the *defender's*
    // hand) and the attacker to recapture it — but the attacker has no
    // board piece that could capture. So no child can reach the root,
    // the absorbing state is never entered, and contract B must agree
    // with contract A child by child (verdict and distance) and in
    // classification. This is a definitional consequence of the
    // transformation, not an unverified property.
    for (sfen, expected) in [
        (NOMATE_SFEN, FirstMoveUniqueness::NoMate),
        (MULTIPLE_SFEN, FirstMoveUniqueness::Multiple),
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        let attacker = board.turn;
        for mv in checking_moves(&board) {
            let child = board.apply(mv);
            assert_eq!(
                oracle_solve_as_root_visited(&child, attacker, &board, 100_000).0,
                oracle_solve_as(&child, attacker, 100_000).0,
                "child verdict must agree for {sfen} after {mv:?}"
            );
        }
        assert_eq!(first_move_uniqueness_fresh_root(&board, 100_000), expected);
        assert_eq!(
            first_move_uniqueness_root_visited(&board, 100_000),
            expected,
            "contract B classification for {sfen}"
        );
    }
}

#[test]
fn root_visited_mate_implies_fresh_root_mate_per_child() {
    // Child-level form of the proven inclusion M_B ⊆ M_A (complete
    // evaluation): a child that mates under contract B also mates
    // under contract A. The production implementation does *not* use
    // this property (B is computed independently); it is asserted here
    // purely as a verification oracle. Unresolved children (Unknown on
    // either side) make the implication vacuous for that child.
    for sfen in [NOMATE_SFEN, MULTIPLE_SFEN, ONE_MATE_PLUS_UNKNOWN_SFEN] {
        let board = Board::from_sfen(sfen).unwrap();
        let attacker = board.turn;
        for mv in checking_moves(&board) {
            let child = board.apply(mv);
            let b = oracle_solve_as_root_visited(&child, attacker, &board, 100_000).0;
            if let OracleVerdict::Mate(_) = b {
                let a = oracle_solve_as(&child, attacker, 100_000).0;
                assert!(
                    matches!(a, OracleVerdict::Mate(_)),
                    "contract B mates but contract A gives {a:?} for {sfen} after {mv:?}"
                );
            }
        }
    }
}

#[test]
fn root_visited_board_equal_to_visited_root_is_nomate() {
    // Defensive case (spec §2.2): the evaluated board *is* the
    // pre-visited root. It is treated as the absorbing state itself,
    // hence NoMate, without expanding anything.
    let board = Board::from_sfen(NOMATE_SFEN).unwrap();
    let (verdict, nodes) = oracle_solve_as_root_visited(&board, board.turn, &board, 100_000);
    assert_eq!(verdict, OracleVerdict::NoMate);
    assert_eq!(nodes, 1);
}

#[test]
fn both_pair_matches_individual_queries() {
    // The combined entry point must return exactly what the two
    // individual contract queries return, in separate fields.
    for sfen in [NOMATE_SFEN, MULTIPLE_SFEN, NO_CHECKS_SFEN] {
        let board = Board::from_sfen(sfen).unwrap();
        let pair = first_move_uniqueness_both(&board, 100_000);
        assert_eq!(
            pair.fresh_root,
            first_move_uniqueness_fresh_root(&board, 100_000)
        );
        assert_eq!(
            pair.root_visited,
            first_move_uniqueness_root_visited(&board, 100_000)
        );
    }
}
