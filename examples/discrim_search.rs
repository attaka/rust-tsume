//! Discriminator search for the §4 interpretation readings
//! (Issue #55). Scans deterministic random small positions for ones
//! where the four yardstick/offset readings (Min/Max x PlusOne/
//! PlusTwo, fold rule fixed at ChainTerminal) yield *different*
//! exact nominal values — pinning down which reading matches the
//! operational semantics with a measured in-tree case.
//!
//! Run: cargo run --release --example discrim_search [seed_max]

use rust_tsume::board::Board;
use rust_tsume::nominal_oracle::{
    nominal_solve, EmptyRealFold, L0Yardstick, NominalPolicy, NominalVerdict, PairDelta,
};
use rust_tsume::piece::{Color, Piece, PieceKind};

/// SplitMix64, mirroring `soundness.rs`.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn piece_char(kind: PieceKind, color: Color) -> char {
    let c = match kind {
        PieceKind::Pawn => 'P',
        PieceKind::Lance => 'L',
        PieceKind::Knight => 'N',
        PieceKind::Silver => 'S',
        PieceKind::Gold => 'G',
        PieceKind::Bishop => 'B',
        PieceKind::Rook => 'R',
        PieceKind::King => 'K',
        _ => '+',
    };
    if color == Color::Black {
        c
    } else {
        c.to_ascii_lowercase()
    }
}

/// Deterministic random small position: attacker king + 2-3 attacker
/// pieces (one of them a slider), defender king + 0-2 pieces, one
/// defender pawn in hand. Black to move, white not in check.
fn gen_position(rng: &mut Rng) -> Option<Board> {
    let mut squares: [Option<Piece>; 81] = [None; 81];
    let put = |squares: &mut [Option<Piece>; 81], sq: u8, kind: PieceKind, color: Color| {
        squares[sq as usize] = Some(Piece { kind, color });
    };
    // Kings far apart-ish.
    let bk = (rng.below(81)) as u8;
    let wk = (rng.below(81)) as u8;
    if bk == wk {
        return None;
    }
    put(&mut squares, bk, PieceKind::King, Color::Black);
    put(&mut squares, wk, PieceKind::King, Color::White);
    // Attacker material: a rook (slider for interposition rays) plus
    // one or two support pieces.
    let attacker_pieces = [
        (PieceKind::Rook, Color::Black),
        (PieceKind::Gold, Color::Black),
        (PieceKind::Silver, Color::Black),
    ];
    let n_atk = 2 + (rng.below(2) as usize);
    for &(kind, color) in attacker_pieces.iter().take(n_atk) {
        let sq = rng.below(81) as u8;
        if squares[sq as usize].is_some() {
            continue;
        }
        put(&mut squares, sq, kind, color);
    }
    // Defender material: 0-2 board pieces near-ish the king.
    let n_def = rng.below(3) as usize;
    for _ in 0..n_def {
        let sq = rng.below(81) as u8;
        if squares[sq as usize].is_some() {
            continue;
        }
        let kind = match rng.below(4) {
            0 => PieceKind::Pawn,
            1 => PieceKind::Gold,
            2 => PieceKind::Silver,
            _ => PieceKind::Bishop,
        };
        put(&mut squares, sq, kind, Color::White);
    }
    // Build the SFEN by hand (empty hands except one white pawn).
    let mut sfen = String::new();
    for rank in 0..9 {
        let mut empties = 0;
        for file in 0..9 {
            match squares[rank * 9 + file] {
                Some(p) => {
                    if empties > 0 {
                        sfen.push_str(&empties.to_string());
                        empties = 0;
                    }
                    sfen.push(piece_char(p.kind, p.color));
                }
                None => empties += 1,
            }
        }
        if empties > 0 {
            sfen.push_str(&empties.to_string());
        }
        if rank < 8 {
            sfen.push('/');
        }
    }
    sfen.push_str(" b p 1");
    let board = Board::from_sfen_unchecked(&sfen).ok()?;
    // Root conditions: black to move, white not already in check.
    if rust_tsume::movegen::in_check(&board, Color::White) {
        return None;
    }
    Some(board)
}

fn main() {
    let seed_max: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20_000);
    let cap = 20_000usize;
    let mut rng = Rng(0x5EED_0000_0055_0001);
    let mut tried = 0u64;
    let mut mates = 0u64;
    let mut discriminators = 0u64;
    let policies = [
        (L0Yardstick::Min, PairDelta::PlusOne),
        (L0Yardstick::Min, PairDelta::PlusTwo),
        (L0Yardstick::Max, PairDelta::PlusOne),
        (L0Yardstick::Max, PairDelta::PlusTwo),
    ];
    while tried < seed_max && discriminators < 5 {
        let Some(board) = gen_position(&mut rng) else {
            continue;
        };
        tried += 1;
        let reports: Vec<_> = policies
            .iter()
            .map(|&(y, d)| {
                let policy = NominalPolicy {
                    yardstick: y,
                    delta: d,
                    empty_real_fold: EmptyRealFold::ChainTerminal,
                };
                (policy, nominal_solve(&board, cap, policy))
            })
            .collect();
        let all_exact = reports
            .iter()
            .all(|(_, r)| matches!(r.verdict, NominalVerdict::ExactMate { .. }));
        if !all_exact {
            continue;
        }
        mates += 1;
        let vals: Vec<(NominalPolicy, u32, u32)> = reports
            .iter()
            .map(|(p, r)| match r.verdict {
                NominalVerdict::ExactMate { nominal, strict } => (*p, nominal, strict),
                _ => unreachable!(),
            })
            .collect();
        let distinct: std::collections::BTreeSet<u32> = vals.iter().map(|&(_, n, _)| n).collect();
        if distinct.len() > 1 {
            discriminators += 1;
            println!("DISCRIMINATOR tried={tried}: {}", board.to_sfen());
            for (p, n, s) in &vals {
                println!(
                    "    {:?}/{:?}: nominal={n} strict={s}",
                    p.yardstick, p.delta
                );
            }
            let rep = nominal_solve(
                &board,
                cap,
                NominalPolicy {
                    yardstick: L0Yardstick::Max,
                    delta: PairDelta::PlusOne,
                    empty_real_fold: EmptyRealFold::ChainTerminal,
                },
            );
            println!(
                "    witness: {} ({} folded)",
                rep.witness.join(" "),
                rep.witness_folded_pairs
            );
            println!();
        }
    }
    println!("scan done: tried={tried} exact_mates={mates} discriminators={discriminators}");
}
