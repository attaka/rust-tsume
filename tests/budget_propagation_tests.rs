//! Regression tests for budget, total-cap, deadline, and cancellation
//! propagation across `check_composition` / `derive_sakui` sub-stages
//! (PR #229 z140 `--check` timeout fix).

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{check_composition_with_control, Completeness, MateStatus};
use rust_tsume::control::Control;
use rust_tsume::convention::ConventionRuleset;
use rust_tsume::derive::{derive_sakui_controlled, SakuiOutcome as DeriveOutcome};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::mudaai::select_nominal_pv_with_limit;
use rust_tsume::sakui::{
    analyze_line_controlled, defender_uniqueness, evaluate_unbounded_check_candidate_controlled,
    verify_sakui_budgeted_controlled, verify_sakui_controlled, AltBudgetPlan, DeciderCascadeConfig,
    DefenderUniqueness, PlyBudget, ProofBound, SakuiOutcome, Verdict,
};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn parse_line(moves: &[&str]) -> Vec<Move> {
    moves
        .iter()
        .map(|s| Move::from_usi(s).expect("valid USI move"))
        .collect()
}

/// 3-ply synthetic mate with multiple attacker checks and defender evasions.
fn three_ply_board_and_line() -> (Board, Vec<Move>) {
    // 3-ply synthetic mate from `issue223_stage3_yozume_r0_tests`.
    let board = Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(100_000);
    match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => {
            assert!(pv.len() >= 3, "expected >=3 ply mate, got {}", pv.len());
            (board, pv)
        }
        other => panic!("expected 3-ply mate, got {other:?}"),
    }
}

/// 1-ply mate with an alternative check and defender interpositions so
/// `defender_fails` and `is_mate_modulo_controlled` are exercised.
fn interposition_board_and_line() -> (Board, Vec<Move>) {
    let board = Board::from_sfen("4k4/9/4P4/9/4R4/9/9/9/4K4 b G 1").unwrap();
    let line = parse_line(&["G*5b"]);
    (board, line)
}

#[test]
fn select_nominal_pv_with_limit_respects_zero_limit_stop_and_deadline() {
    let (board, line) = interposition_board_and_line();

    // Zero node limit must bail out immediately without expanding to 500M.
    assert_eq!(
        select_nominal_pv_with_limit(&board, &line, None, None, Some(0)),
        None
    );

    // Pre-set stop flag must bail out immediately.
    let stop = Arc::new(AtomicBool::new(true));
    assert_eq!(
        select_nominal_pv_with_limit(&board, &line, Some(stop), None, Some(100_000)),
        None
    );

    // Expired deadline must bail out immediately.
    let past = Instant::now() - Duration::from_millis(1);
    assert_eq!(
        select_nominal_pv_with_limit(&board, &line, None, Some(past), Some(100_000)),
        None
    );
}

#[test]
fn verify_sakui_controlled_enforces_total_budget_and_stays_unknown() {
    // 11-ply corridor position with several checking alternatives so a tight
    // total budget is guaranteed to exhaust across alternatives.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(200_000);
    let line = match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => pv,
        other => panic!("expected mate on 11-ply corridor position, got {other:?}"),
    };

    let total_cap = 200u64;
    let plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 100,
            decider_multiplier: 2,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: Some(total_cap),
    };

    let rep = verify_sakui_budgeted_controlled(&board, &line, &plan, None, None);
    assert!(rep.line_valid, "line itself must still be validated");
    // Must not claim Complete when alternatives were starved by total_cap.
    assert_ne!(rep.outcome, SakuiOutcome::Complete);
    assert!(
        !rep.undecided_plies.is_empty(),
        "tight total budget must leave undecided plies"
    );

    let total_fast: u64 = rep.plies.iter().map(|p| p.fast_nodes_used).sum();
    let total_dec: u64 = rep.plies.iter().map(|p| p.decider_nodes_used).sum();
    assert!(
        total_fast + total_dec <= total_cap + 2_000,
        "total consumed nodes ({total_fast} fast + {total_dec} dec) must respect total_node_budget={total_cap}"
    );
}

#[test]
fn verify_sakui_controlled_respects_stop_and_expired_deadline() {
    let (board, line) = interposition_board_and_line();
    let plan = AltBudgetPlan::uniform(100_000).with_total_budget(100_000);

    let stop = Arc::new(AtomicBool::new(true));
    let r_stop = verify_sakui_controlled(&board, &line, &plan, Some(stop), None);
    assert_eq!(r_stop.outcome, SakuiOutcome::Unknown);
    assert!(!r_stop.holds);

    let past = Instant::now() - Duration::from_millis(1);
    let r_deadline = verify_sakui_controlled(&board, &line, &plan, None, Some(past));
    assert_eq!(r_deadline.outcome, SakuiOutcome::Unknown);
    assert!(!r_deadline.holds);
}

#[test]
fn defender_fails_modulo_charging_bounds_interposition_heavy_node() {
    // Position where defender is in check by a rook with drop interpositions
    // available (exercises `is_mate_modulo_controlled` inside `defender_fails`).
    let board = Board::from_sfen("4k4/9/9/9/4R4/9/9/9/4K4 b G 1").unwrap();
    let line = parse_line(&["G*5b"]);
    let plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 5,
            decider_multiplier: 1,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: Some(10),
    };
    let rep = verify_sakui_budgeted_controlled(&board, &line, &plan, None, None);
    let total_fast: u64 = rep.plies.iter().map(|p| p.fast_nodes_used).sum();
    let total_dec: u64 = rep.plies.iter().map(|p| p.decider_nodes_used).sum();
    assert!(
        total_fast + total_dec <= 200,
        "modulo charging must cap node usage tightly, got fast={total_fast}, dec={total_dec}"
    );
}

#[test]
fn analyze_line_controlled_respects_total_budget_stop_and_deadline() {
    let (board, line) = three_ply_board_and_line();

    // Zero total budget: line stays valid, but continuation lengths and
    // alternatives remain undetermined (never falsely Unique).
    let a_zero = analyze_line_controlled(&board, &line, 100_000, Some(0), None, None);
    assert!(a_zero.line_valid);
    assert_eq!(
        defender_uniqueness(&a_zero),
        DefenderUniqueness::Undetermined
    );
    assert!(a_zero.plies.iter().all(|p| p.chosen_mate_in.is_none()));
    assert!(a_zero
        .plies
        .iter()
        .flat_map(|p| p.alternatives.iter())
        .all(|alt| alt.verdict == Verdict::Unknown));

    // Pre-set stop flag: line check itself aborts cleanly.
    let stop = AtomicBool::new(true);
    let a_stop = analyze_line_controlled(&board, &line, 100_000, Some(100_000), Some(&stop), None);
    assert!(!a_stop.line_valid);
    assert_eq!(
        defender_uniqueness(&a_stop),
        DefenderUniqueness::Undetermined
    );

    // Expired deadline: line check aborts cleanly.
    let past = Instant::now() - Duration::from_millis(1);
    let a_past = analyze_line_controlled(&board, &line, 100_000, Some(100_000), None, Some(past));
    assert!(!a_past.line_valid);
    assert_eq!(
        defender_uniqueness(&a_past),
        DefenderUniqueness::Undetermined
    );
}

#[test]
fn evaluate_unbounded_check_candidate_controlled_exits_early_on_unknown_and_respects_control() {
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mv = Move::from_usi("9b8a+").unwrap();

    // Pre-expired deadline returns Unknown immediately without running solvers.
    let past = Instant::now() - Duration::from_millis(1);
    let mut ctl_past = Control::new(None, Some(past), Some(200_000));
    let b_past =
        evaluate_unbounded_check_candidate_controlled(&board, mv, 50_000, &mut ctl_past, None);
    assert_eq!(b_past, ProofBound::unknown());
    assert_eq!(ctl_past.nodes_used(), 0);

    // Pre-set stop flag returns Unknown immediately.
    let stop = Arc::new(AtomicBool::new(true));
    let mut ctl_stop = Control::new(Some(stop.as_ref()), None, Some(200_000));
    let b_stop = evaluate_unbounded_check_candidate_controlled(
        &board,
        mv,
        50_000,
        &mut ctl_stop,
        Some(stop.clone()),
    );
    assert_eq!(b_stop, ProofBound::unknown());
    assert_eq!(ctl_stop.nodes_used(), 0);

    // Tiny total budget: stops on the first Unknown evasion and charges nodes
    // back to the shared Control instead of spawning unbounded fresh solvers.
    let mut ctl_tiny = Control::new(None, None, Some(20));
    let b_tiny = evaluate_unbounded_check_candidate_controlled(&board, mv, 10, &mut ctl_tiny, None);
    assert_eq!(b_tiny, ProofBound::unknown());
    assert!(
        ctl_tiny.nodes_used() <= 100,
        "shared Control must stay bounded after early exit on Unknown, got {}",
        ctl_tiny.nodes_used()
    );
}

#[test]
fn check_composition_with_control_propagates_stop_and_deadline() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();

    let stop = Arc::new(AtomicBool::new(true));
    let r_stop = check_composition_with_control(
        &board,
        100_000,
        100_000,
        &ConventionRuleset::DEFAULT,
        Some(stop),
        None,
    );
    assert_eq!(r_stop.mate_status, MateStatus::Unknown);
    assert_eq!(r_stop.completeness, Completeness::Unknown);
    assert!(r_stop.defects.is_empty());

    let past = Instant::now() - Duration::from_millis(1);
    let r_past = check_composition_with_control(
        &board,
        100_000,
        100_000,
        &ConventionRuleset::DEFAULT,
        None,
        Some(past),
    );
    assert_eq!(r_past.mate_status, MateStatus::Unknown);
    assert_eq!(r_past.completeness, Completeness::Unknown);
    assert!(r_past.defects.is_empty());

    // Zero alt_budget on a valid 3-ply problem: mate is still proven, but
    // completeness stays Unknown (no fabricated defect).
    let (b3, _) = three_ply_board_and_line();
    let d3 = derive_sakui_controlled(&b3, 100_000, 0, None, None);
    match d3 {
        DeriveOutcome::Derived(d) => {
            assert!(d.flags.surplus_undetermined);
            assert!(d.flags.yozume_undetermined || !d.yozume.p_star_complete);
        }
        other => panic!("expected Derived with zero alt_budget, got {other:?}"),
    }
}
