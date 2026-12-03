//! S-6: Counterexample, differential, and boundary tests for Phase S
//! shortest-mate minimization (`rust_tsume::shortest`).

use rust_tsume::board::Board;
use rust_tsume::control::{Control, StopReason};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::piece::Color;
use rust_tsume::proof::{check_proof_dag_for, ProofDag, ProofId};
use rust_tsume::shortest::{
    graph_model::{
        minimize_graph_mate, solve_graph_within, GraphOutcome, GraphSharedBounds, GraphVerdict,
    },
    minimize_strict_mate_controlled, minimize_strict_mate_with_bounds, DisproofSeedPolicy, MateLen,
    MinimizationPolicy, SharedBounds, ShortestOutcome,
};
use rust_tsume::solver::{verify_pv_excl, verify_pv_for};
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, mate_within, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn, GHI_COUNTEREXAMPLE,
};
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
    let with_def_p = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let extra_atk_g = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b Gp 1").unwrap();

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
    let small_3 = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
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
        // The case list includes synthetic, materially impossible positions.
        let board = Board::from_sfen_unchecked(sfen).unwrap();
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
    let probe_board = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let checkless_board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b - 1").unwrap();
    let mut bounds = SharedBounds::new(Color::Black, true);
    let mut ctl = ctl_budget(200_000);

    // Verified finite 1-ply disproof on a 3-ply mate board disproves rem <= 1,
    // NEVER disproves rem = 3 or UNBOUNDED.
    assert_eq!(
        bounds.record_verified_disproof(&probe_board, MateLen::from_plies(1), &mut ctl),
        Ok(true)
    );
    let (dlen, plen) = bounds.final_range(&probe_board, Color::Black);
    assert_eq!(dlen, MateLen::from_plies(1));
    assert!(MateLen::from_plies(1) <= dlen);
    assert!(!(MateLen::from_plies(3) <= dlen));
    assert!(dlen < plen);

    // Verified unbounded disproof (trivially checkless position) dominates all finite horizons.
    assert_eq!(
        bounds.record_verified_disproof(&checkless_board, MateLen::UNBOUNDED, &mut ctl),
        Ok(true)
    );
    let (d_inf, _) = bounds.final_range(&checkless_board, Color::Black);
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
    let with_def_p = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let no_def_p = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b - 1").unwrap();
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

#[test]
fn adversarial_c5_stale_stopgap_and_disproof_seed_policy_soundness() {
    // 1. Reproduce Cycle 5's stale history_dependent collapse: GraphDfpn(StaleStopgap)
    //    falsely returns NoMate on GHI_COUNTEREXAMPLE, while `graph_model` solves it
    //    accurately via rep_deps path-verification & unsharing.
    let g = decode(GHI_COUNTEREXAMPLE);
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: true,
        share: true,
    };
    assert_eq!(
        GraphDfpn::with_mode(&g, cfg, GMode::StaleStopgap)
            .solve_root()
            .0,
        GVerdict::NoMate
    );
    let ref_dist = reference_solve(&g)[0].expect("GHI_COUNTEREXAMPLE root must be Mate");
    let (got_min, _ghi_repairs, root_reps_empty) =
        minimize_graph_mate(&g, 0, ref_dist + 4, 100_000);
    assert_eq!(got_min, Some(ref_dist));
    assert!(root_reps_empty);

    // 2. Compare DisproofSeedPolicy::{Off, CertifiedAcyclic} on Shogi positions.
    let z076 = Board::from_sfen(Z076_SFEN).unwrap();
    let z010 = Board::from_sfen(Z010_SFEN).unwrap();
    for (name, board, expected_len) in [("z076", z076, 3usize), ("z010", z010, 19usize)] {
        for seed_policy in [
            DisproofSeedPolicy::Off,
            DisproofSeedPolicy::CertifiedAcyclic,
        ] {
            let mut solver = DfpnSolver::new(5_000_000);
            solver.set_disproof_seed_policy(seed_policy);
            // Method A is a separate disproof-seeding channel and is
            // on by default; disable it so this comparison isolates
            // DisproofSeedPolicy (with Policy::Off, nothing may be
            // seeded at all).
            solver.set_tt_disproof_transfer(false);
            match solver.solve(&board) {
                DfpnResult::Mate { pv, pv_minimal, .. } => {
                    assert!(pv_minimal, "{name} {seed_policy:?}");
                    assert_eq!(pv.len(), expected_len, "{name} {seed_policy:?}");
                    assert!(verify_pv_excl(&board, &pv));
                    let stats = solver.last_shortest_stats().unwrap();
                    if seed_policy == DisproofSeedPolicy::Off {
                        assert_eq!(stats.seeded_disproofs, 0);
                    }
                }
                other => panic!("expected Mate on {name} ({seed_policy:?}), got {other:?}"),
            }
        }
    }
}

#[test]
fn shared_bounds_is_bound_to_single_attacker_color() {
    let black_3 = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let white_1 = Board::from_sfen("1r7/9/9/9/9/9/p8/9/K8 w g 1").unwrap();

    let mut bounds = SharedBounds::new(Color::Black, true);
    assert_eq!(bounds.attacker(), Color::Black);

    let mut ctl = ctl_budget(200_000);
    assert_eq!(
        bounds.record_verified_disproof(&black_3, MateLen::from_plies(1), &mut ctl),
        Ok(true)
    );
    assert_eq!(
        bounds.final_range(&black_3, Color::Black).0,
        MateLen::from_plies(1)
    );
    // Mismatched attacker query must never read Black's bounds.
    assert_eq!(
        bounds.final_range(&black_3, Color::White),
        (MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1)
    );
    // Running minimization as Color::White against a Black SharedBounds must refuse safely
    // without mutating Black entries.
    let before_d = bounds.disproof_entries();
    let before_p = bounds.proof_entries();
    let mismatch_out = minimize_strict_mate_with_bounds(
        &white_1,
        Color::White,
        1,
        None,
        &mut bounds,
        MinimizationPolicy::ProofDagGuided,
        &mut ctl,
    );
    assert!(matches!(
        mismatch_out,
        ShortestOutcome::Incomplete {
            best_proof: None,
            ..
        }
    ));
    assert_eq!(bounds.disproof_entries(), before_d);
    assert_eq!(bounds.proof_entries(), before_p);
}

#[test]
fn rejects_fake_finite_and_unbounded_disproof_injection() {
    // Injecting false disproofs via the only public API (`record_verified_disproof`)
    // must be rejected cleanly and must never corrupt subsequent minimization.
    let with_def_p = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let extra_atk_g = Board::from_sfen_unchecked("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b Gp 1").unwrap();
    let checkless = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b - 1").unwrap();

    let mut bounds = SharedBounds::new(Color::Black, true);
    let mut ctl = ctl_budget(200_000);

    // Fake finite disproofs (board actually mates at 1 or 3 plies) must be rejected.
    assert_eq!(
        bounds.record_verified_disproof(&extra_atk_g, MateLen::from_plies(3), &mut ctl),
        Ok(false)
    );
    assert_eq!(
        bounds.record_verified_disproof(&with_def_p, MateLen::from_plies(3), &mut ctl),
        Ok(false)
    );
    // Fake unbounded disproof on a board that has legal checking moves must be rejected.
    assert_eq!(
        bounds.record_verified_disproof(&with_def_p, MateLen::UNBOUNDED, &mut ctl),
        Ok(false)
    );
    assert_eq!(bounds.disproof_entries(), 0);

    // Subsequent minimization remains completely accurate.
    let out = minimize_strict_mate_with_bounds(
        &extra_atk_g,
        Color::Black,
        3,
        None,
        &mut bounds,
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

    // Genuine checkless board accepts UNBOUNDED.
    assert_eq!(
        bounds.record_verified_disproof(&checkless, MateLen::UNBOUNDED, &mut ctl),
        Ok(true)
    );
}

#[test]
fn massive_abstract_graph_differential_and_ghi_repair_verification() {
    let mut tested_graphs = 0usize;
    let mut tested_queries = 0usize;
    let mut total_ghi_repairs = 0u64;

    let mut verify_graph = |g: &rust_tsume::oracle::Graph, tag: &str| {
        tested_graphs += 1;
        let expected = reference_solve(g);
        let mut bounds = GraphSharedBounds::for_graph(g);
        // Check a ladder of depth bounds reusing `GraphSharedBounds`.
        for max_d in [1u32, 3, 5, 8, 12] {
            tested_queries += 1;
            let exact_within = mate_within(g, 0, max_d);
            let GraphOutcome {
                verdict,
                ghi_repairs,
                ghi_aborts,
                ..
            } = solve_graph_within(g, 0, max_d, &mut bounds, 200_000);
            total_ghi_repairs += ghi_repairs;
            assert_eq!(
                ghi_aborts, 0,
                "unexpected root ghi_abort on {tag} max_d={max_d}"
            );
            match verdict {
                GraphVerdict::Proven(p) => {
                    assert!(
                        exact_within && p <= max_d,
                        "FALSE MATE on {tag} max_d={max_d}: reported {p}, ref={:?}",
                        expected[0]
                    );
                    if let Some(opt) = expected[0] {
                        assert!(p >= opt, "sub-optimal impossible distance {p} < {opt}");
                    }
                }
                GraphVerdict::DisprovenWithin { root_reps_empty } => {
                    assert!(
                        root_reps_empty,
                        "root rep_deps non-empty at depth 0 on {tag}"
                    );
                    assert!(
                        !exact_within,
                        "FALSE NO-MATE on {tag} max_d={max_d}: ref={:?}",
                        expected[0]
                    );
                }
                GraphVerdict::Unknown => panic!("budget hit on small graph {tag} max_d={max_d}"),
            }
        }
        // Full iterative minimization whenever root is mate within 12.
        if let Some(opt) = expected[0] {
            if opt <= 12 {
                let (got_min, rep_cnt, root_empty) = minimize_graph_mate(g, 0, opt + 3, 200_000);
                total_ghi_repairs += rep_cnt;
                assert!(root_empty);
                assert_eq!(
                    got_min,
                    Some(opt),
                    "minimization mismatch on {tag}: expected {opt}, got {got_min:?}"
                );
            }
        }
    };

    // 1. GHI counterexample + single-edge add/remove mutations.
    let base = decode(GHI_COUNTEREXAMPLE);
    verify_graph(&base, "ghi_base");
    for (i, g) in add_edge_mutations(&base).into_iter().enumerate() {
        verify_graph(&g, &format!("ghi_add_{i}"));
    }
    for (i, g) in remove_edge_mutations(&base).into_iter().enumerate() {
        verify_graph(&g, &format!("ghi_rem_{i}"));
    }

    // 2. Biased GHI family across pads 0..=8 (450 graphs).
    for pad in 0..=8usize {
        for seed in 0..50u64 {
            let g = gen_ghi_biased(seed, pad);
            verify_graph(&g, &format!("ghi_biased_p{pad}_s{seed}"));
        }
    }

    // 3. Random cyclic, confluent, duplicate-edge, alternating and general graphs (3,200 graphs).
    let cfgs = [
        GenConfig::shogi_like(10),
        GenConfig::shogi_like(16),
        GenConfig {
            nodes: 12,
            alternating: false,
            forward_edge_permille: 280,
            back_edge_permille: 180,
            mate_leaf_permille: 140,
            duplicate_edges: true,
        },
        GenConfig {
            nodes: 16,
            alternating: true,
            forward_edge_permille: 250,
            back_edge_permille: 220,
            mate_leaf_permille: 120,
            duplicate_edges: true,
        },
    ];
    for (cidx, cfg) in cfgs.iter().enumerate() {
        for seed in 0..800u64 {
            let g = gen_graph(seed + (cidx as u64) * 100_000, cfg);
            verify_graph(&g, &format!("rand_c{cidx}_s{seed}"));
        }
    }

    assert!(tested_graphs >= 3_600);
    assert!(tested_queries >= 18_000);
    assert!(
        total_ghi_repairs > 0,
        "expected rep_deps cross-path repairs to actively trigger across corpus"
    );
    eprintln!(
        "graph_differential_summary: graphs={tested_graphs} queries={tested_queries} ghi_repairs={total_ghi_repairs}"
    );
}

#[test]
fn graph_shared_bounds_rejects_cross_graph_pollution() {
    use rust_tsume::oracle::{Graph, NodeKind};

    // Graph A (mate in 1): OR 0 -> AND 1 (mate leaf).
    let g_mate = Graph {
        kinds: vec![NodeKind::Or, NodeKind::And],
        children: vec![vec![1], vec![]],
        mate_leaf: vec![false, true],
    };
    // Graph B (same 2-node shape, no mate): OR 0 -> AND 1 (non-mate dead-end).
    let g_nomate = Graph {
        kinds: vec![NodeKind::Or, NodeKind::And],
        children: vec![vec![1], vec![]],
        mate_leaf: vec![false, false],
    };

    // 1. Mate -> NoMate contamination attempt: must return Unknown on g_nomate.
    let mut bounds_mate = GraphSharedBounds::for_graph(&g_mate);
    assert!(bounds_mate.matches_graph(&g_mate));
    assert!(!bounds_mate.matches_graph(&g_nomate));
    assert_eq!(
        solve_graph_within(&g_mate, 0, 1, &mut bounds_mate, 10_000).verdict,
        GraphVerdict::Proven(1)
    );
    let contaminated = solve_graph_within(&g_nomate, 0, 1, &mut bounds_mate, 10_000);
    assert_eq!(contaminated.verdict, GraphVerdict::Unknown);
    assert_eq!(contaminated.visits, 0);

    // 2. NoMate -> Mate contamination attempt: must return Unknown on g_mate and leave it intact.
    let mut bounds_nomate = GraphSharedBounds::for_graph(&g_nomate);
    assert!(matches!(
        solve_graph_within(&g_nomate, 0, 1, &mut bounds_nomate, 10_000).verdict,
        GraphVerdict::DisprovenWithin {
            root_reps_empty: true
        }
    ));
    let contaminated_m = solve_graph_within(&g_mate, 0, 1, &mut bounds_nomate, 10_000);
    assert_eq!(contaminated_m.verdict, GraphVerdict::Unknown);
    assert_eq!(contaminated_m.visits, 0);
}

#[test]
fn graph_model_rejects_malformed_graphs_and_oob_root() {
    use rust_tsume::oracle::{Graph, NodeKind};

    let malformed_cases = [
        // Empty graph
        Graph {
            kinds: vec![],
            children: vec![],
            mate_leaf: vec![],
        },
        // Mismatched parallel vec lengths
        Graph {
            kinds: vec![NodeKind::Or, NodeKind::And],
            children: vec![vec![1]],
            mate_leaf: vec![false, true],
        },
        // Out-of-bounds child id
        Graph {
            kinds: vec![NodeKind::Or, NodeKind::And],
            children: vec![vec![99], vec![]],
            mate_leaf: vec![false, true],
        },
    ];
    for g in &malformed_cases {
        let mut bounds = GraphSharedBounds::for_graph(g);
        let out = solve_graph_within(g, 0, 3, &mut bounds, 10_000);
        assert_eq!(out.verdict, GraphVerdict::Unknown);
        assert_eq!(out.visits, 0);
        assert_eq!(minimize_graph_mate(g, 0, 3, 10_000), (None, 0, true));
    }

    // Valid graph with out-of-range root index.
    let valid = Graph {
        kinds: vec![NodeKind::Or, NodeKind::And],
        children: vec![vec![1], vec![]],
        mate_leaf: vec![false, true],
    };
    let mut bounds = GraphSharedBounds::for_graph(&valid);
    assert_eq!(
        solve_graph_within(&valid, 5, 3, &mut bounds, 10_000).verdict,
        GraphVerdict::Unknown
    );
    assert_eq!(minimize_graph_mate(&valid, 5, 3, 10_000), (None, 0, true));
}

#[test]
fn certified_acyclic_seeds_positive_shogi_disproofs_and_respects_cancellation() {
    // 1b=p, 2b=p, 3c=G, 2d=P, 1d=k, 2e=p, 2f=S, 3g=B, no hand:
    // - 2f2e+ / 2f2e leads after 1d2e to ZERO legal checking moves (certified acyclic disproof).
    // - 2f1e 1d1c 3c2c forces 3-ply mate.
    let board = Board::from_sfen("9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1").unwrap();

    let mut s_cert = DfpnSolver::new(200_000);
    s_cert.set_use_tt_engine(false);
    s_cert.set_est_config(3, 0, false); // Canonical Config A (3/0/0)
    s_cert.set_disproof_seed_policy(DisproofSeedPolicy::CertifiedAcyclic);
    let cert_pv = match s_cert.solve(&board) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(pv_minimal);
            assert!(pv.len() >= 3);
            assert!(verify_pv_excl(&board, &pv));
            let stats = s_cert.last_shortest_stats().expect("ShortestStats missing");
            assert!(
                stats.seeded_disproofs > 0,
                "expected positive seeded_disproofs > 0 on checkless decoy branch, stats={stats:?}"
            );
            pv
        }
        other => panic!("expected Mate with CertifiedAcyclic, got {other:?}"),
    };

    let mut s_off = DfpnSolver::new(200_000);
    s_off.set_use_tt_engine(false);
    s_off.set_disproof_seed_policy(DisproofSeedPolicy::Off);
    match s_off.solve(&board) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(pv_minimal);
            assert_eq!(pv.len(), cert_pv.len());
            assert_eq!(s_off.last_shortest_stats().unwrap().seeded_disproofs, 0);
        }
        other => panic!("expected Mate with Off, got {other:?}"),
    }

    // Cancelled solver under CertifiedAcyclic must yield Unknown, never Mate/NoMate.
    let mut s_cancel = DfpnSolver::new(200_000);
    s_cancel.set_use_tt_engine(false);
    s_cancel.set_disproof_seed_policy(DisproofSeedPolicy::CertifiedAcyclic);
    let stop = Arc::new(AtomicBool::new(true));
    s_cancel.set_cancellation(Some(stop), None);
    assert!(matches!(s_cancel.solve(&board), DfpnResult::Unknown { .. }));
}

#[test]
fn certified_acyclic_seed_budget_exhaustion_still_runs_minimization() {
    let board = Board::from_sfen("9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(200_000);
    solver.set_est_config(3, 0, false); // Canonical Config A (3/0/0)
    solver.set_disproof_seed_policy(DisproofSeedPolicy::CertifiedAcyclic);
    solver.set_disproof_seed_budget(Some(1));
    match solver.solve(&board) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(pv_minimal);
            assert!(verify_pv_excl(&board, &pv));
            let stats = solver.last_shortest_stats().expect("ShortestStats missing");
            assert_eq!(stats.seeded_disproofs, 0);
            assert!(stats.iterations >= 1);
            assert!(stats.bounded_visits > 0);
        }
        other => panic!("expected Mate after seed budget exhaustion, got {other:?}"),
    }
}
