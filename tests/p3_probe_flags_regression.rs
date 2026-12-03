//! P3 stage 1 regression: with the D1 large-capacity opt-in
//! (`RT_MIN_TT_LARGE=1`) and the D3 max+count aggregation opt-in
//! (`RT_MIN_AGG_MAXCOUNT=1`) enabled, minimization reaches strictly
//! further under the same deterministic node budget, while every
//! verdict, certified bound and minimality result is unchanged.
//!
//! Companion to `p3_probe_default_regression.rs`, which pins the
//! flag-off behavior on the same positions and budget:
//! - z010 at a 20,000-step budget: Incomplete by default,
//!   ExactMinimal (19 plies) with the opt-ins. The probe's visit
//!   count drops from 26,921 (sum, default capacity) to 13,859
//!   (max+count, large capacity), measured on main `9f071cb8` + this
//!   change.
//! - z076 under a generous budget: ExactMinimal (9 plies) in both
//!   configurations — the opt-ins change convergence speed only.
//!
//! This lives in its own integration-test binary (one test, one
//! process) so the `OnceLock`-cached env reads in the minimization
//! path are guaranteed to observe the vars set below before first
//! use (same pattern as `tt_capacity_regression.rs`).

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::piece::Color;
use rust_tsume::proof::ProofDag;
use rust_tsume::shortest::{minimize_strict_mate_controlled, MinimizationPolicy, ShortestOutcome};
use std::sync::Arc;

const Z076_SFEN: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const Z010_SFEN: &str = "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1";

/// Same budget as the default-path anchor: out of reach there,
/// reachable here.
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
fn p3_opt_ins_on_extend_reach_without_changing_results() {
    // Must run before any minimization in this process (the env
    // reads are OnceLock-cached).
    std::env::set_var("RT_MIN_TT_LARGE", "1");
    std::env::set_var("RT_MIN_AGG_MAXCOUNT", "1");

    let z010 = Board::from_sfen(Z010_SFEN).unwrap();
    let (dag, ub) = prove_exact_dag(&z010, 2_000_000);
    assert_eq!(ub, 21);

    // The budget the default configuration cannot meet now suffices,
    // with the same certified result.
    match minimize(&z010, ub, &dag, REACH_BUDGET) {
        ShortestOutcome::ExactMinimal {
            strict_plies,
            stats,
            ..
        } => {
            assert_eq!(strict_plies, 19);
            assert_eq!(
                stats.bounded_visits, 13_859,
                "flag-on probe visits drifted from the recorded \
                 max+count measurement; update deliberately if the \
                 guidance change is intended"
            );
        }
        other => panic!("expected ExactMinimal for z010, got {other:?}"),
    }

    // Generous budget: identical outcome, and z076's small probe is
    // unaffected in result (its visit count only drops slightly,
    // 1,163 -> 1,066, via the aggregation side).
    match minimize(&z010, ub, &dag, 2_000_000) {
        ShortestOutcome::ExactMinimal { strict_plies, .. } => {
            assert_eq!(strict_plies, 19);
        }
        other => panic!("expected ExactMinimal for z010, got {other:?}"),
    }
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
            assert_eq!(stats.bounded_visits, 1_066);
        }
        other => panic!("expected ExactMinimal for z076, got {other:?}"),
    }
}
