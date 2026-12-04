//! REQ-008 stage 2-2: counterfactual operations -- position
//! legality rules, illegal-operation rejection, and decider-backed
//! verdicts on the pilot work z123 (the play-earlier case is the
//! stage 2 acceptance condition: the 3rd ply's move, played as
//! the 1st ply, must be refuted by the decider).

use rust_tsume::board::{Board, Move};
use rust_tsume::counterfactual::{evaluate_counterfactual, validate_cf_position, CfOp, CfVerdict};
use rust_tsume::piece::{Color, HandKind};
use rust_tsume::sakui::AltBudgetPlan;

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

fn z123() -> (Board, Vec<Move>) {
    let b = Board::from_sfen("9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1").unwrap();
    (b, usi_line("B*9d G*8e G*5h 6g7g 7e7f 8e7f 8c8f+ 7f8f 5h6g"))
}

fn sq(s: &str) -> u8 {
    let b = s.as_bytes();
    let file = 9 - (b[0] - b'0') as i32;
    let rank = (b[1] - b'a') as i32;
    (rank * 9 + file) as u8
}

fn plan() -> AltBudgetPlan {
    AltBudgetPlan::uniform(2_000_000)
}

#[test]
fn cf_position_legality_rules() {
    // The composed root itself is legal (the attacker's king is
    // omitted, as usual for a composed tsume).
    let (b, _) = z123();
    assert!(validate_cf_position(&b).is_ok());

    // No defender king.
    let b = Board::from_sfen_unchecked("9/9/9/9/9/9/9/9/9 b - 1").unwrap();
    assert!(validate_cf_position(&b).is_err());

    // Nifu: two black pawns on one file.
    let b = Board::from_sfen_unchecked("4k4/9/9/9/9/9/1P7/1P7/9 b - 1").unwrap();
    let err = validate_cf_position(&b).unwrap_err();
    assert!(err.contains("nifu"), "{err}");

    // Immobile piece: a black pawn on its farthest rank.
    let b = Board::from_sfen_unchecked("P3k4/9/9/9/9/9/9/9/9 b - 1").unwrap();
    let err = validate_cf_position(&b).unwrap_err();
    assert!(err.contains("immobile"), "{err}");

    // Immobile piece: a white knight on its two farthest ranks.
    let b = Board::from_sfen_unchecked("4k4/9/9/9/9/9/9/9/3n5 w - 1").unwrap();
    let err = validate_cf_position(&b).unwrap_err();
    assert!(err.contains("immobile"), "{err}");
}

#[test]
fn cf_illegal_operations_are_rejected_without_a_verdict() {
    let (b, line) = z123();
    let cases = [
        // Removing the defender's king.
        CfOp::RemovePiece { sq: sq("6g") },
        // Removing from an empty square.
        CfOp::RemovePiece { sq: sq("1a") },
        // Moving from an empty square.
        CfOp::MovePiece {
            from: sq("1a"),
            to: sq("1b"),
        },
        // Moving onto an occupied square (the white dragon on 5d).
        CfOp::MovePiece {
            from: sq("8c"),
            to: sq("5d"),
        },
        // Cross-parity swap breaks the turn order.
        CfOp::SwapPlies { a: 1, b: 2 },
        // Play-earlier with target after source.
        CfOp::PlayEarlier {
            source_ply: 1,
            target_ply: 3,
        },
        // Play-earlier on a defender ply.
        CfOp::PlayEarlier {
            source_ply: 4,
            target_ply: 1,
        },
        // A hand increase beyond the standard piece set (the
        // position already accounts for all four golds).
        CfOp::SetHand {
            color: Color::Black,
            kind: HandKind::Gold,
            count: 2,
        },
    ];
    for op in cases {
        let out = evaluate_counterfactual(&b, &line, &op, &plan());
        assert!(
            !out.legal,
            "{} must be illegal: {}",
            op.describe(),
            out.detail
        );
        assert!(out.verdict.is_none(), "{}", op.describe());
    }
}

#[test]
fn cf_play_earlier_z123_order_condition() {
    // Stage 2 acceptance condition (plan 2-2): z123's 3rd ply
    // (G*5h) played as the 1st ply is refuted by the decider --
    // the move only works after the interposition sequence has
    // set it up.
    let (b, line) = z123();
    let out = evaluate_counterfactual(
        &b,
        &line,
        &CfOp::PlayEarlier {
            source_ply: 3,
            target_ply: 1,
        },
        &plan(),
    );
    assert!(out.legal, "{}", out.detail);
    assert_eq!(out.verdict, Some(CfVerdict::Fails));
    assert_eq!(out.backing, "decider");
}

#[test]
fn cf_position_operations_z123() {
    let (b, line) = z123();

    // Removing the rook on 8c: the line itself stops existing
    // (its 7th ply moves that rook) -- a definitional failure.
    let out = evaluate_counterfactual(&b, &line, &CfOp::RemovePiece { sq: sq("8c") }, &plan());
    assert!(out.legal);
    assert_eq!(out.verdict, Some(CfVerdict::Fails));
    assert_eq!(out.backing, "legality_rule");

    // Removing the white pawn on 4h: the decider refutes the
    // line (the P*8e interposition becomes a counterexample at
    // ply 2).
    let out = evaluate_counterfactual(&b, &line, &CfOp::RemovePiece { sq: sq("4h") }, &plan());
    assert!(out.legal);
    assert_eq!(out.verdict, Some(CfVerdict::Fails));
    assert_eq!(out.backing, "decider");
    assert!(out.detail.contains("P*8e"), "{}", out.detail);

    // One fewer white pawn in hand: the line still holds.
    let out = evaluate_counterfactual(
        &b,
        &line,
        &CfOp::SetHand {
            color: Color::White,
            kind: HandKind::Pawn,
            count: 13,
        },
        &plan(),
    );
    assert!(out.legal);
    assert_eq!(out.verdict, Some(CfVerdict::Holds));
    assert_eq!(out.backing, "decider");
}

#[test]
fn cf_swap_z123() {
    let (b, line) = z123();
    // Swapping the two defender plies 2 and 4: the reordered
    // line replays but the decider refutes it.
    let out = evaluate_counterfactual(&b, &line, &CfOp::SwapPlies { a: 2, b: 4 }, &plan());
    assert!(out.legal);
    assert_eq!(out.verdict, Some(CfVerdict::Fails));
    assert_eq!(out.backing, "decider");
}
