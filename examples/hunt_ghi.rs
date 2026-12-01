//! Hunt for a concrete GHI counterexample (Phase 0-B follow-up):
//! positions where df-pn with the stopgap disabled (pre-stopgap
//! behaviour) returns NoMate while the least-fixed-point oracle
//! proves Mate. Small piece families with reversible sliding
//! pieces, where cycles -- and therefore history dependence --
//! actually occur.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};

fn sfen(king: (u8, u8), slider: (char, (u8, u8)), hand: &str) -> String {
    // squares are (file 9..=1, rank 0..=8 for a..=i)
    let mut rows: Vec<String> = Vec::new();
    for rank in 0..9u8 {
        let mut row = String::new();
        let mut empty = 0;
        for file in (1..=9u8).rev() {
            let piece = if (file, rank) == king {
                Some('k')
            } else if (file, rank) == slider.1 {
                Some(slider.0)
            } else {
                None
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

fn dfpn(sfen: &str, unsafe_mode: bool) -> DfpnResult {
    let b = Board::from_sfen(sfen).unwrap();
    let mut s = DfpnSolver::new(300_000);
    s.set_proof_only(true);
    s.set_ghi_unsafe_for_testing(unsafe_mode);
    s.solve(&b)
}

fn main() {
    let kings = [(1, 0), (2, 0), (1, 1), (2, 1), (3, 0), (1, 2)];
    let families: [(char, &str); 2] = [('R', "G"), ('B', "P")];
    let mut checked = 0;
    let mut skipped = 0;
    let mut found = 0;
    for (slider, hand) in families {
        for &k in &kings {
            for file in 1..=9u8 {
                for rank in 0..9u8 {
                    if (file, rank) == k {
                        continue;
                    }
                    let s = sfen(k, (slider, (file, rank)), hand);
                    // Cheap filter first: only an unsafe NoMate can
                    // be a GHI counterexample. (Distance differences
                    // are not reported: proof-only df-pn does not
                    // promise a shortest line.)
                    if !matches!(dfpn(&s, true), DfpnResult::NoMate { .. }) {
                        continue;
                    }
                    // A safe-mode Mate is already a counterexample:
                    // safe proofs are sound, so the unsafe NoMate
                    // flipped a real mate.
                    match dfpn(&s, false) {
                        DfpnResult::Mate { .. } => {
                            found += 1;
                            println!("GHI-COUNTEREXAMPLE: {s} unsafe=NoMate safe=Mate");
                            continue;
                        }
                        DfpnResult::NoMate { .. } => continue,
                        DfpnResult::Unknown { .. } => {}
                    }
                    // Unresolved: the stopgap distrusted the
                    // disproof. Ask the oracle with a large cap.
                    let b = Board::from_sfen(&s).unwrap();
                    let (ov, _) = oracle_solve(&b, 3_000_000);
                    match ov {
                        OracleVerdict::Mate(d) => {
                            checked += 1;
                            found += 1;
                            println!("GHI-COUNTEREXAMPLE: {s} oracle=Mate({d}) unsafe=NoMate safe=Unknown");
                        }
                        OracleVerdict::NoMate => {
                            checked += 1;
                        }
                        OracleVerdict::Unknown => {
                            skipped += 1;
                        }
                    }
                }
            }
        }
    }
    println!("checked {checked} mate positions ({skipped} skipped), {found} counterexamples");
}
