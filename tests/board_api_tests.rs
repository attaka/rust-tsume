//! Board API robustness: untrusted `Move` values must not panic the
//! process, and the mudaai memo key must not be a bare 64-bit hash.

use rust_tsume::board::{Board, Move};
use rust_tsume::piece::PieceKind;

/// Black to move, black gold in hand. White king on 5a (sq 4),
/// black pawn on 5c (sq 22), black king on 5i (sq 76).
const POS: &str = "4k4/9/4P4/9/9/9/9/9/4K4 b G 1";

fn drop_move(kind: PieceKind, to: u8) -> Move {
    Move {
        from: None,
        to,
        promote: false,
        drop_kind: Some(kind),
    }
}

#[test]
fn usi_parser_rejects_king_drops_and_non_drop_tokens() {
    // `K*` used to parse and then panic inside `make_move`.
    assert!(Move::from_usi("K*5e").is_none());
    assert!(Move::from_usi("+P*5e").is_none());
    // A drop token is exactly four bytes; a trailing '+' is not a drop.
    assert!(Move::from_usi("P*5e+").is_none());

    let pawn = Move::from_usi("P*5e").expect("pawn drop parses");
    assert_eq!(pawn.drop_kind, Some(PieceKind::Pawn));
    assert!(pawn.from.is_none());
}

#[test]
fn try_apply_rejects_untrusted_moves_without_panicking() {
    let board = Board::from_sfen(POS).expect("valid SFEN");

    // King drop: never a legal move, used to panic in `make_move`.
    assert!(board.try_apply(drop_move(PieceKind::King, 40)).is_none());
    // Drop of a piece that is not in hand (only a gold is).
    assert!(board.try_apply(drop_move(PieceKind::Pawn, 40)).is_none());
    // Drop onto an occupied square (white king on 5a).
    assert!(board.try_apply(drop_move(PieceKind::Gold, 4)).is_none());
    // Move from an empty square.
    let ghost = Move {
        from: Some(0),
        to: 1,
        promote: false,
        drop_kind: None,
    };
    assert!(board.try_apply(ghost).is_none());
    // Moving the opponent's piece.
    let enemy = Move {
        from: Some(4),
        to: 3,
        promote: false,
        drop_kind: None,
    };
    assert!(board.try_apply(enemy).is_none());
    // Promoting a king.
    let king_promo = Move {
        from: Some(76),
        to: 75,
        promote: true,
        drop_kind: None,
    };
    assert!(board.try_apply(king_promo).is_none());
}

#[test]
fn try_apply_accepts_legal_moves_and_matches_apply() {
    let board = Board::from_sfen(POS).expect("valid SFEN");

    let gold_drop = drop_move(PieceKind::Gold, 40);
    assert_eq!(board.try_apply(gold_drop), Some(board.apply(gold_drop)));

    let king_step = Move {
        from: Some(76),
        to: 75,
        promote: false,
        drop_kind: None,
    };
    assert!(board.try_apply(king_step).is_some());
}

#[test]
fn position_key_distinguishes_hands_and_turn() {
    let base = Board::from_sfen(POS).expect("valid SFEN");
    let more_gold = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b 2G 1").expect("valid SFEN");
    let white_to_move = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 w G 1").expect("valid SFEN");

    assert_ne!(base.position_key(), more_gold.position_key());
    assert_ne!(base.position_key(), white_to_move.position_key());
    assert_eq!(base.position_key(), base.clone().position_key());
}
