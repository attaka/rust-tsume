//! Research probe for the nominal oracle (Issue #55 Phase 2).
//!
//! Measures closure size, D_strict / D_nominal under every §4/§6
//! interpretation, and the witness line on a set of small positions.
//! Not part of the library or the test suite: run with
//! `cargo run --release --example nominal_probe [-- sfen ...]`.

use rust_tsume::board::Board;
use rust_tsume::nominal_oracle::{nominal_solve, NominalPolicy, NominalVerdict};

const POSITIONS: &[(&str, &str, bool)] = &[
    // (name, sfen, synthetic: bypass the material check like the
    // existing oracle/shortest tests do for impossible positions)
    ("mate1_black", "8k/9/8P/9/9/9/9/9/7R1 b G 1", false),
    (
        "mate3_interpose",
        "3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1",
        true,
    ),
    ("mate1_with_g", "3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b Gp 1", true),
    ("uchifuzume_nomate", "7lk/7p1/8P/9/9/9/9/9/9 b P 1", false),
    ("lone_gold_nomate", "9/9/9/9/4k4/9/9/9/9 b G 1", false),
    ("rook_cycle_nomate", "9/9/9/9/4k4/9/9/9/4R4 b - 1", false),
    // Mid-line defender-to-move roots: the white king is boxed on 1i
    // (1h by the rook, 2h/2i by the black gold on 3i), in check from
    // the black rook on 1a, holding pawn fodder. Every defence is a
    // file-1 interposition the rook captures, so these are mate
    // modulo mudaai (nominal value 0) under the chain-compatible
    // fold readings.
    ("chain_1_pair", "K7R/9/9/9/9/9/9/9/6GSk w p 1", false),
    ("chain_2_pairs", "K7R/9/9/9/9/9/9/9/6GSk w 2p 1", false),
    (
        "z076",
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        false,
    ),
];

fn main() {
    let extra: Vec<String> = std::env::args().skip(1).collect();
    for (name, sfen, synthetic) in POSITIONS {
        let board = if *synthetic {
            Board::from_sfen_unchecked(sfen)
        } else {
            Board::from_sfen(sfen)
        };
        let board = match board {
            Ok(b) => b,
            Err(e) => {
                println!("{name}: SFEN rejected: {e}");
                continue;
            }
        };
        run_probe(name, &board);
    }
    for (i, sfen) in extra.iter().enumerate() {
        match Board::from_sfen(sfen) {
            Ok(board) => run_probe(&format!("extra{i}"), &board),
            Err(e) => println!("extra{i}: SFEN rejected: {e}"),
        }
    }
}

fn run_probe(name: &str, board: &Board) {
    println!("=== {name}: {}", board.to_sfen());
    let cap = 1_000_000usize;
    for policy in NominalPolicy::all() {
        let report = nominal_solve(board, cap, policy);
        let tag = match (policy.yardstick, policy.delta, policy.empty_real_fold) {
            (a, b, c) => format!("{a:?}/{b:?}/{c:?}"),
        };
        match report.verdict {
            NominalVerdict::ExactMate { nominal, strict } => {
                println!(
                    "  {tag:<42} ExactMate nominal={nominal} strict={strict} positions={} depth={} b={} pairs={} witness={} ({} folded) basis={:?}",
                    report.positions,
                    report.depth,
                    report.b_nodes,
                    report.pairs_total,
                    report.witness.join(" "),
                    report.witness_folded_pairs,
                    report.basis,
                );
            }
            NominalVerdict::UpperBoundMate {
                nominal,
                strict,
                strict_exact,
            } => {
                println!(
                    "  {tag:<42} UpperBoundMate nominal<={nominal} strict<={strict} (strict_exact={strict_exact}) positions={} depth={} capped",
                    report.positions, report.depth,
                );
            }
            NominalVerdict::NoMate => {
                println!("  {tag:<42} NoMate positions={}", report.positions)
            }
            NominalVerdict::Unknown { positions } => {
                println!("  {tag:<42} Unknown (capped) positions>={positions}")
            }
        }
    }
    println!();
}
