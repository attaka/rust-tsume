//! Property test for `Board::peek_move_hashes` / `peek_board_hash`
//! (added for the BoundedTtDfpn port): peeking must reproduce exactly the
//! hash state and captured piece that `make_move` produces, over every
//! legal move of every foundation-corpus position, without mutating the
//! board.

use rust_tsume::board::Board;
use rust_tsume::movegen::legal_moves;

const CORPUS: &str = include_str!("../bench/foundation/corpus.tsv");

#[test]
fn peek_move_hashes_match_make_move_on_corpus() {
    let mut positions = 0usize;
    let mut moves_checked = 0usize;
    for line in CORPUS.lines().skip(1) {
        let mut cols = line.split('\t');
        let _name = cols.next();
        let _category = cols.next();
        let Some(sfen) = cols.next() else { continue };
        // The foundation corpus includes synthetic, materially impossible
        // positions; the property under test is hash consistency, not legality.
        let board = Board::from_sfen_unchecked(sfen).expect("corpus SFEN parses");
        positions += 1;
        for mv in legal_moves(&board) {
            let (h, bh1, bh2, captured) = board.peek_move_hashes(mv);
            assert_eq!(board.peek_board_hash(mv), bh1);
            // The captured piece is exactly what sits on the target square.
            assert_eq!(
                captured, board.squares[mv.to as usize],
                "captured mismatch for {mv:?} in {sfen}"
            );
            let mut after = board.clone();
            after.make_move(mv);
            assert_eq!(h, after.hash, "hash mismatch after {mv:?} in {sfen}");
            assert_eq!(
                bh1, after.board_hash,
                "board_hash mismatch after {mv:?} in {sfen}"
            );
            assert_eq!(
                bh2, after.board_hash2,
                "board_hash2 mismatch after {mv:?} in {sfen}"
            );
            // Peeking must not have mutated the original board.
            assert_eq!(board.hash, Board::from_sfen_unchecked(sfen).unwrap().hash);
            moves_checked += 1;
        }
    }
    assert!(positions >= 18, "corpus positions: {positions}");
    assert!(moves_checked > 500, "moves checked: {moves_checked}");
}
