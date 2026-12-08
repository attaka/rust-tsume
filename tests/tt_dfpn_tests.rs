use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::proof::{check_proof_dag_for_controlled, verify_proof_dag_covering};
use rust_tsume::sakui::verify_sakui;
use rust_tsume::tt_dfpn::{TtRawVerdict, TtSolver};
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
        // Interposition-heavy: strict Mate in 5, nominal Mate in 3
        // (corrected per finding F3; was mislabelled "bounded NoMate")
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
    // (F5: the raw search is crate-internal; its outcome is read from
    // the verified run's diagnostic raw stats, which wrap the identical
    // deterministic search.)
    let mut engine = TtSolver::with_clusters_for_test(16);
    engine.configure(true, true, 1_000_000, None, None);
    let stats = engine
        .solve_verified(&z010, &mut Control::unlimited())
        .expect("verified solve must not abort under an unlimited control")
        .raw;
    assert_eq!(
        stats.verdict,
        TtRawVerdict::Mate,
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

    // 3. Tiny visit budget never yields a definite verdict
    // prematurely. (This position is the F3 interposition Mate(5);
    // it was previously mislabelled as a "bounded NoMate" box.)
    let mate_box = Board::from_sfen("3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1").unwrap();
    let mut s_small = DfpnSolver::new(1);
    s_small.set_use_tt_engine(true);
    s_small.set_tt_mb(1);
    assert!(matches!(
        s_small.solve(&mate_box),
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
            // Synthetic dominance-lattice positions (e.g. five golds).
            let board = Board::from_sfen_unchecked(sfen).unwrap();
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
fn dfpn_default_configuration_is_the_verified_tt_engine() {
    use rust_tsume::dfpn::EstMode;
    use rust_tsume::shortest::{DisproofSeedPolicy, MinimizationPolicy};

    let mut s = DfpnSolver::new(200_000);
    assert_eq!(s.est_mode(), EstMode::Legacy);
    assert!(s.delayed_interpositions());
    assert!(s.use_tt_engine());
    assert_eq!(s.tt_mb(), rust_tsume::dfpn::DEFAULT_TT_MB);
    assert_eq!(s.tt_mb(), 64);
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
fn tt_search_depth_limit_monotonic_degradation_across_categories() {
    use rust_tsume::tt_dfpn::{TtVerifiedVerdict, DEFAULT_MAX_SEARCH_DEPTH, MAX_SEARCH_DEPTH_CAP};

    // Public API must clamp excessive limits to `MAX_SEARCH_DEPTH_CAP`.
    let mut clamp_probe = TtSolver::new(1);
    clamp_probe.set_max_search_depth(usize::MAX);
    assert_eq!(clamp_probe.max_search_depth(), MAX_SEARCH_DEPTH_CAP);
    clamp_probe.set_max_search_depth(MAX_SEARCH_DEPTH_CAP + 1);
    assert_eq!(clamp_probe.max_search_depth(), MAX_SEARCH_DEPTH_CAP);

    let cases = [
        // Short / mid Mate
        (
            "z076_mate3",
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        ),
        (
            "z147_mate7",
            "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
        ),
        (
            "z010_mate19",
            "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        ),
        // NoMate (uchifuzume / bare / rook-chase)
        ("nomate_pawn", "4k4/9/9/9/9/9/9/9/9 b P 1"),
        ("nomate_rook_p", "9/9/9/9/4k4/9/9/9/4R4 b p 1"),
        // Cyclic / open-board deep dive
        ("cyclic_rook_bare", "9/9/9/9/4k4/9/9/9/4R4 b - 1"),
        (
            "open_board_hugehand",
            "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1",
        ),
    ];

    let label = |v: &TtVerifiedVerdict| match v {
        TtVerifiedVerdict::Mate(_) => "Mate",
        TtVerifiedVerdict::NoMate(_) => "NoMate",
        TtVerifiedVerdict::Unknown => "Unknown",
    };

    for (name, sfen) in cases {
        let board = Board::from_sfen(sfen).unwrap();
        let mut base_solver = TtSolver::new(4);
        base_solver.configure(true, true, 500_000, None, None);
        // Use the finite safe cap as the baseline (never `usize::MAX`).
        base_solver.set_max_search_depth(DEFAULT_MAX_SEARCH_DEPTH);
        assert_eq!(base_solver.max_search_depth(), MAX_SEARCH_DEPTH_CAP);
        let base = base_solver
            .solve_verified(&board, &mut Control::new(None, None, Some(2_000_000)))
            .unwrap();
        let base_lbl = label(&base.verdict);

        for limit in [512usize, 64, 16, 4] {
            let mut solver = TtSolver::new(4);
            solver.configure(true, true, 500_000, None, None);
            solver.set_max_search_depth(limit);
            let got = solver
                .solve_verified(&board, &mut Control::new(None, None, Some(2_000_000)))
                .unwrap();
            let got_lbl = label(&got.verdict);
            assert!(
                got.raw.max_depth <= limit,
                "{name} limit={limit}: max_depth={} > limit",
                got.raw.max_depth
            );
            if got.raw.depth_limited {
                assert_eq!(
                    got_lbl, "Unknown",
                    "{name} limit={limit}: depth_limited must yield Unknown"
                );
            }
            // Only allowed transitions from finite safe baseline: identical or Yes/No -> Unknown.
            assert!(
                got_lbl == base_lbl || got_lbl == "Unknown",
                "{name} limit={limit}: illegal verdict change {base_lbl} -> {got_lbl}"
            );
        }
    }
}

/// Differential audit over bench/corpus/corpus.csv (all SFEN works) +
/// bench/foundation/corpus.tsv + NoMate / cyclic / open-board stress cases,
/// comparing the finite safe cap (`MAX_SEARCH_DEPTH_CAP` = 2048) against
/// narrower caps (256, 64, 16). Records exact comparison counts, `StopReason`s,
/// and attributes degradations using `raw.depth_limited`. Run with:
/// `cargo test --release --test tt_dfpn_tests tt_search_depth_limit_corpus_differential_audit -- --ignored --nocapture`
#[test]
#[ignore]
fn tt_search_depth_limit_corpus_differential_audit() {
    use rust_tsume::control::StopReason;
    use rust_tsume::tt_dfpn::{TtVerifiedVerdict, MAX_SEARCH_DEPTH_CAP};
    use std::collections::HashSet;

    struct LimitAudit {
        limit: usize,
        compared_ok: usize,
        stopped: Vec<(String, StopReason)>,
        depth_limited_diffs: Vec<String>,
        non_depth_limited_diffs: Vec<String>,
    }

    let mut problems: Vec<(String, String)> = Vec::new();
    let mut seen_sfens: HashSet<String> = HashSet::new();

    // 1. bench/corpus/corpus.csv (all rows with SFEN)
    let csv_text = std::fs::read_to_string("bench/corpus/corpus.csv").unwrap();
    let mut lines = csv_text.lines();
    let header: Vec<&str> = lines.next().unwrap().split(',').collect();
    let id_col = header.iter().position(|&h| h == "id").unwrap();
    let sfen_col = header.iter().position(|&h| h == "sfen").unwrap();
    for line in lines {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() <= sfen_col {
            continue;
        }
        let sfen = cols[sfen_col].trim();
        if !sfen.contains('/') {
            continue;
        }
        if seen_sfens.insert(sfen.to_string()) {
            problems.push((format!("corpus:{}", cols[id_col].trim()), sfen.to_string()));
        }
    }

    // 2. bench/foundation/corpus.tsv (skip defender-in-check root edge_white_incheck)
    let tsv_text = std::fs::read_to_string("bench/foundation/corpus.tsv").unwrap();
    for line in tsv_text.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let name = cols[0].trim();
        let sfen = cols[2].trim();
        if name == "edge_white_incheck" || !sfen.contains('/') {
            continue;
        }
        if seen_sfens.insert(sfen.to_string()) {
            problems.push((format!("foundation:{name}"), sfen.to_string()));
        }
    }

    // 3. Explicit NoMate / cyclic / open-board stress cases
    for (name, sfen) in [
        ("stress:nomate_pawn", "4k4/9/9/9/9/9/9/9/9 b P 1"),
        ("stress:nomate_rook_p", "9/9/9/9/4k4/9/9/9/4R4 b p 1"),
        ("stress:cyclic_rook_bare", "9/9/9/9/4k4/9/9/9/4R4 b - 1"),
        ("stress:open_rook_bishop", "4k4/9/9/9/9/9/9/9/4R3B b - 1"),
        ("stress:open_dragon_horse", "4k4/9/9/9/9/9/9/9/3+R+B4 b - 1"),
    ] {
        if seen_sfens.insert(sfen.to_string()) {
            problems.push((name.to_string(), sfen.to_string()));
        }
    }

    let label = |v: &TtVerifiedVerdict| match v {
        TtVerifiedVerdict::Mate(_) => "Mate",
        TtVerifiedVerdict::NoMate(_) => "NoMate",
        TtVerifiedVerdict::Unknown => "Unknown",
    };

    let visit_budget = 2_000_000u64;
    let cert_budget = 5_000_000u64;
    let limits = [256usize, 64, 16];

    println!(
        "=== Corpus Differential Audit ({} unique positions, baseline={MAX_SEARCH_DEPTH_CAP}) ===",
        problems.len()
    );
    let mut audits: Vec<LimitAudit> = limits
        .iter()
        .map(|&limit| LimitAudit {
            limit,
            compared_ok: 0,
            stopped: Vec::new(),
            depth_limited_diffs: Vec::new(),
            non_depth_limited_diffs: Vec::new(),
        })
        .collect();
    let mut baseline_compared = 0usize;
    let mut baseline_stopped: Vec<(String, StopReason)> = Vec::new();
    let mut max_depth_base = 0usize;

    for (name, sfen) in &problems {
        let board = Board::from_sfen(sfen)
            .or_else(|_| Board::from_sfen_unchecked(sfen))
            .unwrap();
        let mut s_base = TtSolver::new(16);
        s_base.configure(true, true, visit_budget, None, None);
        s_base.set_max_search_depth(MAX_SEARCH_DEPTH_CAP);
        let base =
            match s_base.solve_verified(&board, &mut Control::new(None, None, Some(cert_budget))) {
                Ok(st) => {
                    baseline_compared += 1;
                    st
                }
                Err(reason) => {
                    baseline_stopped.push((name.clone(), reason));
                    continue;
                }
            };
        let base_lbl = label(&base.verdict);
        max_depth_base = max_depth_base.max(base.raw.max_depth);

        for audit in &mut audits {
            let mut s_lim = TtSolver::new(16);
            s_lim.configure(true, true, visit_budget, None, None);
            s_lim.set_max_search_depth(audit.limit);
            let got = match s_lim
                .solve_verified(&board, &mut Control::new(None, None, Some(cert_budget)))
            {
                Ok(got) => {
                    audit.compared_ok += 1;
                    got
                }
                Err(reason) => {
                    audit.stopped.push((name.clone(), reason));
                    continue;
                }
            };
            let got_lbl = label(&got.verdict);
            assert!(
                got.raw.max_depth <= audit.limit,
                "{name} limit={}: max_depth={} > limit",
                audit.limit,
                got.raw.max_depth
            );
            if got.raw.depth_limited {
                assert_eq!(
                    got_lbl, "Unknown",
                    "{name} limit={}: depth_limited must yield Unknown",
                    audit.limit
                );
            }
            assert!(
                got_lbl == base_lbl || got_lbl == "Unknown",
                "ILLEGAL TRANSITION on {name} at limit={}: {base_lbl} -> {got_lbl}",
                audit.limit
            );
            let any_depth_limited = got.raw.depth_limited || got.reprove_depth_limited;
            if got_lbl != base_lbl {
                let entry = format!(
                    "{name}: {base_lbl} -> {got_lbl} (base_max_depth={}, lim_max_depth={}, depth_limited={}, reprove_depth_limited={})",
                    base.raw.max_depth,
                    got.raw.max_depth,
                    got.raw.depth_limited,
                    got.reprove_depth_limited
                );
                if any_depth_limited {
                    audit.depth_limited_diffs.push(entry);
                } else {
                    audit.non_depth_limited_diffs.push(entry);
                }
            }
        }
    }

    assert!(
        baseline_compared > 0,
        "baseline must complete comparison on at least one position"
    );

    println!(
        "Baseline (limit={MAX_SEARCH_DEPTH_CAP}): compared={baseline_compared}/{}, stopped={}, max_depth={max_depth_base}",
        problems.len(),
        baseline_stopped.len()
    );
    for (name, reason) in &baseline_stopped {
        println!("  [baseline stopped] {name}: {reason:?}");
    }
    for audit in &audits {
        println!(
            "--- limit={}: compared={}/{baseline_compared}, stopped={}, depth_limited_diffs={}, non_depth_limited_diffs={} ---",
            audit.limit,
            audit.compared_ok,
            audit.stopped.len(),
            audit.depth_limited_diffs.len(),
            audit.non_depth_limited_diffs.len()
        );
        for (name, reason) in &audit.stopped {
            println!("  [stopped] {name}: {reason:?}");
        }
        for d in &audit.depth_limited_diffs {
            println!("  [depth_limited] {d}");
        }
        for d in &audit.non_depth_limited_diffs {
            println!("  [non_depth_limited] {d}");
        }
    }
}
