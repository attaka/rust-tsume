//! L2 Factor 3 microbenchmark (Issue #19): Board representation.
//!
//! Compares the production `Board` (240 bytes) with a packed
//! essential-state representation `PackedPos` (72 bytes):
//!   squares: 81 x 5 bits (0 = empty, 1..=28 = kind*2 + colour)
//!   hands:   14 counts x 5 bits
//!   turn:    1 bit
//! The packed form preserves squares + hands + turn *exactly*
//! (no hash-only identity); hashes / occupancy / king cache are
//! recomputable caches in `Board` and are not part of the state.
//!
//! Measures, per operation, median ns/op over repeated rounds on
//! two real positions (z206 and okamura-2004 roots).

use rust_tsume::board::{Board, Move, Z_SQ, Z_TURN};
use rust_tsume::piece::{Color, Piece};
use std::hint::black_box;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
struct PackedPos {
    sq: [u64; 7],   // 405 bits of square states + turn bit at 405
    hands: [u64; 2], // 70 bits of hand counts
}

impl PackedPos {
    fn from_board(b: &Board) -> Self {
        let mut p = PackedPos { sq: [0; 7], hands: [0; 2] };
        for (i, cell) in b.squares.iter().enumerate() {
            if let Some(pc) = cell {
                let state = (pc.kind.index() as u64) * 2 + (pc.color == Color::White) as u64 + 1;
                let off = 5 * i;
                p.sq[off / 64] |= state << (off % 64);
                if off % 64 > 59 {
                    p.sq[off / 64 + 1] |= state >> (64 - (off % 64));
                }
            }
        }
        for (ci, hand) in [b.hand_black, b.hand_white].iter().enumerate() {
            for (k, &n) in hand.iter().enumerate() {
                let idx = ci * 7 + k;
                let off = 5 * idx;
                p.hands[off / 64] |= (n as u64) << (off % 64);
                if off % 64 > 59 {
                    p.hands[off / 64 + 1] |= (n as u64) >> (64 - (off % 64));
                }
            }
        }
        if b.turn == Color::White {
            p.sq[405 / 64] |= 1u64 << (405 % 64);
        }
        p
    }

    #[inline]
    fn state_at(&self, i: usize) -> u64 {
        let off = 5 * i;
        let w = self.sq[off / 64];
        let v = if off % 64 > 59 {
            (w >> (off % 64)) | (self.sq[off / 64 + 1] << (64 - (off % 64)))
        } else {
            w >> (off % 64)
        };
        v & 31
    }

    /// Recompute the board-only Zobrist pair (squares + turn) from
    /// the packed state: the identity hashes a packed node would
    /// need when materialised or compared against the TT keys.
    fn board_hashes(&self) -> (u64, u64) {
        let mut h1 = 0u64;
        let mut h2 = 0u64;
        for i in 0..81usize {
            let s = self.state_at(i);
            if s > 0 {
                let idx = (s - 1) as usize; // kind*2 + colour, matches piece_key indexing
                h1 ^= Z_SQ[idx][i];
                h2 ^= rust_tsume::board::Z_SQ2[idx][i];
            }
        }
        if (self.sq[405 / 64] >> (405 % 64)) & 1 == 1 {
            h1 ^= Z_TURN;
            h2 ^= rust_tsume::board::Z_TURN2;
        }
        (h1, h2)
    }

    /// Full scan of all square states (movegen-style read pattern).
    fn scan_states(&self) -> u64 {
        let mut acc = 0u64;
        for i in 0..81usize {
            acc += self.state_at(i);
        }
        acc
    }
}

fn bench<F: FnMut() -> u64>(name: &str, iters: u32, mut f: F) {
    // warmup
    let mut acc = f();
    let mut medians = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        for _ in 0..iters {
            acc ^= f();
        }
        medians.push(t.elapsed().as_nanos() as f64 / iters as f64);
    }
    medians.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("BENCH\t{name}\tns_per_op={:.1}\tacc={acc}", medians[2]);
}

fn run_for(label: &str, sfen: &str) {
    let board = Board::from_sfen(sfen).expect("sfen");
    let packed = PackedPos::from_board(&board);
    // sanity: packed hashes must reproduce the board's hashes
    assert_eq!(packed.board_hashes(), (board.board_hash, board.board_hash2));
    assert_eq!(packed.state_at(0), {
        match board.squares[0] {
            Some(pc) => (pc.kind.index() as u64) * 2 + (pc.color == Color::White) as u64 + 1,
            None => 0,
        }
    });
    println!("POS\t{label}\tsize_board={}\tsize_packed={}", std::mem::size_of::<Board>(), std::mem::size_of::<PackedPos>());
    let other = Board::from_sfen(sfen).expect("sfen");
    let other_packed = PackedPos::from_board(&other);
    // a legal move for apply benches: use the first checking move if any
    let moves = rust_tsume::movegen::checking_moves(&board);
    let mv: Option<Move> = moves.first().copied();

    bench("board_clone", 200_000, || {
        let c = black_box(&board).clone();
        black_box(&c).hash
    });
    bench("packed_copy", 200_000, || {
        let c = black_box(&packed);
        black_box(c).sq[0]
    });
    bench("board_eq", 200_000, || {
        (black_box(&board) == black_box(&other)) as u64
    });
    bench("packed_eq", 200_000, || {
        (black_box(&packed) == black_box(&other_packed)) as u64
    });
    bench("board_hash_recompute", 50_000, || {
        let (h1, h2) = black_box(&board).compute_board_hashes();
        h1 ^ h2
    });
    bench("packed_hash_recompute", 50_000, || {
        let (h1, h2) = black_box(&packed).board_hashes();
        h1 ^ h2
    });
    bench("board_scan_squares", 200_000, || {
        let mut acc = 0u64;
        for cell in black_box(&board).squares.iter() {
            if let Some(pc) = cell {
                acc += pc.kind.index() as u64;
            }
        }
        acc
    });
    bench("packed_scan_states", 200_000, || black_box(&packed).scan_states());
    bench("pack_from_board", 50_000, || {
        let p = PackedPos::from_board(black_box(&board));
        p.sq[0] ^ p.hands[0]
    });
    if let Some(mv) = mv {
        bench("board_apply_regen", 50_000, || {
            let c = black_box(&board).apply(mv);
            c.hash
        });
    }
    // silence unused warning for Piece import path check
    let _: Option<Piece> = board.squares[0];
}

fn main() {
    println!(
        "SIZES\tsize_board={}\tsize_piece={}\tsize_option_piece={}\tsize_move={}\tsize_packed={}",
        std::mem::size_of::<Board>(),
        std::mem::size_of::<Piece>(),
        std::mem::size_of::<Option<Piece>>(),
        std::mem::size_of::<Move>(),
        std::mem::size_of::<PackedPos>(),
    );
    run_for(
        "z206",
        "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1",
    );
    run_for(
        "okamura",
        "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1",
    );
}
