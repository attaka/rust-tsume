//! P3 stage 1 regression: the opt-out path. With the D1 large
//! capacity and the D3 max+count aggregation explicitly disabled
//! (`RT_MIN_TT_LARGE=0`, `RT_MIN_AGG_MAXCOUNT=0`), minimization is
//! byte-identical to the historical pre-adoption search (sum
//! aggregation at the `1 << 15` capacity), while every verdict,
//! certified bound and minimality result is unchanged — the adopted
//! defaults change convergence speed only.
//!
//! Since PR #189 (Track F) made TCA and Small-Tree GC default-on in
//! the same tables, the historical configuration additionally
//! requires `RT_TCA=0` and `RT_SMALL_TREE_GC=0`; with all four
//! opt-outs applied the historical visit counts below are restored
//! exactly (re-verified on the integrated tree at the PR #189
//! integration).
//!
//! PR #192 (generalized rem<=3 disproof hand-dominance + non-root
//! SharedBounds cap) is not behind an opt-out flag, so it also moves
//! the opt-out path's counts: the z010 anchor below was re-measured
//! on the rebased integrated tree at the PR #192 integration
//! (7,747 -> 7,735 visits; outcomes, strict plies and certified
//! bounds unchanged).
//!
//! PR #194 (shallow OR sequential disproof, stall-triggered
//! bottom-up warm-up, zero-alloc evasion movegen, rem==3 atk_cap
//! widening) is likewise not behind an opt-out flag, so it also
//! moves the opt-out path's counts: the anchors below were
//! re-measured on the rebased integrated tree at the PR #194
//! integration (z010: 7,735 -> 7,433 visits; z076: 521 -> 432
//! visits; outcomes, strict plies and certified bounds unchanged).
//!
//! PR #200 (A2-light: the ply-3 atk_cap widening predicate
//! `can_drop_check_of_kind` replaced by
//! `KingEscapeInfo::can_drop_mate1_candidate`) is likewise active
//! on the opt-out path (it is not one of the four opt-outs above),
//! so it also moves the opt-out path's counts: the z010 anchor
//! below was re-measured on the rebased integrated tree at the
//! PR #200 integration (7,433 -> 7,394 visits; z076 unchanged at
//! 432 visits; outcomes, strict plies and certified bounds
//! unchanged).
//!
//! Companion to `p3_probe_default_regression.rs`, which pins the
//! default (opted-in) behavior on the same positions and budget:
//! - z010 at an 8,000-step budget: Incomplete with the opt-outs,
//!   ExactMinimal (19 plies) by default. The probe's visit count
//!   rises from 6,381 (default configuration after PRs #189, #192,
//!   #194 and #200: persistent BoundedTt + exact max+count
//!   threshold inversion + mate-in-3 leaf solver + TCA +
//!   Small-Tree GC + generalized rem<=3 disproof hand-dominance +
//!   shallow OR sequential disproof / bottom-up warm-up / rem==3
//!   atk_cap widening with the can_drop_mate1_candidate ply-3
//!   predicate)
//!   to 7,394 with the D1/D3 and Track F opt-outs applied (the
//!   historical count itself moved from 7,747 at the PR #192
//!   integration, from 7,735 at the PR #194 integration and from
//!   7,433 at the PR #200 integration because none of those changes
//!   is behind an opt-out; before PR #192 it had
//!   been unchanged since the re-measurement on the integrated
//!   tree when PRs #183 and #186 were merged). The shared reach
//!   budget was re-measured from 7,000 to 8,000 steps at the
//!   PR #194 integration (default reaches at 7,500 steps, the
//!   historical configuration only at 9,000 steps).
//! - z076 under a generous budget: ExactMinimal (9 plies) in both
//!   configurations — the opt-outs change convergence speed only
//!   (429 -> 432 visits).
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

/// Same budget as the default-path anchor: out of reach here,
/// reachable there.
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
fn p3_opt_outs_restore_historical_minimization_behavior() {
    // Must run before any minimization in this process (the env
    // reads are OnceLock-cached).
    std::env::set_var("RT_MIN_TT_LARGE", "0");
    std::env::set_var("RT_MIN_AGG_MAXCOUNT", "0");
    // Track F (PR #189) opt-outs: restore the pre-Track-F search.
    std::env::set_var("RT_TCA", "0");
    std::env::set_var("RT_SMALL_TREE_GC", "0");

    let z010 = Board::from_sfen(Z010_SFEN).unwrap();
    let (dag, ub) = prove_exact_dag(&z010, 2_000_000);
    assert_eq!(ub, 21);

    // Generous budget: identical outcome, with the historical
    // visit count.
    match minimize(&z010, ub, &dag, 2_000_000) {
        ShortestOutcome::ExactMinimal {
            strict_plies,
            stats,
            ..
        } => {
            assert_eq!(strict_plies, 19);
            assert_eq!(
                stats.bounded_visits, 7_394,
                "opt-out probe visits drifted from the recorded \
                 historical measurement; update deliberately if the \
                 change is intended"
            );
        }
        other => panic!("expected ExactMinimal for z010, got {other:?}"),
    }

    // The budget the default configuration meets does not suffice
    // here, with no change to the certified result when it does
    // finish (above).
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
            assert_eq!(stats.bounded_visits, 432);
        }
        other => panic!("expected ExactMinimal for z076, got {other:?}"),
    }
}
