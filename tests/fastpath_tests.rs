use rust_tsume::board::{Board, Move};
use rust_tsume::movegen::{is_attacked, is_attacked_bruteforce};
use rust_tsume::piece::Color;

const POSITIONS: &[&str] = &[
    "lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1",
    "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
    "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
    "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1",
    "B8/1L7/2k6/+R8/9/9/9/9/9 b 2Srb4g2s4n3l18p 1",
    "2l6/3RS4/B1nSp4/3k1+p3/9/1s2P4/9/9/9 b RSb4g3n3l15p 1",
];

#[test]
fn fast_attack_matches_bruteforce() {
    for sfen in POSITIONS {
        let b = Board::from_sfen(sfen).unwrap();
        for target in 0..81u8 {
            for by in [Color::Black, Color::White] {
                assert_eq!(
                    is_attacked(&b, target, by),
                    is_attacked_bruteforce(&b, target, by),
                    "mismatch on {sfen} target {target} by {by:?}"
                );
            }
        }
    }
}

#[test]
fn incremental_hash_matches_recompute() {
    // Play the z147 KHO line and the z076 solver line; after every move
    // the incremental hash must equal a full recomputation.
    let cases: &[(&str, &str)] = &[
        (
            "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
            "3d6g 8d8e 7f1f 5e6g+ 2d2e P*3e 2e3e P*4e 3e4e P*5e 4e5e",
        ),
        (
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            "7e7b+ 6d5d 7f5f P*8g 9h8g P*7f 8g7f L*6e 7f6e",
        ),
    ];
    for (sfen, line) in cases {
        let mut b = Board::from_sfen(sfen).unwrap();
        let (h1, h2) = b.compute_board_hashes();
        assert_eq!(b.hash, b.compute_hash());
        assert_eq!((b.board_hash, b.board_hash2), (h1, h2));
        for usi in line.split_whitespace() {
            let mv = Move::from_usi(usi).unwrap();
            let before = b.clone();
            let peek = before.peek_move_hashes(mv);
            let applied = before.apply(mv);
            let undo = b.make_move(mv);
            assert_eq!(
                peek,
                (
                    b.hash,
                    b.board_hash,
                    b.board_hash2,
                    before.squares[mv.to as usize].filter(|_| mv.from.is_some())
                ),
                "peek_move_hashes mismatch after {usi}"
            );
            assert_eq!(b, applied, "make_move vs apply mismatch after {usi}");
            for color in [Color::Black, Color::White] {
                let mut exp_occ = 0u128;
                for sq in 0..81u8 {
                    if b.squares[sq as usize].is_some_and(|p| p.color == color) {
                        exp_occ |= 1u128 << sq;
                    }
                }
                assert_eq!(b.occ(color), exp_occ, "occ drift after {usi}");
            }
            for idx in 0..14usize {
                let mut exp_k = 0u128;
                for sq in 0..81u8 {
                    if b.squares[sq as usize].is_some_and(|p| p.kind.index() == idx) {
                        exp_k |= 1u128 << sq;
                    }
                }
                let kind = [
                    rust_tsume::piece::PieceKind::Pawn,
                    rust_tsume::piece::PieceKind::Lance,
                    rust_tsume::piece::PieceKind::Knight,
                    rust_tsume::piece::PieceKind::Silver,
                    rust_tsume::piece::PieceKind::Gold,
                    rust_tsume::piece::PieceKind::Bishop,
                    rust_tsume::piece::PieceKind::Rook,
                    rust_tsume::piece::PieceKind::King,
                    rust_tsume::piece::PieceKind::Tokin,
                    rust_tsume::piece::PieceKind::PromotedLance,
                    rust_tsume::piece::PieceKind::PromotedKnight,
                    rust_tsume::piece::PieceKind::PromotedSilver,
                    rust_tsume::piece::PieceKind::Horse,
                    rust_tsume::piece::PieceKind::Dragon,
                ][idx];
                assert_eq!(b.kind_bb(kind), exp_k, "kind_bb drift after {usi}");
            }
            let (eh1, eh2) = b.compute_board_hashes();
            assert_eq!(b.hash, b.compute_hash(), "hash drift after {usi}");
            assert_eq!(
                (b.board_hash, b.board_hash2),
                (eh1, eh2),
                "board_hash drift after {usi}"
            );
            for color in [Color::Black, Color::White] {
                let expected = (0..81u8).find(|&sq| {
                    b.squares[sq as usize]
                        == Some(rust_tsume::piece::Piece {
                            kind: rust_tsume::piece::PieceKind::King,
                            color,
                        })
                });
                assert_eq!(b.king_sq(color), expected, "king_sq drift after {usi}");
            }
            let mut rollback = b.clone();
            rollback.unmake_move(mv, undo);
            assert_eq!(
                rollback, before,
                "unmake_move failed to restore after {usi}"
            );
        }
    }
}
