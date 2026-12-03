//! P3 stage 1 regression anchor: with the D1/D3 opt-ins unset (the
//! default), minimization behavior is byte-identical to the pre-change
//! search.
//!
//! Pins, on the in-repo z010 / z076 positions:
//! - the exact outcomes (ExactMinimal, strict plies) under a generous
//!   node budget,
//! - z010's exact bounded-probe visit count under the historical sum
//!   aggregation at the historical `1 << 15` capacity (26,921 visits;
//!   any drift in the default path must update this anchor
//!   deliberately), and
//! - the reach baseline for the flag-on comparison in
//!   `p3_probe_flags_regression.rs`: at a 20,000-step node budget the
//!   default configuration does NOT finish z010's minimization
//!   (Incomplete), while the D1+D3 configuration does.
//!
//! Node budgets are deterministic counters (no deadline / no
//! cancellation is installed), so these assertions are machine
//! independent. This file lives in its own integration-test binary so
//! no other test can set the opt-in env vars in this process.

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::piece::Color;
use rust_tsume::proof::ProofDag;
use rust_tsume::shortest::{minimize_strict_mate_controlled, MinimizationPolicy, ShortestOutcome};
use std::sync::Arc;

const Z076_SFEN: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const Z010_SFEN: &str = "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1";

/// Node budget at which the default configuration leaves z010
/// Incomplete but the D1+D3 configuration reaches ExactMinimal
/// (measured on main `9f071cb8` + this change: default needs
/// ~27.8k steps total, D1+D3 ~14.7k).
const REACH_BUDGET: u64 = 20_000;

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

fn minimize(board: &Board, ub: usize, dag: &Arc<ProofDag>, budget: u64) -> ShortestOutcome {
    let mut ctl = Control::new(None, None, Some(budget));
    minimize_strict_mate_controlled(
        board,
        Color::Black,
        ub,
        Some(dag),
        MinimizationPolicy::ProofDagGuided,
        &mut ctl,
    )
}

#[test]
fn p3_opt_ins_off_keeps_default_minimization_behavior() {
    // The opt-ins must be unset in this process; if a future harness
    // sets them globally this anchor would silently test the wrong
    // configuration.
    assert!(std::env::var("RT_MIN_TT_LARGE").is_err());
    assert!(std::env::var("RT_MIN_AGG_MAXCOUNT").is_err());

    let z010 = Board::from_sfen(Z010_SFEN).unwrap();
    let (dag, ub) = prove_exact_dag(&z010, 2_000_000);
    assert_eq!(ub, 21);

    // Generous budget: ExactMinimal with the historical visit count.
    match minimize(&z010, ub, &dag, 2_000_000) {
        ShortestOutcome::ExactMinimal {
            strict_plies,
            stats,
            ..
        } => {
            assert_eq!(strict_plies, 19);
            assert_eq!(
                stats.bounded_visits, 26_921,
                "default-path probe visits drifted; if this change is \
                 deliberate, update the anchor and the PR record"
            );
        }
        other => panic!("expected ExactMinimal for z010, got {other:?}"),
    }

    // Reach baseline: the same minimization is out of reach at the
    // tight budget under the default configuration.
    assert!(matches!(
        minimize(&z010, ub, &dag, REACH_BUDGET),
        ShortestOutcome::Incomplete { .. }
    ));

    let z076 = Board::from_sfen(Z076_SFEN).unwrap();
    let (dag76, ub76) = prove_exact_dag(&z076, 2_000_000);
    assert_eq!(ub76, 9);
    match minimize(&z076, ub76, &dag76, 2_000_000) {
        ShortestOutcome::ExactMinimal {
            strict_plies,
            stats,
            ..
        } => {
            assert_eq!(strict_plies, 9);
            assert_eq!(stats.bounded_visits, 1_163);
        }
        other => panic!("expected ExactMinimal for z076, got {other:?}"),
    }
}
