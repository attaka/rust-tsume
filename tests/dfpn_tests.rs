use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};

fn solve(sfen: &str, budget: u64) -> DfpnResult {
    let b = Board::from_sfen(sfen).unwrap();
    let mut s = DfpnSolver::new(budget);
    s.solve(&b)
}

#[test]
fn dfpn_mate_in_one() {
    match solve("8k/9/8P/9/9/9/9/9/7R1 b G 1", 1_000_000) {
        DfpnResult::Mate {
            pv, pv_minimal, ..
        } => {
            assert_eq!(pv.len(), 1);
            assert!(pv_minimal);
        }
        other => panic!("expected mate in 1, got {other:?}"),
    }
}

#[test]
fn dfpn_z076_excl_mate_in_three() {
    // df-pn proves the mate (strict), then the PV is refined to the
    // shortest mudaai-excluded line: 3 moves, no futile interpositions.
    match solve(
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        10_000_000,
    ) {
        DfpnResult::Mate {
            pv, pv_minimal, ..
        } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
        }
        other => panic!("expected mate (mudaai-exclusion) in 3, got {other:?}"),
    }
}

#[test]
fn dfpn_bare_king_no_mate() {
    match solve("9/9/9/9/4k4/9/9/9/9 b G 1", 1_000_000) {
        DfpnResult::NoMate { .. } => {}
        other => panic!("expected no mate, got {other:?}"),
    }
}
