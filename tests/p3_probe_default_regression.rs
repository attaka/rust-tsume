//! P3 stage 1 regression anchor: with the D1/D3 env vars unset (the
//! default), minimization runs with the D1 large capacity
//! (`1 << 18` clusters) and the D3 max+count aggregation — the
//! configuration adopted as the default after the formal regression
//! (verdicts and certified bounds unchanged on all works,
//! minimal-mate reach 44/50 → 48/50 cold and warm, zero
//! misjudgments; Issue #25, P3 stage 1 regression reports).
//!
//! Pins, on the in-repo z010 / z076 positions:
//! - the exact outcomes (ExactMinimal, strict plies) under a generous
//!   node budget,
//! - z010's exact bounded-probe visit count under the current default
//!   configuration (persistent BoundedTt + exact max+count threshold
//!   inversion + mate-in-3 leaf solver; 6,095 visits, re-measured on
//!   the integrated tree when PRs #183 and #186 were merged; any
//!   drift in the default path must update this anchor deliberately).
//!   PR #189 (Track F: TCA + Small-Tree GC, default-on) deliberately
//!   changed the default path again; the anchors in this file were
//!   re-measured on the rebased integrated tree at the PR #189
//!   integration (z010: 6,095 -> 6,008 visits; outcomes, strict
//!   plies and certified bounds unchanged).
//!   PR #192 (generalized rem<=3 disproof hand-dominance + non-root
//!   SharedBounds cap) changed the default path once more; the z010
//!   anchor was re-measured on the rebased integrated tree at the
//!   PR #192 integration (6,008 -> 6,009 visits; outcomes, strict
//!   plies and certified bounds unchanged).
//!   PR #194 (shallow OR sequential disproof, stall-triggered
//!   bottom-up warm-up, zero-alloc evasion movegen, rem==3 atk_cap
//!   widening) changed the default path once more; the anchors were
//!   re-measured on the rebased integrated tree at the PR #194
//!   integration (z010: 6,009 -> 6,454 visits; z076: 499 -> 429
//!   visits; outcomes, strict plies and certified bounds
//!   unchanged).
//!   PR #200 (A2-light: the ply-3 atk_cap widening predicate
//!   `can_drop_check_of_kind` replaced by
//!   `KingEscapeInfo::can_drop_mate1_candidate`) changed the default
//!   path once more; the anchors were re-measured on the rebased
//!   integrated tree at the PR #200 integration (z010: 6,454 ->
//!   6,381 visits; z076 unchanged at 429 visits; outcomes, strict
//!   plies and certified bounds unchanged), and
//! - the reach baseline for the opt-out comparison in
//!   `p3_probe_flags_regression.rs`: at an 8,000-step node budget
//!   the default configuration finishes z010's minimization
//!   (ExactMinimal), while the historical configuration
//!   (`RT_MIN_TT_LARGE=0` + `RT_MIN_AGG_MAXCOUNT=0`) does not.
//!   (The reach budget was 7,000 steps until the PR #194
//!   integration; on the integrated tree the default configuration
//!   reaches ExactMinimal at 7,500 steps and the historical
//!   configuration only at 9,000 steps, so the budget was
//!   re-measured to 8,000 with the contrast preserved.)
//!
//! Node budgets are deterministic counters (no deadline / no
//! cancellation is installed), so these assertions are machine
//! independent. This file lives in its own integration-test binary so
//! no other test can set the env vars in this process.

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::piece::Color;
use rust_tsume::proof::ProofDag;
use rust_tsume::shortest::{minimize_strict_mate_controlled, MinimizationPolicy, ShortestOutcome};
use std::sync::Arc;

const Z076_SFEN: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const Z010_SFEN: &str = "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1";

/// Node budget at which the historical opt-out configuration leaves z010
/// Incomplete while the default configuration (persistent BoundedTt +
/// exact max+count threshold inversion + mate-in-3 leaf solver)
/// reaches ExactMinimal.
const REACH_BUDGET: u64 = 8_000;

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
fn p3_defaults_on_keep_adopted_minimization_behavior() {
    // The env vars must be unset in this process; if a future harness
    // sets them globally this anchor would silently test the wrong
    // configuration.
    assert!(std::env::var("RT_MIN_TT_LARGE").is_err());
    assert!(std::env::var("RT_MIN_AGG_MAXCOUNT").is_err());
    // Track F (PR #189) is part of the default configuration now.
    assert!(std::env::var("RT_TCA").is_err());
    assert!(std::env::var("RT_SMALL_TREE_GC").is_err());

    let z010 = Board::from_sfen(Z010_SFEN).unwrap();
    let (dag, ub) = prove_exact_dag(&z010, 2_000_000);
    assert_eq!(ub, 21);

    // Generous budget: ExactMinimal with the adopted visit count.
    match minimize(&z010, ub, &dag, 2_000_000) {
        ShortestOutcome::ExactMinimal {
            strict_plies,
            stats,
            ..
        } => {
            assert_eq!(strict_plies, 19);
            assert_eq!(
                stats.bounded_visits, 6_381,
                "default-path probe visits drifted; if this change is \
                 deliberate, update the anchor and the PR record"
            );
        }
        other => panic!("expected ExactMinimal for z010, got {other:?}"),
    }

    // Reach baseline: the same minimization is within reach at the
    // tight budget under the default configuration.
    match minimize(&z010, ub, &dag, REACH_BUDGET) {
        ShortestOutcome::ExactMinimal { strict_plies, .. } => {
            assert_eq!(strict_plies, 19);
        }
        other => panic!("expected ExactMinimal for z010 at reach budget, got {other:?}"),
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
            assert_eq!(stats.bounded_visits, 429);
        }
        other => panic!("expected ExactMinimal for z076, got {other:?}"),
    }
}
