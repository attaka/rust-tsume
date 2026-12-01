//! S-6: Counterexample, differential, and boundary tests for Phase S
//! shortest-mate minimization (`rust_tsume::shortest`).

use rust_tsume::board::Board;
use rust_tsume::control::{Control, StopReason};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::piece::Color;
use rust_tsume::proof::{check_proof_dag_for, ProofDag, ProofId};
use rust_tsume::shortest::{
    minimize_strict_mate_controlled, MateLen, MinimizationPolicy, SharedBounds, ShortestOutcome,
};
use rust_tsume::solver::{verify_pv_excl, verify_pv_for};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const Z076_SFEN: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const Z010_SFEN: &str = "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1";

fn ctl_budget(budget: u64) -> Control<'static> {
    Control::new(None, None, Some(budget))
}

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
fn shorter_mate_outside_initial_proof_dag_is_never_pruned() {
    // `with_def_p` has a strict 3-ply mate (because defender can interpose p).
    // `extra_atk_g` adds an attacker Gold, which enables a 1-ply G*5b mate not
    // present in `with_def_p`'s 3-ply ProofDag, while `with_def_p`'s DAG still
    // remains a strictly valid 3-ply proof on `extra_atk_g`.
    let with_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let extra_atk_g = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b Gp 1").unwrap();

    let (long_dag, long_ub) = prove_exact_dag(&with_def_p, 200_000);
    assert_eq!(long_ub, 3);
    assert!(check_proof_dag_for(&extra_atk_g, &long_dag, Color::Black));

    for policy in [
        MinimizationPolicy::ProofDagGuided,
        MinimizationPolicy::KhBoundedDfpn,
    ] {
        let mut ctl = ctl_budget(500_000);
        let out = minimize_strict_mate_controlled(
            &extra_atk_g,
            Color::Black,
            long_ub,
            Some(&long_dag),
            policy,
            &mut ctl,
        );
        match out {
            ShortestOutcome::ExactMinimal {
                strict_plies,
                pv,
                proof_dag,
                ..
            } => {
                assert_eq!(
                    strict_plies, 1,
                    "policy={policy:?} missed shorter 1-ply mate"
                );
                assert_eq!(pv.len(), 1);
                assert!(verify_pv_for(&extra_atk_g, &pv, Color::Black));
                assert!(check_proof_dag_for(&extra_atk_g, &proof_dag, Color::Black));
            }
            other => panic!("expected ExactMinimal(1) for {policy:?}, got {other:?}"),
        }
    }
}

#[test]
fn tight_upper_bound_exact_minimality_and_disproof_caching_on_z076_and_3ply() {
    let small_3 = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let z076 = Board::from_sfen(Z076_SFEN).unwrap();

    for (label, board, expected_min) in [("small_3", small_3, 3usize), ("z076", z076, 9usize)] {
        let (dag, ub) = prove_exact_dag(&board, 2_000_000);
        let mut ctl = ctl_budget(2_000_000);
        let out = minimize_strict_mate_controlled(
            &board,
            Color::Black,
            ub,
            Some(&dag),
            MinimizationPolicy::ProofDagGuided,
            &mut ctl,
        );
        match out {
            ShortestOutcome::ExactMinimal {
                strict_plies,
                pv,
                proof_dag,
                stats,
            } => {
                assert_eq!(strict_plies, expected_min, "board={label}");
                assert_eq!(pv.len(), expected_min, "board={label}");
                assert!(verify_pv_for(&board, &pv, Color::Black));
                assert!(check_proof_dag_for(&board, &proof_dag, Color::Black));
                assert!(
                    stats.disproof_entries > 0,
                    "expected disproven_len entries for strict_plies-2 ({label})"
                );
            }
            other => panic!("expected ExactMinimal for {label}, got {other:?}"),
        }
    }
}

#[test]
fn differential_parity_against_oracle_solve() {
    // Diverse small shogi positions: single-king (black & white), multi-ply
    // interposition, double-king reverse check, uchifuzume edge case, and cycle.
    let cases = [
        ("mate1_black", "8k/9/8P/9/9/9/9/9/7R1 b G 1"),
        ("mate1_white", "1r7/9/9/9/9/9/p8/9/K8 w g 1"),
        ("mate3_interpose", "3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1"),
        ("mate1_with_g", "3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b Gp 1"),
        // Reverse check with double kings (attacker black has K on 5i, mates via +R/+B or drop).
        ("double_king_mate", "7k1/9/7PP/9/9/9/9/9/4K2R1 b G 1"),
        // Uchifuzume: lone pawn drop P*1b in front of boxed-in king is illegal -> NoMate.
        ("uchifuzume_nomate", "7lk/7p1/8P/9/9/9/9/9/9 b P 1"),
        // Lone gold or perpetual rook cycle -> NoMate.
        ("lone_gold_nomate", "9/9/9/9/4k4/9/9/9/9 b G 1"),
        ("rook_cycle_nomate", "9/9/9/9/4k4/9/9/9/4R4 b - 1"),
    ];

    for (name, sfen) in cases {
        let board = Board::from_sfen(sfen).unwrap();
        let (ov, n) = oracle_solve(&board, 200_000);
        assert_ne!(ov, OracleVerdict::Unknown, "oracle capped on {name} ({n})");

        match ov {
            OracleVerdict::Mate(d) => {
                let expected = d as usize;
                let looser_ub = expected + 2;
                for policy in [
                    MinimizationPolicy::ProofDagGuided,
                    MinimizationPolicy::KhBoundedDfpn,
                ] {
                    let mut ctl = ctl_budget(500_000);
                    let out = minimize_strict_mate_controlled(
                        &board, board.turn, looser_ub, None, policy, &mut ctl,
                    );
                    match out {
                        ShortestOutcome::ExactMinimal {
                            strict_plies,
                            pv,
                            proof_dag,
                            ..
                        } => {
                            assert_eq!(
                                strict_plies, expected,
                                "mismatch on {name} under {policy:?}"
                            );
                            assert_eq!(pv.len(), expected);
                            assert!(verify_pv_for(&board, &pv, board.turn));
                            assert!(check_proof_dag_for(&board, &proof_dag, board.turn));
                        }
                        other => panic!("expected ExactMinimal({expected}) on {name} ({policy:?}), got {other:?}"),
                    }
                }
            }
            OracleVerdict::NoMate => {
                for policy in [
                    MinimizationPolicy::ProofDagGuided,
                    MinimizationPolicy::KhBoundedDfpn,
                ] {
                    let mut ctl = ctl_budget(20_000);
                    let out = minimize_strict_mate_controlled(
                        &board, board.turn, 3, None, policy, &mut ctl,
                    );
                    assert!(
                        !matches!(out, ShortestOutcome::ExactMinimal { .. }),
                        "NoMate {name} must never yield ExactMinimal under {policy:?}"
                    );
                }
            }
            OracleVerdict::Unknown => unreachable!(),
        }
    }
}

#[test]
fn ghi_finite_vs_unbounded_disproof_and_cycle_soundness() {
    let mate1 = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
    let mut bounds = SharedBounds::new(true);

    // Recording a finite 3-ply disproof on a board disproves rem <= 3,
    // NEVER disproves rem = 5 or UNBOUNDED.
    let probe_board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    bounds.record_disproof(&probe_board, Color::Black, MateLen::from_plies(3));
    let (dlen, plen) = bounds.final_range(&probe_board, Color::Black);
    assert_eq!(dlen, MateLen::from_plies(3));
    assert!(MateLen::from_plies(3) <= dlen);
    assert!(!(MateLen::from_plies(5) <= dlen));
    assert!(dlen < plen);

    // Infinite / unbounded disproof dominates all finite horizons.
    bounds.record_unbounded_disproof(&mate1, Color::Black);
    let (d_inf, _) = bounds.final_range(&mate1, Color::Black);
    assert_eq!(d_inf, MateLen::UNBOUNDED);
    assert!(MateLen::from_plies(99) <= d_inf);

    // Cyclic lone-rook position must never yield ExactMinimal under bounded shortening
    // (root-contained perpetual check disproof yields Incomplete without spurious proof).
    let rook_cycle = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
    let mut ctl = ctl_budget(50_000);
    let cycle_out = minimize_strict_mate_controlled(
        &rook_cycle,
        Color::Black,
        5,
        None,
        MinimizationPolicy::ProofDagGuided,
        &mut ctl,
    );
    assert!(
        matches!(
            cycle_out,
            ShortestOutcome::Incomplete {
                best_proof: None,
                ..
            }
        ),
        "unexpected outcome on cyclic rook position: {cycle_out:?}"
    );
}

#[test]
fn rejects_invalid_or_covering_only_initial_proof_and_respects_boundaries() {
    let with_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let no_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b - 1").unwrap();
    let wrong_board = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();

    let (cov_dag, _) = prove_exact_dag(&with_def_p, 200_000);
    let (wrong_dag, _) = prove_exact_dag(&wrong_board, 200_000);

    // 1. Covering-only DAG (fails strict check on `no_def_p`) and unrelated DAG
    //    must be safely rejected; search still finds true 1-ply minimal mate.
    for bad_dag in [&cov_dag, &wrong_dag] {
        let mut ctl = ctl_budget(200_000);
        let out = minimize_strict_mate_controlled(
            &no_def_p,
            Color::Black,
            3,
            Some(bad_dag),
            MinimizationPolicy::ProofDagGuided,
            &mut ctl,
        );
        match out {
            ShortestOutcome::ExactMinimal {
                strict_plies,
                pv,
                proof_dag,
                ..
            } => {
                assert_eq!(strict_plies, 1);
                assert!(verify_pv_for(&no_def_p, &pv, Color::Black));
                assert!(check_proof_dag_for(&no_def_p, &proof_dag, Color::Black));
            }
            other => panic!(
                "expected ExactMinimal(1) after rejecting invalid initial_proof, got {other:?}"
            ),
        }
    }

    // Also reject structurally tampered DAG (root pointing to OOB node id).
    let mut bad_arena = ProofDag::new();
    bad_arena.set_root(ProofId(9999));
    let bad_arc = Arc::new(bad_arena);
    let mut ctl = ctl_budget(200_000);
    let out = minimize_strict_mate_controlled(
        &wrong_board,
        Color::Black,
        1,
        Some(&bad_arc),
        MinimizationPolicy::ProofDagGuided,
        &mut ctl,
    );
    assert!(matches!(
        out,
        ShortestOutcome::ExactMinimal {
            strict_plies: 1,
            ..
        }
    ));

    // 2. Boundary inputs: wrong attacker color, ub == 0, ub == 1, even ub == 4.
    let mut ctl = ctl_budget(10_000);
    assert!(matches!(
        minimize_strict_mate_controlled(
            &wrong_board,
            Color::White,
            1,
            None,
            MinimizationPolicy::ProofDagGuided,
            &mut ctl
        ),
        ShortestOutcome::Incomplete {
            best_proof: None,
            ..
        }
    ));
    assert!(matches!(
        minimize_strict_mate_controlled(
            &wrong_board,
            Color::Black,
            0,
            None,
            MinimizationPolicy::ProofDagGuided,
            &mut ctl
        ),
        ShortestOutcome::Incomplete {
            best_plies: 0,
            best_proof: None,
            ..
        }
    ));
    assert!(matches!(
        minimize_strict_mate_controlled(
            &with_def_p,
            Color::Black,
            4,
            None,
            MinimizationPolicy::ProofDagGuided,
            &mut ctl
        ),
        ShortestOutcome::ExactMinimal {
            strict_plies: 3,
            ..
        }
    ));
}

#[test]
fn budget_deadline_and_cancellation_return_incomplete_or_unknown() {
    let z010 = Board::from_sfen(Z010_SFEN).unwrap();

    // 1. Tiny node budget -> Incomplete with StopReason::NodeBudget.
    let mut ctl_budget = ctl_budget(1);
    let out_b = minimize_strict_mate_controlled(
        &z010,
        Color::Black,
        25,
        None,
        MinimizationPolicy::KhBoundedDfpn,
        &mut ctl_budget,
    );
    assert!(matches!(
        out_b,
        ShortestOutcome::Incomplete {
            stop_reason: Some(StopReason::NodeBudget),
            ..
        }
    ));

    // 2. Already-expired deadline -> Incomplete with StopReason::Deadline.
    let mut ctl_dl = Control::new(None, Some(Instant::now() - Duration::from_millis(5)), None);
    let out_dl = minimize_strict_mate_controlled(
        &z010,
        Color::Black,
        25,
        None,
        MinimizationPolicy::ProofDagGuided,
        &mut ctl_dl,
    );
    assert!(matches!(
        out_dl,
        ShortestOutcome::Incomplete {
            stop_reason: Some(StopReason::Deadline),
            ..
        }
    ));

    // 3. Cancellation flag -> Incomplete with StopReason::Cancelled.
    let stop = Arc::new(AtomicBool::new(true));
    let mut ctl_cancel = Control::new(Some(&stop), None, None);
    let out_c = minimize_strict_mate_controlled(
        &z010,
        Color::Black,
        25,
        None,
        MinimizationPolicy::ProofDagGuided,
        &mut ctl_cancel,
    );
    assert!(matches!(
        out_c,
        ShortestOutcome::Incomplete {
            stop_reason: Some(StopReason::Cancelled),
            ..
        }
    ));

    // 4. DfpnSolver cancellation during post-search -> Unknown (never false NoMate/minimal).
    let mut solver = DfpnSolver::new(2_000_000);
    let z076 = Board::from_sfen(Z076_SFEN).unwrap();
    let stop2 = Arc::new(AtomicBool::new(true));
    stop2.store(true, Ordering::Relaxed);
    solver.set_cancellation(Some(stop2), None);
    assert!(matches!(solver.solve(&z076), DfpnResult::Unknown { .. }));
}

#[test]
fn mode_transitions_and_kh_vs_guided_parity_on_z076_and_z010() {
    let z076 = Board::from_sfen(Z076_SFEN).unwrap();
    let z010 = Board::from_sfen(Z010_SFEN).unwrap();

    // Reuse one solver across ProofOnly -> ProofDagOnly -> Full on z076.
    let mut solver = DfpnSolver::new(2_000_000);
    solver.set_solve_mode(SolveMode::ProofOnly);
    assert!(matches!(
        solver.solve(&z076),
        DfpnResult::Mate {
            pv_minimal: false,
            ..
        }
    ));
    solver.set_solve_mode(SolveMode::ProofDagOnly);
    assert!(matches!(
        solver.solve(&z076),
        DfpnResult::Mate {
            pv_minimal: false,
            ..
        }
    ));
    assert!(solver.last_proof_dag().is_some());
    solver.set_solve_mode(SolveMode::Full);
    match solver.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(pv_minimal);
            assert_eq!(pv.len(), 3);
            assert!(verify_pv_excl(&z076, &pv));
        }
        other => panic!("expected minimal Mate in Full mode, got {other:?}"),
    }

    // KhBoundedDfpn vs ProofDagGuided must reach identical minimal length on z076 and z010.
    for (name, board) in [("z076", z076), ("z010", z010)] {
        let mut results = Vec::new();
        for policy in [
            MinimizationPolicy::KhBoundedDfpn,
            MinimizationPolicy::ProofDagGuided,
        ] {
            let mut s = DfpnSolver::new(5_000_000);
            s.set_minimization_policy(policy);
            match s.solve(&board) {
                DfpnResult::Mate { pv, pv_minimal, .. } => {
                    assert!(
                        pv_minimal,
                        "{name} {policy:?} did not complete minimal proof"
                    );
                    assert!(verify_pv_excl(&board, &pv));
                    let stats = s.last_shortest_stats().expect("ShortestStats missing");
                    assert!(stats.iterations >= 1);
                    results.push(pv.len());
                }
                other => panic!("expected minimal Mate on {name} ({policy:?}), got {other:?}"),
            }
        }
        assert_eq!(
            results[0], results[1],
            "KH vs Guided minimal length differed on {name}"
        );
    }
}
