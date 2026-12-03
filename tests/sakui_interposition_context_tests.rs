use rust_tsume::board::{Board, Move};
use rust_tsume::mudaai::{filter_pv, verify_line_modulo};
use rust_tsume::solver::{SolveResult, Solver};

#[test]
fn excluded_interposition_cannot_be_decided_from_child_alone() {
    let board = Board::from_sfen("8k/9/9/6B2/6L2/9/9/9/7R1 b p 1").unwrap();
    let line: Vec<Move> = "2i1i P*1c 1i1c 1a2a 3d1b+"
        .split_whitespace()
        .map(|s| Move::from_usi(s).unwrap())
        .collect();
    let expected: Vec<Move> = "2i1i 1a2a 3d1b+"
        .split_whitespace()
        .map(|s| Move::from_usi(s).unwrap())
        .collect();
    assert!(verify_line_modulo(&board, &line));
    assert_eq!(filter_pv(&board, &line), (expected, 1));

    // The pending interposition has already consumed a ply when the child
    // becomes the root. A child-only depth-one failure therefore cannot
    // refute the parent-aware, zero-cost interposition/capture pair.
    let after_interposition = board.apply(line[0]).apply(line[1]);
    assert!(matches!(
        Solver::new(100_000).solve(&after_interposition, 1),
        SolveResult::NoMateWithinDepth { .. }
    ));
}
