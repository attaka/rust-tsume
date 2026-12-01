//! Proof-pieces (証明駒) cache tests (LONG_MATE_ROADMAP L2-2):
//! population from a proven search, reuse under a covering
//! attacker hand, and the two blocking conditions (attacker hand
//! missing a used piece; defender hand larger than at proof time).

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};

const MATE1: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
const MATE1_EXTRA: &str = "8k/9/8P/9/9/9/9/9/7R1 b GS 1";
const MATE1_NO_GOLD: &str = "8k/9/8P/9/9/9/9/9/7R1 b S 1";
const MATE1_DEF_HAND: &str = "8k/9/8P/9/9/9/9/9/7R1 b Gp 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

fn solve(solver: &mut DfpnSolver, sfen: &str) -> DfpnResult {
    solver.solve(&Board::from_sfen(sfen).unwrap())
}

#[test]
fn proof_pieces_reuse_with_covering_hand() {
    let mut s = DfpnSolver::new(10_000_000);
    // First solve populates the cache from the proven arena.
    assert!(matches!(solve(&mut s, MATE1), DfpnResult::Mate { .. }));
    assert!(s.proof_pieces_len() > 0, "cache must be populated");
    let hits0 = s.proof_pieces_hits();
    // Same squares, attacker hand G+S: the proof used only the
    // gold, so it transfers -- answered at the root, no search.
    match solve(&mut s, MATE1_EXTRA) {
        DfpnResult::Mate { visits, pv, .. } => {
            assert_eq!(visits, 0, "root reuse must not search");
            assert_eq!(pv.len(), 1);
        }
        other => panic!("expected cached mate, got {other:?}"),
    }
    assert!(s.proof_pieces_hits() > hits0);
}

#[test]
fn proof_pieces_blocked_without_the_used_piece() {
    let mut s = DfpnSolver::new(10_000_000);
    assert!(matches!(solve(&mut s, MATE1), DfpnResult::Mate { .. }));
    let hits0 = s.proof_pieces_hits();
    // Silver only: the stored proof drops a gold, so no transfer.
    let r = solve(&mut s, MATE1_NO_GOLD);
    assert!(!matches!(r, DfpnResult::Mate { visits: 0, .. }));
    assert_eq!(s.proof_pieces_hits(), hits0, "no reuse may happen");
}

#[test]
fn proof_pieces_blocked_by_larger_defender_hand() {
    let mut s = DfpnSolver::new(10_000_000);
    assert!(matches!(solve(&mut s, MATE1), DfpnResult::Mate { .. }));
    let hits0 = s.proof_pieces_hits();
    // Defender now holds a pawn (at proof time: nothing). The mate
    // still exists and df-pn finds it by searching, but the cache
    // must not transfer the proof.
    match solve(&mut s, MATE1_DEF_HAND) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "must come from search, not the cache")
        }
        other => panic!("expected mate by search, got {other:?}"),
    }
    assert_eq!(s.proof_pieces_hits(), hits0);
}

#[test]
fn proof_pieces_reuse_z076_second_solve_is_free() {
    let mut s = DfpnSolver::new(10_000_000);
    assert!(matches!(solve(&mut s, Z076), DfpnResult::Mate { .. }));
    assert!(s.proof_pieces_len() > 0);
    match solve(&mut s, Z076) {
        DfpnResult::Mate { visits, pv, .. } => {
            assert_eq!(visits, 0);
            // A line extracted from the stored strict proof tree:
            // a genuine mating line of at most the strict 9 plies
            // (extraction picks the first available defence, which
            // may mate sooner than the longest branch).
            assert!(!pv.is_empty() && pv.len() <= 9);
        }
        other => panic!("expected cached mate, got {other:?}"),
    }
}
