use rust_tsume::board::Board;
use rust_tsume::check::{check_composition, MateStatus};
use rust_tsume::control::StopReason;
use rust_tsume::convention::{CertificationStatus, LengthKind};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::fast_solve::{
    solve_fast, solve_fast_with_config, FastSolveConfig, FastSolveOutcome, FastSolveStage,
    SolveAssumption,
};
use rust_tsume::solver::verify_pv_for;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn fast_solve_limits_independent_proof_replay() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let result = solve_fast(&board, 1);
    match result.outcome {
        FastSolveOutcome::Unknown(u) => {
            assert_eq!(u.stop_reason, Some(StopReason::NodeBudget));
            assert_eq!(u.stopped_stage, FastSolveStage::ProofVerification);
            assert_eq!(u.mate_status, MateStatus::Unknown);
        }
        other => panic!("expected replay budget exhaustion, got {other:?}"),
    }
    // Control records the first attempted step beyond the limit.
    assert_eq!(result.stats.proof_replay_nodes, 2);
}

#[test]
fn fast_solve_proves_and_extracts_mate_without_composition_search() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let result = solve_fast(&board, 100_000);
    assert_eq!(result.assumption, SolveAssumption::CompletenessAssumed);
    match result.outcome {
        FastSolveOutcome::Mate {
            pv,
            pv_minimal,
            proven_bound_strict,
            certificate_ref,
            lengths,
            author_intent_asserted,
        } => {
            assert!(pv_minimal);
            assert_eq!(pv.len(), 1);
            assert_eq!(proven_bound_strict, 1);
            assert!(verify_pv_for(&board, &pv, board.turn));
            assert!(certificate_ref.proof_dag_nodes > 0);
            assert_eq!(lengths.strict.kind, LengthKind::StrictRedundant);
            assert_eq!(
                lengths.strict.certification,
                CertificationStatus::CertifiedExact
            );
            assert!(!author_intent_asserted);
        }
        other => panic!("expected mate, got {other:?}"),
    }
    assert_eq!(result.stats.verification_nodes, 0);
    assert!(result.stats.proof_search_visits > 0);
}

#[test]
fn fast_solve_handles_known_3ply_work_with_zero_verification_nodes() {
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let fast = solve_fast(&board, 2_000_000);
    assert_eq!(fast.assumption, SolveAssumption::CompletenessAssumed);
    assert_eq!(fast.stats.verification_nodes, 0);
    match &fast.outcome {
        FastSolveOutcome::Mate {
            pv,
            pv_minimal,
            proven_bound_strict,
            ..
        } => {
            assert!(*pv_minimal);
            assert_eq!(pv.len(), 3);
            assert_eq!(*proven_bound_strict, 9);
        }
        other => panic!("expected mate on z076, got {other:?}"),
    }

    // Compare against check_composition on the same board: fast_solve returns
    // the same nominal line without performing verification-only search.
    let legacy = check_composition(&board, 2_000_000, 2_000_000);
    let legacy_sol = legacy.solution.expect("legacy check must solve");
    if let FastSolveOutcome::Mate { pv, .. } = fast.outcome {
        assert_eq!(pv, legacy_sol.line);
    }
}

#[test]
fn fast_solve_reports_no_mate_without_composition_search() {
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b - 1").unwrap();
    let result = solve_fast(&board, 100_000);
    assert_eq!(result.assumption, SolveAssumption::CompletenessAssumed);
    assert_eq!(result.outcome, FastSolveOutcome::NoMate);
    assert_eq!(result.stats.verification_nodes, 0);
}

#[test]
fn exhausted_budget_is_unknown_and_preserves_search_counters() {
    // This problem requires a real search, so a one-visit budget cannot
    // establish either mate or no-mate.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut solver = DfpnSolver::new(1);
    let (visits, nodes) = match solver.solve(&board) {
        DfpnResult::Unknown { visits, nodes } => (visits, nodes),
        other => panic!("expected budget exhaustion, got {other:?}"),
    };
    let result = solve_fast(&board, 1);
    assert_eq!(result.assumption, SolveAssumption::CompletenessAssumed);
    match result.outcome {
        FastSolveOutcome::Unknown(u) => {
            assert_eq!(u.stop_reason, Some(StopReason::NodeBudget));
            assert_eq!(u.stopped_stage, FastSolveStage::MateSearch);
            assert_eq!(u.mate_status, MateStatus::Unknown);
        }
        other => panic!("expected Unknown, got {other:?}"),
    }
    assert_eq!(result.stats.proof_search_visits, visits);
    assert_eq!(result.stats.proof_search_nodes, nodes);
    assert_eq!(result.stats.proof_replay_nodes, 0);
    assert_eq!(result.stats.verification_nodes, 0);
}

#[test]
fn fast_solve_zero_budget_deadline_and_cancellation_return_unknown() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();

    let zero = solve_fast(&board, 0);
    match zero.outcome {
        FastSolveOutcome::Unknown(u) => {
            assert_eq!(u.stop_reason, Some(StopReason::NodeBudget));
            assert_eq!(u.stopped_stage, FastSolveStage::MateSearch);
            assert_eq!(u.mate_status, MateStatus::Unknown);
        }
        other => panic!("expected Unknown on zero budget, got {other:?}"),
    }

    let timeout_cfg = FastSolveConfig::new(100_000).with_time_limit(Duration::ZERO);
    let timed_out = solve_fast_with_config(&board, &timeout_cfg);
    match timed_out.outcome {
        FastSolveOutcome::Unknown(u) => {
            assert_eq!(u.stop_reason, Some(StopReason::Deadline));
            assert_eq!(u.stopped_stage, FastSolveStage::MateSearch);
        }
        other => panic!("expected Unknown on zero time limit, got {other:?}"),
    }

    let stop = Arc::new(AtomicBool::new(true));
    let cancel_cfg = FastSolveConfig::new(100_000).with_stop(stop);
    let cancelled = solve_fast_with_config(&board, &cancel_cfg);
    match cancelled.outcome {
        FastSolveOutcome::Unknown(u) => {
            assert_eq!(u.stop_reason, Some(StopReason::Cancelled));
            assert_eq!(u.stopped_stage, FastSolveStage::MateSearch);
        }
        other => panic!("expected Unknown on cancelled stop flag, got {other:?}"),
    }
}

#[test]
fn fast_solve_keeps_unconfirmed_shortest_mate_as_unknown() {
    // On z076, a 268-visit budget is enough for df-pn to prove a mate (9+ plies)
    // while `refine_mate` exhausts the budget before confirming `pv_minimal`.
    // Entry 1 must NOT report an unconfirmed-shortest PV as `Mate`.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut probe = DfpnSolver::new(268);
    assert!(
        matches!(
            probe.solve(&board),
            DfpnResult::Mate {
                pv_minimal: false,
                ..
            }
        ),
        "fixture must prove mate without confirming shortest length"
    );
    let res = solve_fast(&board, 268);
    match res.outcome {
        FastSolveOutcome::Unknown(u) => {
            assert_eq!(u.stopped_stage, FastSolveStage::ShortestRefinement);
            assert_eq!(u.mate_status, MateStatus::ProvenMate);
            assert!(u.partial_proven_bound_strict.is_some());
            assert!(u.partial_pv.is_some());
        }
        other => panic!("expected Unknown at ShortestRefinement, got {other:?}"),
    }
    assert_eq!(res.stats.verification_nodes, 0);
}
