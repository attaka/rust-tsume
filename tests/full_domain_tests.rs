use rust_tsume::board::Board;
use rust_tsume::full_domain::{first_move_uniqueness, FirstMoveUniqueness};
use rust_tsume::oracle::{oracle_solve, oracle_solve_as};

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
fn no_mate_is_exhaustively_nomate() {
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    assert_eq!(
        first_move_uniqueness(&board, 100_000),
        FirstMoveUniqueness::NoMate
    );
}

#[test]
fn exhaustive_check_is_sound_on_mate_positions() {
    // Soundness: when the oracle cannot resolve every checking move within
    // the cap, first_move_uniqueness returns Unknown, never a false
    // Unique/Multiple. These positions have non-mating checks whose NoMate
    // proofs exceed the small cap.
    for sfen in [
        "8k/9/8P/9/9/9/9/9/7R1 b G 1",
        "8k/9/7PP/9/9/9/9/9/4K4 b 2G 1",
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        assert_eq!(
            first_move_uniqueness(&board, 100_000),
            FirstMoveUniqueness::Unknown,
            "{sfen}"
        );
    }
}
