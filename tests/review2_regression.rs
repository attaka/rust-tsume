//! Regression tests for the second external review (2026-12-01,
//! against snapshot 8d299a1b): uchifuzume in general legal-move
//! generation (P0-2), dominance role colours for a white attacker
//! (P1-1), and the sakui illegal-line panic (P1-2).

use rust_tsume::board::{Board, Move};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::movegen::{is_uchifuzume, legal_moves};
use rust_tsume::sakui::verify_sakui_with_budget;

fn mv(usi: &str) -> Move {
    Move::from_usi(usi).expect("usi move")
}

#[test]
fn pawn_drop_mate_is_illegal_in_legal_moves() {
    // White king 1a, black bishop 5f and rook 2i, black pawn in hand.
    // P*1b would be checkmate (the bishop covers 2a and 2b), but a
    // pawn-drop mate is illegal, so it must not appear as a legal
    // move at all (review P0-2: only `checking_moves` excluded it).
    let board = Board::from_sfen("8k/9/9/9/9/4B4/9/9/7R1 b P 1").unwrap();
    assert!(is_uchifuzume(&board, mv("P*1b")));
    let usis: Vec<String> = legal_moves(&board).iter().map(|m| m.to_usi()).collect();
    assert!(
        !usis.iter().any(|u| u == "P*1b"),
        "uchifuzume must not be a legal move: {usis:?}"
    );
    // An ordinary pawn drop stays legal.
    assert!(usis.iter().any(|u| u == "P*5e"), "{usis:?}");
}

#[test]
fn sakui_rejects_an_illegal_line_without_panicking() {
    // A "line" that moves from an empty square (1a is empty here):
    // the report must say the line is invalid, not panic (P1-2).
    let board = Board::from_sfen("8k/9/9/9/9/4B4/9/9/7R1 b P 1").unwrap();
    let report = verify_sakui_with_budget(&board, &[mv("1a1b")], 1_000);
    assert!(!report.line_valid);
    assert!(!report.holds);
}

#[test]
fn dfpn_white_attacker_mate_in_one() {
    // Colour-mirror of the black mate-in-one: the defending (sente)
    // king 9i is cornered by a white rook on file 8 and a white pawn
    // on 9g; white drops a gold. Guards the dominance role fix
    // (P1-1) behaviourally: dominance data is now keyed by
    // attacker/defender hands, not by colour.
    let board = Board::from_sfen("1r7/9/9/9/9/9/p8/9/K8 w g 1").unwrap();
    let mut solver = DfpnSolver::new(2_000_000);
    match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => assert_eq!(pv.len(), 1, "pv: {pv:?}"),
        other => panic!("expected mate in 1, got {other:?}"),
    }
}

#[test]
fn dfpn_white_attacker_no_mate_and_reuse_across_colours() {
    // Lone black king in the centre, white has only a gold in hand:
    // no mate. The same instance then solves the white mate-in-one
    // above (dominance/reuse state must not leak across colours).
    let no_mate = Board::from_sfen("9/9/9/9/4K4/9/9/9/9 w g 1").unwrap();
    let mate1 = Board::from_sfen("1r7/9/9/9/9/9/p8/9/K8 w g 1").unwrap();
    let mut solver = DfpnSolver::new(2_000_000);
    assert!(
        matches!(solver.solve(&no_mate), DfpnResult::NoMate { .. }),
        "lone gold against a central king must be no-mate"
    );
    assert!(
        matches!(solver.solve(&mate1), DfpnResult::Mate { .. }),
        "the same instance must then find the mate-in-one"
    );
}
