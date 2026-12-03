use rust_tsume::board::Board;
use rust_tsume::full_domain::{first_move_uniqueness, FirstMoveUniqueness};
use rust_tsume::oracle::{oracle_solve, oracle_solve_as, OracleVerdict};
use rust_tsume::piece::Color;

#[test]
fn oracle_solve_as_matches_oracle_solve_for_attacker_roots() {
    // Parameterizing the attacker must be a no-op when the root is already
    // attacker-to-move.
    for sfen in ["8k/9/8P/9/9/9/9/9/7R1 b G 1", "9/9/9/9/4k4/9/9/9/9 b G 1"] {
        let board = Board::from_sfen(sfen).unwrap();
        assert_eq!(
            oracle_solve(&board, 100_000),
            oracle_solve_as(&board, board.turn, 100_000),
            "{sfen}"
        );
    }
}

#[test]
fn oracle_solve_as_handles_mated_defender_root() {
    // Defender to move, in check, mated (gold 2b is defended by rook 2i).
    // The attacker (black) forces mate; the defender is already mated, so
    // the exact distance is 0.
    let board = Board::from_sfen("k8/1G7/9/9/9/9/9/9/1R7 w - 1").unwrap();
    assert_eq!(
        oracle_solve_as(&board, Color::Black, 100_000).0,
        OracleVerdict::Mate(0)
    );
}

#[test]
fn all_checks_nonmate_is_nomate() {
    // Lone king + a lone gold: every gold-drop check is capturable, leaving
    // no mating material. All checks proven non-mate -> NoMate.
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    assert_eq!(
        first_move_uniqueness(&board, 100_000),
        FirstMoveUniqueness::NoMate
    );
}

#[test]
fn two_mating_moves_is_multiple() {
    // G*1b and G*2b both mate (余詰). Two mates suffice to disprove
    // uniqueness; the enumeration need not be exhaustive.
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    assert_eq!(
        first_move_uniqueness(&board, 100_000),
        FirstMoveUniqueness::Multiple
    );
}

#[test]
fn tiny_cap_yields_unknown_never_nomate() {
    // With a cap too small to resolve any checking move, the result is
    // Unknown — never NoMate (which requires proving *every* check
    // non-mate). Unresolved checks are never counted as non-mate.
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    assert_eq!(
        first_move_uniqueness(&board, 1),
        FirstMoveUniqueness::Unknown
    );
}
