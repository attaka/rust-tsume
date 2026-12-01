use rust_tsume::board::{Board, Move};
use rust_tsume::mudaai::{filter_pv, verify_line_modulo};

fn parse_pv(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|u| Move::from_usi(u).unwrap_or_else(|| panic!("bad USI {u}")))
        .collect()
}

fn filter(sfen: &str, pv_str: &str) -> (Vec<String>, usize) {
    let board = Board::from_sfen(sfen).unwrap();
    let pv = parse_pv(pv_str);
    assert!(
        verify_line_modulo(&board, &pv),
        "input PV must verify before filtering"
    );
    let (filtered, removed) = filter_pv(&board, &pv);
    assert!(verify_line_modulo(&board, &filtered));
    (
        filtered.iter().map(|m| m.to_usi()).collect(),
        removed,
    )
}

#[test]
fn z147_pawn_interposition_chains_removed() {
    // Kanju No.147: stated 7 moves, KHO raw PV is 29 plies because of two
    // chains of pawn interpositions against a rook check.
    let sfen = "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1";
    let pv = "3d6g 8d8e 7f1f 5e6g+ 2d2e P*3e 2e3e P*4e 3e4e P*5e 4e5e P*6e 5e6e P*7e 6e7e 8e8d 1f1d P*2d 1d2d P*3d 2d3d P*4d 3d4d P*5d 4d5d P*6d 5d6d P*7d 6d7d";
    let (filtered, removed) = filter(sfen, pv);
    assert_eq!(filtered.len(), 7, "filtered: {filtered:?}");
    assert_eq!(removed, 11);
}

#[test]
fn z206_terminal_interpositions_removed() {
    // Kanju No.206: stated 43 moves, KHO raw PV 49 plies (3 terminal pairs).
    let sfen = "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1";
    let pv = "7g8g 7f8h+ 9i8h 6e7g+ 8h7g 5d6f 5b4c+ 3a4c 5a4b 3c4b 9h9b+ 9a9b N*5d 4b5b N*4d 5b5c G*5b 5c5d 5f6e 5d6e 6g6f 6e5d 6f6e 5d6e 6i6h 5h6h 5g6f 6e5d P*5e 4c5e 6f5e 5d4c 5e5d 4c5d N*6f 5d4c N*5e 4c3c 4d3b+ 2a3b 5e4c+ 3b4c 6f5d P*6f 7g6f P*5e 6f5e P*4d 5e4d";
    let (filtered, removed) = filter(sfen, pv);
    assert_eq!(filtered.len(), 43, "filtered: {filtered:?}");
    assert_eq!(removed, 3);
}

#[test]
fn z076_allow_9_becomes_excl_3() {
    // Kanju No.76: our solver's mudaai-allowing PV is 9 plies; removing the three
    // futile interposition pairs leaves the mudaai-excluded 3-move line, whose
    // final position is mate modulo mudaai.
    let sfen = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    let pv = "7e7b+ 6d5d 7f5f P*8g 9h8g P*7f 8g7f L*6e 7f6e";
    let (filtered, removed) = filter(sfen, pv);
    assert_eq!(filtered, vec!["7e7b+", "6d5d", "7f5f"]);
    assert_eq!(removed, 3);
}

#[test]
fn z027_no_interpositions_unchanged() {
    // Kanju No.27: KHO PV already matches the stated 11 moves.
    let sfen = "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1";
    let pv = "S*3b 4a3b 3a2b+ 3b4c 1c3c+ 2a3c R*4e 5c4d B*3b 4c3d 2b2c";
    let (filtered, removed) = filter(sfen, pv);
    assert_eq!(filtered.len(), 11);
    assert_eq!(removed, 0);
}
