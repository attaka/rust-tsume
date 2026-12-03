//! Regression: `RT_MIN_TT_CLUSTERS` overflow must clamp, not panic.
//!
//! `RT_MIN_TT_CLUSTERS=9223372036854775808` (2^63) is a power of two and used
//! to pass `min_tt_clusters`'s filter, then panic with "capacity overflow" on
//! `vec![BCluster::default(); 2^63]`. The fix clamps the cluster count to
//! `shortest_tt::MAX_TT_CLUSTERS` on every path (`clamp_cluster_count` for
//! constructor arguments, `resolve_min_tt_clusters` for the env knob) and
//! warns on stderr whenever the effective count differs from the request.
//! Note this test now exercises the real clamp end to end, so the run
//! allocates the full `MAX_TT_CLUSTERS` TT (≈1.5 GiB).
//!
//! This lives in its own integration-test binary (one test, one process) so the
//! `OnceLock` in `min_tt_clusters` is guaranteed fresh and reads the env var.

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::piece::Color;
use rust_tsume::proof::ProofDag;
use rust_tsume::shortest::{minimize_strict_mate_controlled, MinimizationPolicy, ShortestOutcome};
use std::sync::Arc;

fn prove_exact_dag(board: &Board, budget: u64) -> (Arc<ProofDag>, usize) {
    let mut solver = DfpnSolver::new(budget);
    solver.set_solve_mode(SolveMode::ProofDagOnly);
    match solver.solve(board) {
        DfpnResult::Mate { .. } => {
            let dag = Arc::clone(solver.last_proof_dag().expect("exact ProofDag required"));
            let ub = solver
                .last_proven_upper_bound()
                .expect("proven upper bound required");
            (dag, ub)
        }
        other => panic!("expected Mate in ProofDagOnly, got {other:?}"),
    }
}

#[test]
fn rt_min_tt_clusters_overflow_is_clamped_without_panicking() {
    std::env::set_var("RT_MIN_TT_CLUSTERS", "9223372036854775808");
    // `small_3` has a strict 3-ply mate, so minimization reaches the bounded-TT
    // allocation path (`min_tt_clusters` / `BoundedTt::with_clusters`) instead
    // of the `best_plies <= 1` early return.
    let board = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let (dag, ub) = prove_exact_dag(&board, 200_000);
    assert_eq!(ub, 3);

    let mut ctl = Control::new(None, None, Some(500_000));
    match minimize_strict_mate_controlled(
        &board,
        Color::Black,
        ub,
        Some(&dag),
        MinimizationPolicy::ProofDagGuided,
        &mut ctl,
    ) {
        ShortestOutcome::ExactMinimal { strict_plies, .. } => {
            assert_eq!(
                strict_plies, 3,
                "minimal strict mate length must be preserved"
            );
        }
        other => panic!("expected ExactMinimal(3), got {other:?}"),
    }
}
