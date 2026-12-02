//! Equivalence tests for the 2026-12-01 optimisation round: direct
//! evasion generation must return exactly the legal moves of an
//! in-check position (partitioned into real defences and
//! interpositions), and the rebuilt checking-move generator must
//! return exactly the legal moves that give check (uchifuzume
//! excluded), on every position along two known lines.
use rust_tsume::board::Board;
use rust_tsume::movegen::{checking_moves, evasion_moves, in_check, is_mated, legal_moves};
use rust_tsume::mudaai::is_interposition;

fn usi_set(moves: &[rust_tsume::board::Move]) -> Vec<String> {
    let mut v: Vec<String> = moves.iter().map(|m| m.to_usi()).collect();
    v.sort();
    v
}

fn reference_checking(board: &Board) -> Vec<String> {
    let opp = board.turn.opp();
    let mut out = Vec::new();
    for mv in legal_moves(board) {
        let next = board.apply(mv);
        if !in_check(&next, opp) {
            continue;
        }
        if mv.from.is_none()
            && mv.drop_kind == Some(rust_tsume::piece::PieceKind::Pawn)
            && is_mated(&next)
        {
            continue;
        }
        out.push(mv.to_usi());
    }
    out.sort();
    out
}

fn walk_line(sfen: &str, line: &[&str]) {
    let mut board = Board::from_sfen(sfen).unwrap();
    let mut boards = vec![board.clone()];
    for usi in line {
        let mv = rust_tsume::board::Move::from_usi(usi).unwrap();
        board = board.apply(mv);
        boards.push(board.clone());
    }
    for (i, b) in boards.iter().enumerate() {
        // Attacker-node equivalence at every ply (both sides get
        // attacker nodes along the walk).
        assert_eq!(
            usi_set(&checking_moves(b)),
            reference_checking(b),
            "checking moves differ at ply {i} of {sfen}"
        );
        if in_check(b, b.turn) {
            let (real, inter) = evasion_moves(b);
            let mut all: Vec<String> = real
                .iter()
                .chain(inter.iter())
                .map(|m| m.to_usi())
                .collect();
            all.sort();
            assert_eq!(
                all,
                usi_set(&legal_moves(b)),
                "evasion set differs at ply {i} of {sfen}"
            );
            for mv in &real {
                assert!(
                    !is_interposition(b, *mv),
                    "real defence classified as interposition at ply {i}: {}",
                    mv.to_usi()
                );
            }
            for mv in &inter {
                assert!(
                    is_interposition(b, *mv),
                    "interposition not classified as such at ply {i}: {}",
                    mv.to_usi()
                );
            }
        }
    }
}

#[test]
fn evasion_and_checking_equivalence_on_known_lines() {
    // z076 strict line (interposition-rich: P*8g, P*7f blocks).
    walk_line(
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        &[
            "7e7b+", "6d5d", "7f5f", "P*8g", "9h8g", "P*7f", "8g7f", "L*6e", "7f6e",
        ],
    );
    // z147 mudaai-excluded line (pawn interposition chains in the defences
    // that the walk passes through).
    walk_line(
        "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
        &["3d6g", "8d9e", "2d9d", "9e9d", "7f9f", "9d8d", "9f9d"],
    );
    // z010 root and a mid-line position (19-move composition).
    walk_line(
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        &[],
    );
}

#[test]
fn checking_prefilter_covers_discovery_promotion_and_existing_check() {
    for (sfen, required) in [
        ("4k4/9/4G4/9/4L4/9/9/9/9 b - 1", "5c4c"),
        ("9/9/9/9/4l4/9/4g4/9/4K4 w - 1", "5g4g"),
        ("9/5k3/4P4/9/9/9/9/9/9 b - 1", "5c5b+"),
        ("4k4/9/9/9/4R4/9/1G7/9/9 b - 1", "8g8f"),
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        let checks = usi_set(&checking_moves(&board));
        assert!(checks.iter().any(|mv| mv == required), "{sfen}: {required}");
        assert_eq!(checks, reference_checking(&board), "{sfen}");
    }
}
