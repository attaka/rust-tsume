//! Permanent regression test for z147 (Kanju No.147): the certified
//! record of the default DfpnSolver path.
//!
//! Confirmed record (bench_one, default configuration, measured on
//! main `5f449d29` and repeatedly since PR #70): cold and warm both
//! return mate with a mudaai-excluded PV of 7 plies (the stated
//! length), a certified strict upper bound of 29, and the PV
//! certified minimal. The strict line is 29 plies because of two
//! chains of pawn interpositions; the nominal line is 7.
//!
//! This is the record that regressed in Issue #65 — a warm re-solve
//! degraded to Unknown because the proof-pieces hit path shared a
//! single node budget between the lookup and the exact-DAG
//! recovery — and was restored by PR #70. The test therefore
//! solves twice on the same solver (cold, then warm) and requires
//! the identical certified record both times. Only the certified
//! values are pinned: the minimisation counters are
//! deadline-dependent and vary between runs, so they are not
//! asserted.
//!
//! The per-solve deadline is 300 s, matching the measurement
//! condition of the confirmed record: with the bench default of
//! 60 s the post-proof minimisation does not finish and the solver
//! returns Unknown (a budget artefact, not a verdict).
//!
//! Ignored by default: takes ~4 minutes in release (cold ~80 s,
//! warm ~145 s on the reference VM). Run with:
//! `cargo test --release --test z147_regression -- --ignored`

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::mudaai::verify_line_modulo_for;
use std::time::{Duration, Instant};

const Z147: &str = "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1";

#[test]
#[ignore]
fn z147_confirmed_record_cold_and_warm() {
    let board = Board::from_sfen(Z147).unwrap();
    let mut solver = DfpnSolver::new(100_000_000);
    for phase in ["cold", "warm"] {
        solver.set_cancellation(None, Some(Instant::now() + Duration::from_secs(300)));
        match solver.solve(&board) {
            DfpnResult::Mate { pv, pv_minimal, .. } => {
                assert_eq!(pv.len(), 7, "{phase}: PV must be the stated 7-ply line");
                assert!(pv_minimal, "{phase}: PV must be certified minimal");
                assert!(
                    verify_line_modulo_for(&board, &pv, board.turn),
                    "{phase}: PV must verify as a mate modulo mudaai"
                );
            }
            other => panic!("{phase}: expected mate in 7, got {other:?}"),
        }
        assert_eq!(
            solver.last_proven_upper_bound(),
            Some(29),
            "{phase}: certified strict upper bound must be 29"
        );
    }
}
