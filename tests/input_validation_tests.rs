use rust_tsume::board::Board;

/// Review P2: the hand count was checked per side, but board + hands could
/// exceed the physical material. Capturing the extra pawn then walked past
/// the 20-entry Zobrist hand table.
const INVALID_TOTAL_PAWNS: &str = "8k/9/4p4/9/4p4/9/4R4/9/K8 b 18P 1";

#[test]
fn rejects_sfen_whose_board_and_hands_exceed_material() {
    assert!(Board::from_sfen(INVALID_TOTAL_PAWNS).is_err());
    // 18 pawns in hand alone is legal.
    assert!(Board::from_sfen("8k/9/9/9/9/9/9/9/K8 b 18P 1").is_ok());
    // Two rooks on the board plus one in hand is illegal.
    assert!(Board::from_sfen("8k/9/9/9/9/9/9/R8/K7R b R 1").is_err());
}

#[test]
fn rejects_two_kings_for_one_side() {
    assert!(Board::from_sfen("8k/9/9/9/9/9/9/4K4/4K4 b - 1").is_err());
}

#[test]
fn truncated_kif_is_an_error_not_a_panic() {
    // Review P3: `1 ５` used to index past the end while reading the rank.
    assert!(rust_tsume::kif::sakui_line_from_kif("1 ５\n").is_err());
}
