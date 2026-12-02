//! Cycle 9: production-layer audit. For every generated
//! small position the exact position oracle decides, run
//! the production df-pn twice — stopgap ON (production
//! default) and OFF (pre-stopgap behavior) — and compare
//! all three verdicts. Questions:
//! 1. Does the production (stopgap) solver ever produce a
//!    FALSE verdict? (NoMate on an oracle Mate, or Mate on
//!    an oracle NoMate.) Either is a production soundness
//!    break and is printed immediately.
//! 2. What does the stopgap cost? (Unknown where the
//!    unsafe mode decides correctly.)
//! 3. Does the unsafe mode's GHI failure appear at the
//!    shogi layer in this corpus, and does the stopgap
//!    fully cover it?

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};

fn sfen(king: (u8, u8), pieces: &[(char, (u8, u8))], hand: &str) -> String {
    let mut rows: Vec<String> = Vec::new();
    for rank in 0..9u8 {
        let mut row = String::new();
        let mut empty = 0;
        for file in (1..=9u8).rev() {
            let piece = if (file, rank) == king {
                Some('k')
            } else {
                pieces
                    .iter()
                    .find(|(_, sq)| *sq == (file, rank))
                    .map(|(c, _)| *c)
            };
            match piece {
                Some(c) => {
                    if empty > 0 {
                        row.push_str(&empty.to_string());
                        empty = 0;
                    }
                    row.push(c);
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            row.push_str(&empty.to_string());
        }
        rows.push(row);
    }
    format!("{} b {} 1", rows.join("/"), hand)
}

fn dfpn(sfen: &str, unsafe_mode: bool) -> (DfpnResult, u64) {
    let b = Board::from_sfen(sfen).unwrap();
    let mut s = DfpnSolver::new(300_000);
    s.set_proof_only(true);
    s.set_ghi_unsafe_for_testing(unsafe_mode);
    let r = s.solve(&b);
    (r, s.hd_unshared())
}

fn kind(r: &DfpnResult) -> &'static str {
    match r {
        DfpnResult::Mate { .. } => "mate",
        DfpnResult::NoMate { .. } => "nomate",
        DfpnResult::Unknown { .. } => "unknown",
    }
}

fn main() {
    let kings = [(1, 0), (2, 0), (1, 1), (2, 1), (3, 0), (1, 2)];
    let families: [(char, &str); 4] = [('R', "G"), ('B', "P"), ('R', "S"), ('B', "G")];
    let (mut checked, mut oracle_unknown) = (0u64, 0u64);
    let (mut false_safe, mut false_unsafe) = (0u64, 0u64);
    let (mut stopgap_cost, mut unsafe_fn) = (0u64, 0u64);
    let (mut safe_decided, mut unsafe_decided) = (0u64, 0u64);
    for (slider, hand) in families {
        for &k in &kings {
            for file in 1..=9u8 {
                for rank in 0..9u8 {
                    if (file, rank) == k {
                        continue;
                    }
                    let s = sfen(k, &[(slider, (file, rank))], hand);
                    let b = Board::from_sfen(&s).unwrap();
                    let (ov, _) = oracle_solve(&b, 200_000);
                    let truth = match ov {
                        OracleVerdict::Mate(_) => "mate",
                        OracleVerdict::NoMate => "nomate",
                        OracleVerdict::Unknown => {
                            oracle_unknown += 1;
                            continue;
                        }
                    };
                    checked += 1;
                    let (safe, hd) = dfpn(&s, false);
                    let (uns, _) = dfpn(&s, true);
                    let (sk, uk) = (kind(&safe), kind(&uns));
                    if sk != "unknown" {
                        safe_decided += 1;
                    }
                    if uk != "unknown" {
                        unsafe_decided += 1;
                    }
                    if sk != "unknown" && sk != truth {
                        false_safe += 1;
                        println!("FALSE-SAFE: {s} oracle={truth} safe={sk} hd_unshared={hd}");
                    }
                    if uk != "unknown" && uk != truth {
                        false_unsafe += 1;
                        if truth == "mate" {
                            unsafe_fn += 1;
                        }
                        println!("FALSE-UNSAFE: {s} oracle={truth} unsafe={uk}");
                    }
                    if sk == "unknown" && uk == truth {
                        stopgap_cost += 1;
                    }
                }
            }
        }
    }
    println!(
        "checked={checked} oracle_unknown={oracle_unknown} safe_decided={safe_decided} unsafe_decided={unsafe_decided}"
    );
    println!(
        "FALSE-SAFE={false_safe} FALSE-UNSAFE={false_unsafe} (of which unsafe FalseNoMate={unsafe_fn}) stopgap_cost_unknowns={stopgap_cost}"
    );
}
