use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::proof::{check_proof_dag_for_controlled, verify_proof_dag_covering};
use rust_tsume::sakui::verify_sakui;
use rust_tsume::tt_dfpn::{TtSolver, TtVerdict};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn tt_engine_oracle_parity_mate_nomate_cycles_captures_and_double_king() {
    let positions = [
        // Mate in 1
        "4k4/9/4P4/9/9/9/9/9/9 b G 1",
        // NoMate bare king with pawn (uchifuzume forbidden)
        "4k4/9/9/9/9/9/9/9/9 b P 1",
        // Checkless no-mate
        "9/9/9/9/4k4/9/9/9/9 b - 1",
        // Symmetric board root (tests mirror check pruning)
        "4k4/9/4P4/9/9/9/9/9/9 b 2G 1",
        // Interposition-heavy bounded NoMate
        "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1",
        // 3-ply mate with checkless decoy
        "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
        // White attacker (tests attacker_color handling)
        "9/9/9/9/9/9/4p4/9/4K4 w g 1",
        // Double-king with reverse check possibility
        "4k4/9/4G4/9/9/9/9/4r4/4K4 b G 1",
    ];

    for (use_dom, delay) in [(true, true), (true, false), (false, true)] {
        for sfen in positions {
            let board = Board::from_sfen(sfen).unwrap();
            let (expected, _) = oracle_solve(&board, 20_000);
            let mut s = DfpnSolver::new(50_000);
            s.set_use_tt_engine(true);
            s.set_tt_mb(1);
            s.set_use_dominance(use_dom);
            s.set_delayed_interpositions(delay);
            s.set_solve_mode(SolveMode::ProofDagOnly);

            match (expected, s.solve(&board)) {
                (OracleVerdict::Mate(_), DfpnResult::Mate { pv, .. }) => {
                    assert!(!pv.is_empty(), "empty pv on {sfen}");
                    let dag = s
                        .last_proof_dag()
                        .expect("ProofDagOnly Mate must attach strict ProofDag");
                    assert_eq!(
                        check_proof_dag_for_controlled(
                            &board,
                            dag,
                            board.turn,
                            &mut Control::unlimited()
                        ),
                        Ok(true),
                        "strict ProofDag check failed on {sfen}"
                    );
                    assert!(verify_proof_dag_covering(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    )
                    .is_ok());
                }
                (OracleVerdict::NoMate, DfpnResult::NoMate { .. }) => {}
                (OracleVerdict::Unknown, DfpnResult::Unknown { .. }) => {}
                (exp, got) => panic!(
                    "parity mismatch (dom={use_dom}, delay={delay}) on {sfen}: expected {exp:?}, got {got:?}"
                ),
            }
        }
    }
}

#[test]
fn tt_engine_tiny_tt_eviction_still_extracts_verified_proof_dag() {
    let z010 =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();

    // Stress heavy TT cluster collisions & eviction with only 16 8-way clusters (128 slots total).
    let mut engine = TtSolver::with_clusters_for_test(16);
    engine.configure(true, true, 1_000_000, None, None);
    let stats = engine.solve(&z010);
    assert_eq!(
        stats.verdict,
        TtVerdict::Mate,
        "z010 must still solve under 128-slot TT"
    );
    assert!(
        stats.visits > 128,
        "expected z010 under 128-slot TT to exceed table capacity and force evictions (visits={})",
        stats.visits
    );
    let mut ctl = Control::new(None, None, Some(5_000_000));
    let (dag, _) = engine
        .extract_proof_dag(&z010, &mut ctl)
        .expect("re-prove extraction under control should not abort")
        .expect("re-prove extraction must recover full ProofDag after TT evictions");
    assert_eq!(
        check_proof_dag_for_controlled(&z010, &dag, z010.turn, &mut Control::unlimited()),
        Ok(true)
    );

    // Also verify DfpnSolver end-to-end with 1 MiB TT on both z076 and z010.
    for sfen in [
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        let mut s = DfpnSolver::new(2_000_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(1);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(SolveMode::ProofDagOnly);
        match s.solve(&board) {
            DfpnResult::Mate { .. } => {
                let dag = s.last_proof_dag().unwrap();
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
            }
            other => panic!("expected Mate on {sfen}, got {other:?}"),
        }
    }
}

#[test]
fn tt_engine_respects_cancellation_and_deadline() {
    let okamura = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1").unwrap();

    // 1. Pre-cancelled stop flag
    let mut s = DfpnSolver::new(10_000_000);
    s.set_use_tt_engine(true);
    s.set_tt_mb(1);
    s.set_solve_mode(SolveMode::ProofDagOnly);
    let stop = Arc::new(AtomicBool::new(true));
    s.set_cancellation(Some(stop), None);
    assert!(matches!(s.solve(&okamura), DfpnResult::Unknown { .. }));

    // 2. Expired deadline
    s.set_cancellation(None, Some(Instant::now() - Duration::from_millis(1)));
    assert!(matches!(s.solve(&okamura), DfpnResult::Unknown { .. }));

    // 3. Tiny visit budget on bounded NoMate never yields NoMate prematurely
    let nomate_box = Board::from_sfen("3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1").unwrap();
    let mut s_small = DfpnSolver::new(1);
    s_small.set_use_tt_engine(true);
    s_small.set_tt_mb(1);
    assert!(matches!(
        s_small.solve(&nomate_box),
        DfpnResult::Unknown { .. }
    ));
}

#[test]
fn tt_engine_full_mode_phase_s_and_sakui() {
    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut s = DfpnSolver::new(1_000_000);
    s.set_use_tt_engine(true);
    s.set_tt_mb(1);
    s.set_delayed_interpositions(true);
    s.set_solve_mode(SolveMode::Full);
    match s.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(pv_minimal, "z076 must confirm minimal PV via Phase S");
            assert_eq!(pv.len(), 3);
            let dag = s.last_proof_dag().unwrap();
            assert_eq!(
                check_proof_dag_for_controlled(&z076, dag, z076.turn, &mut Control::unlimited()),
                Ok(true)
            );
            let report = verify_sakui(&z076, &pv);
            assert!(report.line_valid);
            assert!(report.holds);
        }
        other => panic!("expected Full Mate on z076, got {other:?}"),
    }

    let z010 =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    match s.solve(&z010) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(pv_minimal, "z010 must confirm minimal PV via Phase S");
            assert_eq!(pv.len(), 19);
            let dag = s.last_proof_dag().unwrap();
            assert_eq!(
                check_proof_dag_for_controlled(&z010, dag, z010.turn, &mut Control::unlimited()),
                Ok(true)
            );
        }
        other => panic!("expected Full Mate on z010, got {other:?}"),
    }
}

#[test]
fn tt_engine_def_cap_and_atk_cap_generalization_soundness() {
    let lattice_positions = [
        // Sliding rook check vs defender hands where captures/drops vary along the line
        "4k4/9/4R4/4P4/9/9/9/9/9 b Gp 1",
        "4k4/9/4R4/4P4/9/9/9/9/9 b G2p 1",
        // Dead rank pawn/lance/knight checks with attacker hand transfers
        "4k4/9/3g1g3/9/4R4/9/9/9/9 b 2P2L2N2S2G 1",
        // Adjacent mate with non-interposable check + full defender hand (def_cap upward)
        "4k4/9/4P4/9/9/9/9/9/9 b Grb4g4s4n4l17p 1",
        // Double pawn file constraint (nifu) + empty attacker hand checkless boundary
        "3pkp3/9/3pPp3/9/9/9/9/9/9 b Gp 1",
        // Double-king captures + reverse check under hand transfers
        "4k4/3g5/4P4/9/9/9/9/4r4/4K4 b SG2p 1",
    ];
    let mut total_dom_hits = 0u64;
    for delay in [true, false] {
        for sfen in lattice_positions {
            let board = Board::from_sfen(sfen).unwrap();
            let (expected, _) = oracle_solve(&board, 25_000);
            let mut s = DfpnSolver::new(100_000);
            s.set_use_tt_engine(true);
            s.set_tt_mb(1);
            s.set_use_dominance(true);
            s.set_delayed_interpositions(delay);
            s.set_solve_mode(SolveMode::ProofDagOnly);

            let res = s.solve(&board);
            total_dom_hits += s.dominance_hits();
            match (expected, res) {
                (OracleVerdict::Mate(_), DfpnResult::Mate { .. }) => {
                    let dag = s
                        .last_proof_dag()
                        .expect("ProofDagOnly Mate must attach strict ProofDag");
                    assert_eq!(
                        check_proof_dag_for_controlled(
                            &board,
                            dag,
                            board.turn,
                            &mut Control::unlimited()
                        ),
                        Ok(true),
                        "strict ProofDag check failed on {sfen}"
                    );
                }
                (OracleVerdict::NoMate, DfpnResult::NoMate { .. }) => {}
                (OracleVerdict::Unknown, DfpnResult::Unknown { .. }) => {}
                (exp, got) => panic!(
                    "generalization parity mismatch (delay={delay}) on {sfen}: expected {exp:?}, got {got:?}"
                ),
            }
        }
    }
    // Also verify a hand-transferring mate (z010 + shrunk defender hand) actually engages dominance.
    for sfen in [
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn16p 1",
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        let mut s = DfpnSolver::new(200_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(1);
        s.set_use_dominance(true);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(SolveMode::ProofDagOnly);
        match s.solve(&board) {
            DfpnResult::Mate { .. } => {
                total_dom_hits += s.dominance_hits();
                let dag = s.last_proof_dag().unwrap();
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
            }
            other => panic!("expected Mate on {sfen}, got {other:?}"),
        }
    }
    assert!(
        total_dom_hits > 0,
        "expected bi-directional dominance to engage on lattice suite"
    );
}

#[test]
fn dfpn_default_configuration_is_unchanged() {
    use rust_tsume::dfpn::EstMode;
    use rust_tsume::shortest::{DisproofSeedPolicy, MinimizationPolicy};

    let mut s = DfpnSolver::new(200_000);
    assert_eq!(s.est_mode(), EstMode::Legacy);
    assert!(!s.delayed_interpositions());
    assert!(!s.use_tt_engine());
    assert_eq!(s.tt_mb(), 256);
    assert_eq!(s.solve_mode(), SolveMode::Full);
    assert_eq!(s.minimization_policy(), MinimizationPolicy::ProofDagGuided);
    assert_eq!(s.disproof_seed_policy(), DisproofSeedPolicy::Off);

    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    match s.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(pv_minimal);
            assert_eq!(pv.len(), 3);
            let dag = s.last_proof_dag().unwrap();
            assert_eq!(
                check_proof_dag_for_controlled(&z076, dag, z076.turn, &mut Control::unlimited()),
                Ok(true)
            );
        }
        other => panic!("expected default Mate on z076, got {other:?}"),
    }
}

#[test]
fn tt_engine_double_count_elim_engages_and_is_sound() {
    // 1. Oracle parity across mate, no-mate, cycles, double-king with DCE enabled.
    let positions = [
        "4k4/9/4P4/9/9/9/9/9/9 b G 1",
        "4k4/9/9/9/9/9/9/9/9 b P 1",
        "9/9/9/9/4k4/9/9/9/9 b - 1",
        "4k4/9/4P4/9/9/9/9/9/9 b 2G 1",
        "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1",
        "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
        "9/9/9/9/9/9/4p4/9/4K4 w g 1",
        "4k4/9/4G4/9/9/9/9/4r4/4K4 b G 1",
    ];
    for sfen in positions {
        let board = Board::from_sfen(sfen).unwrap();
        let (expected, _) = oracle_solve(&board, 20_000);
        let mut s = DfpnSolver::new(50_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(1);
        s.set_tt_dce(true);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(SolveMode::ProofDagOnly);

        match (expected, s.solve(&board)) {
            (OracleVerdict::Mate(_), DfpnResult::Mate { .. }) => {
                let dag = s
                    .last_proof_dag()
                    .expect("Mate must attach strict ProofDag");
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
            }
            (OracleVerdict::NoMate, DfpnResult::NoMate { .. }) => {}
            (OracleVerdict::Unknown, DfpnResult::Unknown { .. }) => {}
            (exp, got) => panic!("DCE parity mismatch on {sfen}: expected {exp:?}, got {got:?}"),
        }
    }

    // 2. Engagement check (F17): confluent mates trigger DCE (> 0) and produce verified ProofDag.
    let mut total_dce = 0u64;
    for sfen in [
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        "4k4/9/PPPPPPPPP/9/9/9/9/9/9 b B4L2rb4g4s4n9p 1",
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        let mut s = DfpnSolver::new(2_000_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(4);
        s.set_tt_dce(true);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(SolveMode::ProofDagOnly);
        match s.solve(&board) {
            DfpnResult::Mate { .. } => {
                total_dce += s.last_tt_dce_triggers();
                let dag = s.last_proof_dag().unwrap();
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
                assert!(verify_proof_dag_covering(
                    &board,
                    dag,
                    board.turn,
                    &mut Control::unlimited()
                )
                .is_ok());
            }
            other => panic!("expected Mate with DCE on {sfen}, got {other:?}"),
        }
    }
    assert!(
        total_dce > 0,
        "expected DoubleCountElimination to trigger at least once on confluent mates"
    );
}

#[test]
fn tt_engine_lemmas_engage_and_are_sound() {
    // 1. Oracle parity across mate, no-mate, cycles, double-king with LemmaTable enabled.
    let positions = [
        "4k4/9/4P4/9/9/9/9/9/9 b G 1",
        "4k4/9/9/9/9/9/9/9/9 b P 1",
        "9/9/9/9/4k4/9/9/9/9 b - 1",
        "4k4/9/4P4/9/9/9/9/9/9 b 2G 1",
        "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1",
        "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
        "9/9/9/9/9/9/4p4/9/4K4 w g 1",
        "3pkp3/9/4P4/9/9/9/9/3r5/4K4 b G 1",
    ];
    for sfen in positions {
        let board = Board::from_sfen(sfen).unwrap();
        let (expected, _) = oracle_solve(&board, 20_000);
        let mut s = DfpnSolver::new(50_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(1);
        s.set_tt_lemmas(true);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(SolveMode::ProofDagOnly);

        match (expected, s.solve(&board)) {
            (OracleVerdict::Mate(_), DfpnResult::Mate { .. }) => {
                let dag = s
                    .last_proof_dag()
                    .expect("Mate must attach strict ProofDag");
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
            }
            (OracleVerdict::NoMate, DfpnResult::NoMate { .. }) => {}
            (OracleVerdict::Unknown, DfpnResult::Unknown { .. }) => {}
            (exp, got) => panic!("Lemma parity mismatch on {sfen}: expected {exp:?}, got {got:?}"),
        }
    }

    // 2. Engagement check (F17): single-king multi-branch mates store AND hit lemmas,
    //    and still produce independently verified strict ProofDags.
    let mut total_stores = 0u64;
    let mut total_hits = 0u64;
    for sfen in [
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        let mut s = DfpnSolver::new(2_000_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(4);
        s.set_tt_lemmas(true);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(SolveMode::ProofDagOnly);
        match s.solve(&board) {
            DfpnResult::Mate { .. } => {
                let (st, ht) = s.last_tt_lemma_counts();
                total_stores += st;
                total_hits += ht;
                let dag = s.last_proof_dag().unwrap();
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
                assert!(verify_proof_dag_covering(
                    &board,
                    dag,
                    board.turn,
                    &mut Control::unlimited()
                )
                .is_ok());
            }
            other => panic!("expected Mate with LemmaTable on {sfen}, got {other:?}"),
        }
    }
    assert!(
        total_stores > 0 && total_hits > 0,
        "expected LemmaTable to store (>0) and hit (>0) lemmas, got stores={total_stores} hits={total_hits}"
    );
}

#[test]
fn tt_engine_parallel_shared_tt_soundness_and_cancellation() {
    // 1. Parallel 4-thread Mate + strict ProofDag verification on z010, z027, toybox_03.
    for sfen in [
        "4k4/9/PPPPPPPPP/9/9/9/9/9/9 b B4L2rb4g4s4n9p 1",
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        let mut s = DfpnSolver::new(5_000_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(4);
        s.set_tt_threads(4);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(SolveMode::ProofDagOnly);

        match s.solve(&board) {
            DfpnResult::Mate { pv, .. } => {
                assert!(!pv.is_empty());
                let dag = s
                    .last_proof_dag()
                    .expect("parallel ProofDagOnly Mate must attach strict ProofDag");
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
                assert!(verify_proof_dag_covering(
                    &board,
                    dag,
                    board.turn,
                    &mut Control::unlimited()
                )
                .is_ok());
            }
            other => panic!("expected 4-thread Mate on {sfen}, got {other:?}"),
        }
    }

    // 2. True bounded NoMate with checks stays NoMate with 4 threads.
    let nomate = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    let mut s_nm = DfpnSolver::new(200_000);
    s_nm.set_use_tt_engine(true);
    s_nm.set_tt_mb(2);
    s_nm.set_tt_threads(4);
    s_nm.set_solve_mode(SolveMode::ProofDagOnly);
    assert!(matches!(s_nm.solve(&nomate), DfpnResult::NoMate { .. }));

    // 3. Cancellation & deadline respected under parallel search.
    let okamura = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1").unwrap();
    let mut s_stop = DfpnSolver::new(10_000_000);
    s_stop.set_use_tt_engine(true);
    s_stop.set_tt_mb(2);
    s_stop.set_tt_threads(4);
    s_stop.set_solve_mode(SolveMode::ProofDagOnly);
    let stop = Arc::new(AtomicBool::new(true));
    s_stop.set_cancellation(Some(stop), None);
    assert!(matches!(s_stop.solve(&okamura), DfpnResult::Unknown { .. }));

    s_stop.set_cancellation(None, Some(Instant::now() - Duration::from_millis(1)));
    assert!(matches!(s_stop.solve(&okamura), DfpnResult::Unknown { .. }));

    // Tiny budget=1 never emits NoMate falsely.
    let mut s_tiny = DfpnSolver::new(1);
    s_tiny.set_use_tt_engine(true);
    s_tiny.set_tt_mb(1);
    s_tiny.set_tt_threads(4);
    assert!(matches!(s_tiny.solve(&nomate), DfpnResult::Unknown { .. }));
}

#[test]
fn tt_engine_cycle_resolve_soundness_and_parity() {
    // Positions spanning mate with cycle traps, perpetual-check nomate, and checks+captures:
    let cases = [
        // Perpetual check nomate (bare rook chasing king on rank 1)
        ("4k4/9/9/9/9/9/9/9/9 b R 1", OracleVerdict::NoMate),
        // Mate in 3 with checkless decoy / cycles
        (
            "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
            OracleVerdict::Mate(3),
        ),
        //z076: must solve Mate even with cycle resolution active
        ("6knl/6R2/7pp/7S1/9/9/9/9/9 b G 1", OracleVerdict::Mate(3)),
        // rook cycle trap: perpetual-check nomate
        ("4k4/9/9/9/4R4/9/9/9/9 b G 1", OracleVerdict::NoMate),
    ];

    for threads in [1usize, 4usize] {
        for (sfen, _) in cases {
            let board = Board::from_sfen(sfen).unwrap();
            let (expected, _) = oracle_solve(&board, 40_000);
            let mut s = DfpnSolver::new(200_000);
            s.set_use_tt_engine(true);
            s.set_tt_mb(2);
            s.set_tt_threads(threads);
            s.set_tt_cycle_resolve(true);
            s.set_solve_mode(SolveMode::ProofDagOnly);
            match (expected, s.solve(&board)) {
                (OracleVerdict::Mate(_), DfpnResult::Mate { pv, .. }) => {
                    assert!(!pv.is_empty());
                    let dag = s.last_proof_dag().expect("strict ProofDag required");
                    assert_eq!(
                        check_proof_dag_for_controlled(
                            &board,
                            dag,
                            board.turn,
                            &mut Control::unlimited()
                        ),
                        Ok(true)
                    );
                }
                (OracleVerdict::NoMate, DfpnResult::NoMate { .. }) => {}
                (OracleVerdict::Unknown, DfpnResult::Unknown { .. }) => {}
                (exp, got) => panic!(
                    "cycle_resolve mismatch (threads={threads}) on {sfen}: exp={exp:?} got={got:?}"
                ),
            }
        }
    }

    // Verify z010 & toybox_03 solve cleanly with strict ProofDag under adaptive DCE and adaptive lemmas.
    for sfen in [
        "4k4/9/PPPPPPPPP/9/9/9/9/9/9 b B4L2rb4g4s4n9p 1",
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        for (dce_ad, lem_ad, cyc) in [
            (true, false, false),
            (false, true, false),
            (true, true, true),
        ] {
            let mut s = DfpnSolver::new(2_000_000);
            s.set_use_tt_engine(true);
            s.set_tt_mb(2);
            s.set_tt_dce_adaptive(dce_ad);
            s.set_tt_lemmas_adaptive(lem_ad);
            s.set_tt_cycle_resolve(cyc);
            s.set_solve_mode(SolveMode::ProofDagOnly);
            match s.solve(&board) {
                DfpnResult::Mate { pv, .. } => {
                    assert!(!pv.is_empty());
                    let dag = s.last_proof_dag().expect("ProofDag required");
                    assert_eq!(
                        check_proof_dag_for_controlled(
                            &board,
                            dag,
                            board.turn,
                            &mut Control::unlimited()
                        ),
                        Ok(true)
                    );
                }
                other => panic!(
                    "expected Mate (dce_ad={dce_ad}, lem_ad={lem_ad}, cyc={cyc}) on {sfen}, got {other:?}"
                ),
            }
        }
    }
}
