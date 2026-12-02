use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};

fn solve(sfen: &str, budget: u64) -> DfpnResult {
    let b = Board::from_sfen(sfen).unwrap();
    let mut s = DfpnSolver::new(budget);
    s.solve(&b)
}

#[test]
fn dfpn_mate_in_one() {
    match solve("8k/9/8P/9/9/9/9/9/7R1 b G 1", 1_000_000) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 1);
            assert!(pv_minimal);
        }
        other => panic!("expected mate in 1, got {other:?}"),
    }
}

#[test]
fn dfpn_z076_excl_mate_in_three() {
    // df-pn proves the mate (strict), then the PV is refined to the
    // shortest mudaai-excluded line: 3 moves, no futile interpositions.
    match solve(
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        10_000_000,
    ) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
        }
        other => panic!("expected mate (mudaai-exclusion) in 3, got {other:?}"),
    }
}

#[test]
fn dfpn_bare_king_no_mate() {
    match solve("9/9/9/9/4k4/9/9/9/9 b G 1", 1_000_000) {
        DfpnResult::NoMate { .. } => {}
        other => panic!("expected no mate, got {other:?}"),
    }
}

#[test]
fn dfpn_solver_reuse_across_positions() {
    // Regression (review P0-4, 2026-12-01): a reused solver used to
    // search from the previous position's root and return its
    // verdict for the new position.
    let nomate = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    let mate1 = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
    let mut s = DfpnSolver::new(1_000_000);
    assert!(matches!(s.solve(&nomate), DfpnResult::NoMate { .. }));
    match s.solve(&mate1) {
        DfpnResult::Mate { pv, .. } => assert_eq!(pv.len(), 1),
        other => panic!("reused solver: expected mate in 1, got {other:?}"),
    }
    // The other order must work too: mate first, then no-mate.
    assert!(matches!(s.solve(&nomate), DfpnResult::NoMate { .. }));
}

#[test]
fn dfpn_proof_only_skips_refinement() {
    // LONG_MATE_ROADMAP Phase 1: ProofOnly returns the strict df-pn
    // line (9 plies for z076) without the minimal/mudaai refinement
    // that the full pipeline applies (which reports 3).
    let b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut s = DfpnSolver::new(10_000_000);
    s.set_use_tt_engine(false);
    s.set_proof_only(true);
    match s.solve(&b) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 9);
            assert!(!pv_minimal);
        }
        other => panic!("expected strict mate in 9, got {other:?}"),
    }
    assert!(s.est_nodes() > 0, "estimation cost must be counted");
    // max_depth is the deepest df-pn descent, which is shallower
    // than the PV here: the estimation search proves subtrees
    // without growing the df-pn path.
    assert!(s.max_depth() > 0);
}

#[test]
fn dfpn_mid_run_cancellation_returns_unknown_never_nomate() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    // Bare king + rook is a hard cyclic/no-mate graph that runs long enough
    // for a background thread to cancel mid-search.
    let b = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(15));
        stop2.store(true, Ordering::Relaxed);
    });
    let mut s = DfpnSolver::new(10_000_000);
    s.set_proof_only(true);
    s.set_cancellation(Some(stop), None);
    let result = s.solve(&b);
    let _ = handle.join();
    match result {
        DfpnResult::Unknown { visits, .. } => {
            assert!(visits > 0, "cancellation should happen mid-search");
        }
        other => panic!("mid-run cancellation must yield Unknown, got {other:?}"),
    }
}

#[test]
fn dfpn_expired_and_short_deadlines_stop_promptly_including_estimate() {
    use std::time::{Duration, Instant};

    let b = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();

    // Already-expired deadline must abort on the very first visit/estimate step
    let mut s_expired = DfpnSolver::new(10_000_000);
    s_expired.set_proof_only(true);
    s_expired.set_cancellation(None, Some(Instant::now() - Duration::from_secs(1)));
    match s_expired.solve(&b) {
        DfpnResult::Unknown { visits, .. } => {
            assert!(
                visits <= 1,
                "expired deadline did too many visits: {visits}"
            );
            assert!(
                s_expired.est_nodes() <= 1,
                "expired deadline must not run full estimate: {}",
                s_expired.est_nodes()
            );
        }
        other => panic!("expired deadline must yield Unknown, got {other:?}"),
    }

    // Short deadline on a hard position must terminate promptly, not overrun in estimate()
    let mut s_short = DfpnSolver::new(10_000_000);
    s_short.set_proof_only(true);
    s_short.set_cancellation(None, Some(Instant::now() + Duration::from_millis(30)));
    let t0 = Instant::now();
    let res = s_short.solve(&b);
    let elapsed = t0.elapsed();
    assert!(
        matches!(res, DfpnResult::Unknown { .. }),
        "short deadline should yield Unknown, got {res:?}"
    );
    assert!(
        elapsed < Duration::from_millis(500),
        "short deadline overran: {elapsed:?}"
    );
}

#[test]
fn dfpn_proof_only_records_proven_upper_bound_and_timings() {
    // Mate-in-1 and z076 (9 strict plies / 3 nominal) in ProofOnly mode
    let b1 = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
    let mut s = DfpnSolver::new(1_000_000);
    s.set_proof_only(true);
    match s.solve(&b1) {
        DfpnResult::Mate { pv, .. } => {
            assert_eq!(pv.len(), 1);
            assert_eq!(s.last_proven_upper_bound(), Some(1));
            assert!(s.last_timings().total_us >= s.last_timings().proof_search_us);
        }
        other => panic!("expected Mate, got {other:?}"),
    }

    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut s2 = DfpnSolver::new(2_000_000);
    s2.set_proof_only(true);
    match s2.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(!pv.is_empty());
            assert!(!pv_minimal);
            let ub = s2
                .last_proven_upper_bound()
                .expect("ProofOnly fresh mate should record proven upper bound");
            assert!(
                ub >= pv.len(),
                "proven upper bound {ub} must be >= pv.len() {}",
                pv.len()
            );
            assert!(s2.last_timings().total_us >= s2.last_timings().proof_search_us);
        }
        other => panic!("expected z076 Mate in ProofOnly, got {other:?}"),
    }
}

#[test]
fn dfpn_normal_solve_populates_phase_timings() {
    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut s = DfpnSolver::new(2_000_000);
    match s.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
            let t = s.last_timings();
            assert!(t.total_us >= t.proof_search_us);
            assert!(
                t.refine_andor_us > 0 || t.mudaai_filter_us > 0 || t.pp_harvest_extract_us > 0,
                "expected post-processing timings to be recorded on normal z076 solve: {t:?}"
            );
        }
        other => panic!("expected z076 Mate, got {other:?}"),
    }
}

#[test]
fn dfpn_root_rebuild_budget_disabled_skips_fallback_and_preserves_soundness() {
    use rust_tsume::dfpn::RootRebuildBudget;

    let default_s = DfpnSolver::new(1_000_000);
    assert_eq!(
        default_s.root_rebuild_budget(),
        RootRebuildBudget {
            max_nodes: 50_000,
            max_ms: None,
        }
    );

    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut s = DfpnSolver::new(2_000_000);
    s.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 0,
        max_ms: None,
    });
    match s.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
            let t = s.last_timings();
            assert_eq!(t.pp_root_rebuild_us, 0);
            assert_eq!(t.pp_root_rebuild_nodes, 0);
            assert!(!t.pp_root_rebuilt);
            assert_eq!(t.pp_root_rebuild_stop, None);
        }
        other => panic!("expected z076 Mate, got {other:?}"),
    }
}

#[test]
fn dfpn_root_rebuild_budget_records_clone_and_node_stats() {
    use rust_tsume::control::StopReason;
    use rust_tsume::dfpn::RootRebuildBudget;

    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();

    // Small budget stops promptly with NodeBudget without losing the mate result
    // when fallback rebuild runs (`keep_proofs = false`).
    let mut s_small = DfpnSolver::new(2_000_000);
    s_small.set_use_tt_engine(false);
    s_small.set_keep_proofs(false);
    s_small.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 50,
        max_ms: None,
    });
    match s_small.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
            let t = s_small.last_timings();
            assert!(!t.pp_root_extracted_direct);
            assert!(t.pp_root_rebuild_nodes >= 50);
            assert!(!t.pp_root_rebuilt);
            assert_eq!(t.pp_root_rebuild_stop, Some(StopReason::NodeBudget));
        }
        other => panic!("expected z076 Mate, got {other:?}"),
    }

    // Ample budget rebuilds root cleanly and populates clone counters
    let mut s_ok = DfpnSolver::new(2_000_000);
    s_ok.set_use_tt_engine(false);
    s_ok.set_keep_proofs(false);
    s_ok.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 500_000,
        max_ms: None,
    });
    match s_ok.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
            let t = s_ok.last_timings();
            assert!(!t.pp_root_extracted_direct);
            assert!(t.pp_root_rebuilt);
            assert!(t.pp_root_rebuild_nodes > 0);
            assert!(t.pp_root_rebuild_calls > 0);
            assert!(t.pp_root_rebuild_memo_hits > 0);
            assert_eq!(t.pp_root_rebuild_clone_calls, 0);
            assert_eq!(t.pp_root_rebuild_clone_nodes, 0);
            assert_eq!(t.pp_root_rebuild_stop, None);
        }
        other => panic!("expected z076 Mate, got {other:?}"),
    }
}

#[test]
fn dfpn_extracts_verified_root_proof_dag_directly_without_fallback_on_z076() {
    use rust_tsume::dfpn::RootRebuildBudget;
    use rust_tsume::proof::check_proof_dag;

    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut s = DfpnSolver::new(2_000_000);
    s.set_use_tt_engine(false);
    s.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 0,
        max_ms: None,
    });
    match s.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
        }
        other => panic!("expected z076 Mate, got {other:?}"),
    }
    let t = s.last_timings();
    assert!(
        t.pp_root_extracted_direct,
        "root ProofDag should extract directly"
    );
    assert!(!t.pp_root_rebuilt);
    assert_eq!(t.pp_root_rebuild_nodes, 0);
    assert!(t.proof_dag_nodes > 0);
    assert!(t.proof_dag_bytes > 0);
    let dag = s.last_proof_dag().expect("last_proof_dag should be stored");
    assert!(check_proof_dag(&z076, dag));

    // Warm second solve on same solver reuses cached ProofDag with 0 df-pn visits.
    match s.solve(&z076) {
        DfpnResult::Mate {
            pv,
            visits,
            pv_minimal,
            ..
        } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
            assert_eq!(visits, 0);
            assert!(s.proof_pieces_hits() >= 1);
        }
        other => panic!("expected warm z076 Mate, got {other:?}"),
    }
}

#[test]
fn dfpn_extracts_verified_root_proof_dag_directly_on_z010() {
    use rust_tsume::dfpn::RootRebuildBudget;
    use rust_tsume::proof::check_proof_dag;

    let z010 =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let mut s = DfpnSolver::new(2_000_000);
    s.set_use_tt_engine(false);
    s.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 0,
        max_ms: None,
    });
    match s.solve(&z010) {
        DfpnResult::Mate { pv, .. } => {
            assert!(!pv.is_empty());
        }
        other => panic!("expected z010 Mate, got {other:?}"),
    }
    let t = s.last_timings();
    assert!(
        t.pp_root_extracted_direct,
        "z010 root ProofDag must extract directly without fallback"
    );
    assert!(!t.pp_root_rebuilt);
    assert_eq!(t.pp_root_rebuild_nodes, 0);
    assert!(t.est_proofs_stored > 0);
    let dag = s
        .last_proof_dag()
        .expect("z010 last_proof_dag should be stored");
    assert!(check_proof_dag(&z010, dag));
}

#[cfg(feature = "research-frontier-witness")]
#[test]
fn dfpn_frontier_witness_coexists_with_direct_proof_dag_on_z076() {
    use rust_tsume::dfpn::RootRebuildBudget;
    use rust_tsume::proof::check_proof_dag;

    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut s = DfpnSolver::new(2_000_000);
    // Frontier hints are consulted only by the legacy engine's
    // `estimate()`; the TT engine (the default since PR #57) never
    // touches them, so pin the engine this feature integrates with.
    s.set_use_tt_engine(false);
    s.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 0,
        max_ms: None,
    });
    match s.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
        }
        other => panic!("expected z076 Mate, got {other:?}"),
    }
    let (_generated, hits) = s.estimate_movegen_counts();
    assert!(
        hits > 0,
        "expected frontier witness reuse hits under feature research-frontier-witness"
    );
    let t = s.last_timings();
    assert!(t.pp_root_extracted_direct);
    assert_eq!(t.pp_root_rebuild_nodes, 0);
    let dag = s.last_proof_dag().expect("last_proof_dag should be stored");
    assert!(check_proof_dag(&z076, dag));
}

#[test]
fn dfpn_cache_hit_distinguishes_exact_and_covering_proof_dag_across_hands() {
    use rust_tsume::control::Control;
    use rust_tsume::piece::Color;
    use rust_tsume::proof::{check_proof_dag, verify_proof_dag_covering};
    use std::sync::Arc;

    // Defender pawn allows P*4b interposition after 2b3c (strict 3-ply mate); without
    // defender pawn, 2b3c is immediate 1-ply mate.
    let with_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let no_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b - 1").unwrap();
    let extra_atk_g = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b Gp 1").unwrap();

    let mut s = DfpnSolver::new(200_000);
    match s.solve(&with_def_p) {
        DfpnResult::Mate { pv, .. } => {
            assert!(!pv.is_empty());
            assert_eq!(s.last_proven_upper_bound(), Some(3));
        }
        other => panic!("expected Mate for with_def_p, got {other:?}"),
    }
    let initial_exact = s
        .last_proof_dag()
        .expect("fresh solve must populate strict last_proof_dag");
    assert!(check_proof_dag(&with_def_p, initial_exact));
    assert!(s.proof_pieces_len() >= 1);

    // 1. Shrunken defender hand: cache hits, covering DAG stays valid under covering
    //    semantics (upper_bound == 1) while failing strict check on `no_def_p`, and
    //    `last_proof_dag()` returns a newly specialized strictly valid DAG.
    match s.solve(&no_def_p) {
        DfpnResult::Mate { pv, visits, .. } => {
            assert_eq!(visits, 0, "expected ProofPieces cache hit");
            assert_eq!(pv.len(), 1);
            assert_eq!(s.last_proven_upper_bound(), Some(1));
            assert!(s.proof_pieces_hits() >= 1);
        }
        other => panic!("expected cache-hit Mate for no_def_p, got {other:?}"),
    }
    let cov = s
        .last_covering_proof_dag()
        .expect("cache hit must populate last_covering_proof_dag");
    let exact = s
        .last_proof_dag()
        .expect("cache hit with shrunken defender hand must specialize last_proof_dag");
    assert!(
        !check_proof_dag(&no_def_p, cov),
        "original 3-ply DAG must fail strict check on immediate 1-ply no_def_p"
    );
    let mut ctl = Control::unlimited();
    let verified_cov = verify_proof_dag_covering(&no_def_p, cov, Color::Black, &mut ctl)
        .unwrap()
        .expect("original DAG must pass covering verification on no_def_p");
    assert_eq!(verified_cov.upper_bound, 1);
    assert!(
        check_proof_dag(&no_def_p, exact),
        "last_proof_dag contract requires strict validity for current board"
    );
    assert!(
        !Arc::ptr_eq(exact, cov),
        "strict specialized DAG must be distinct from covering-only cached DAG"
    );

    // 2. Enlarged attacker hand with identical defender hand: original cached DAG
    //    already passes strict check and is shared directly without cloning.
    match s.solve(&extra_atk_g) {
        DfpnResult::Mate { pv, visits, .. } => {
            assert_eq!(visits, 0, "expected ProofPieces cache hit");
            assert!(!pv.is_empty());
            assert_eq!(s.last_proven_upper_bound(), Some(3));
        }
        other => panic!("expected cache-hit Mate for extra_atk_g, got {other:?}"),
    }
    let cov2 = s
        .last_covering_proof_dag()
        .expect("cache hit must populate last_covering_proof_dag");
    let exact2 = s
        .last_proof_dag()
        .expect("cache hit with identical defender hand must populate last_proof_dag");
    assert!(check_proof_dag(&extra_atk_g, exact2));
    assert!(
        Arc::ptr_eq(exact2, cov2),
        "exact and covering Arc should be shared when cached DAG is already strictly valid"
    );
}

#[test]
fn dfpn_proof_dag_only_mode_extracts_verified_dag_without_refinement() {
    use rust_tsume::dfpn::{RootRebuildBudget, SolveMode};
    use rust_tsume::proof::check_proof_dag;

    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();

    // ProofOnly keeps fast raw-search behaviour (no ProofDag post-processing).
    let mut s_fast = DfpnSolver::new(2_000_000);
    s_fast.set_use_tt_engine(false);
    s_fast.set_proof_only(true);
    assert_eq!(s_fast.solve_mode(), SolveMode::ProofOnly);
    match s_fast.solve(&z076) {
        DfpnResult::Mate { pv_minimal, .. } => assert!(!pv_minimal),
        other => panic!("expected z076 ProofOnly Mate, got {other:?}"),
    }
    assert!(s_fast.last_proof_dag().is_none());
    assert_eq!(s_fast.last_timings().refine_andor_us, 0);

    // ProofDagOnly extracts and caches a verified complete ProofDag without running refine_mate.
    let mut s_dag = DfpnSolver::new(2_000_000);
    s_dag.set_use_tt_engine(false);
    s_dag.set_solve_mode(SolveMode::ProofDagOnly);
    s_dag.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 0,
        max_ms: None,
    });
    match s_dag.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(!pv.is_empty());
            assert!(!pv_minimal);
        }
        other => panic!("expected z076 ProofDagOnly Mate, got {other:?}"),
    }
    let t = s_dag.last_timings();
    assert!(t.pp_root_extracted_direct);
    assert_eq!(t.pp_root_rebuild_nodes, 0);
    assert_eq!(t.refine_andor_us, 0);
    assert_eq!(t.mudaai_filter_us, 0);
    assert_eq!(s_dag.last_proven_upper_bound(), Some(9));
    let dag = s_dag
        .last_proof_dag()
        .expect("ProofDagOnly must expose strict last_proof_dag");
    assert!(check_proof_dag(&z076, dag));

    // Warm solve in ProofDagOnly hits cached ProofPieces without refinement too.
    match s_dag.solve(&z076) {
        DfpnResult::Mate {
            visits, pv_minimal, ..
        } => {
            assert_eq!(visits, 0);
            assert!(!pv_minimal);
        }
        other => panic!("expected warm z076 ProofDagOnly Mate, got {other:?}"),
    }
    assert_eq!(s_dag.last_timings().refine_andor_us, 0);
    assert!(check_proof_dag(
        &z076,
        s_dag
            .last_proof_dag()
            .expect("warm ProofDagOnly solve must keep strict last_proof_dag")
    ));
}

#[test]
fn dfpn_proof_dag_only_cold_extraction_failure_returns_unknown() {
    use rust_tsume::dfpn::{RootRebuildBudget, SolveMode};

    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut s = DfpnSolver::new(2_000_000);
    s.set_use_tt_engine(false);
    s.set_solve_mode(SolveMode::ProofDagOnly);
    s.set_keep_proofs(false);
    s.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 0,
        max_ms: None,
    });

    match s.solve(&z076) {
        DfpnResult::Unknown { .. } => {}
        other => panic!(
            "ProofDagOnly must return Unknown when root ProofDag cannot be obtained, got {other:?}"
        ),
    }
    assert!(s.last_proof_dag().is_none());
}

#[test]
fn dfpn_proof_dag_only_warm_specialization_budget_exhaustion_returns_unknown() {
    use rust_tsume::dfpn::SolveMode;

    let with_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let no_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b - 1").unwrap();

    let mut s = DfpnSolver::new(200_000);
    s.set_solve_mode(SolveMode::ProofDagOnly);
    match s.solve(&with_def_p) {
        DfpnResult::Mate { .. } => {}
        other => panic!("expected Mate for with_def_p in ProofDagOnly, got {other:?}"),
    }
    assert!(s.last_proof_dag().is_some());

    // Budget = 4 covers lookup_dag_controlled (2 steps) + strict check returning false (2 steps),
    // then runs out on specialization's first step: covering proof succeeded, strict did not.
    s.set_visit_budget(4);
    match s.solve(&no_def_p) {
        DfpnResult::Unknown { visits, nodes } => {
            assert_eq!(visits, 0);
            assert_eq!(nodes, 0);
        }
        other => panic!(
            "ProofDagOnly must return Unknown when warm specialization runs out of budget, got {other:?}"
        ),
    }
    assert!(
        s.last_covering_proof_dag().is_some(),
        "covering proof DAG from cache hit should remain inspectable"
    );
    assert!(
        s.last_proof_dag().is_none(),
        "strict last_proof_dag must be None when specialization fails"
    );
}

#[test]
fn dfpn_mode_switch_proof_dag_only_to_proof_only_skips_warm_strict_postprocessing() {
    use rust_tsume::dfpn::SolveMode;

    let with_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let no_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b - 1").unwrap();

    let mut s = DfpnSolver::new(200_000);
    s.set_solve_mode(SolveMode::ProofDagOnly);
    assert!(matches!(s.solve(&with_def_p), DfpnResult::Mate { .. }));

    // Switch to ProofOnly with cache already populated: neither identical-board lookup nor
    // shrunken-hand lookup should perform strict check or specialization.
    s.set_solve_mode(SolveMode::ProofOnly);
    for board in [&with_def_p, &no_def_p] {
        match s.solve(board) {
            DfpnResult::Mate {
                visits, pv_minimal, ..
            } => {
                assert_eq!(visits, 0);
                assert!(!pv_minimal);
            }
            other => panic!("expected warm ProofOnly Mate, got {other:?}"),
        }
        assert!(
            s.last_covering_proof_dag().is_some(),
            "cache-hit covering DAG should be recorded"
        );
        assert!(
            s.last_proof_dag().is_none(),
            "ProofOnly warm cache hit must skip strict DAG postprocessing"
        );
    }
}

#[test]
fn dfpn_proof_dag_memory_accounting_handles_shared_and_distinct_arcs() {
    use rust_tsume::proof::ProofDag;
    use std::sync::Arc;

    let with_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1").unwrap();
    let no_def_p = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b - 1").unwrap();
    let extra_atk_g = Board::from_sfen("3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b Gp 1").unwrap();

    let mut s = DfpnSolver::new(200_000);
    assert!(matches!(s.solve(&with_def_p), DfpnResult::Mate { .. }));

    let empty_arena = ProofDag::new();

    // Shared Arc case: exact and covering point to the same Arc -> counted once.
    assert!(matches!(
        s.solve(&extra_atk_g),
        DfpnResult::Mate { visits: 0, .. }
    ));
    let exact_shared = s.last_proof_dag().unwrap();
    let cov_shared = s.last_covering_proof_dag().unwrap();
    assert!(Arc::ptr_eq(exact_shared, cov_shared));
    assert_eq!(
        s.last_timings().proof_dag_nodes,
        empty_arena.len() + exact_shared.len()
    );
    assert_eq!(
        s.last_timings().proof_dag_bytes,
        empty_arena.estimated_bytes() + exact_shared.estimated_bytes()
    );

    // Distinct Arc case: exact != covering -> both are summed without undercounting.
    assert!(matches!(
        s.solve(&no_def_p),
        DfpnResult::Mate { visits: 0, .. }
    ));
    let exact_dist = s.last_proof_dag().unwrap();
    let cov_dist = s.last_covering_proof_dag().unwrap();
    assert!(!Arc::ptr_eq(exact_dist, cov_dist));
    assert_eq!(
        s.last_timings().proof_dag_nodes,
        empty_arena.len() + exact_dist.len() + cov_dist.len()
    );
    assert_eq!(
        s.last_timings().proof_dag_bytes,
        empty_arena.estimated_bytes() + exact_dist.estimated_bytes() + cov_dist.estimated_bytes()
    );
}

#[test]
fn any_evasion_short_circuit_matches_evasion_moves() {
    use rust_tsume::movegen::{any_evasion, evasion_moves};

    let sfens = [
        // In check, mate in 0 (bare head gold with backup)
        "4k4/4G4/4P4/9/9/9/9/9/9 w - 1",
        // In check, only capture/king/interposition evasions
        "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
        "9/9/9/4k4/9/9/4R4/9/9 w gsnlp 1",
        // Uchifuzume: pawn drop gives check that must NOT allow pawn-drop evasion
        "4k4/9/4P4/9/9/9/9/9/9 w R - 1",
        // Not in check (fallback to legal_moves)
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        // Double check
        "4k4/9/4R4/9/9/9/9/9/9 w p 1",
    ];
    for sfen in sfens {
        let board = Board::from_sfen(sfen).unwrap();
        let (real, inter) = evasion_moves(&board);
        assert_eq!(
            any_evasion(&board),
            !real.is_empty() || !inter.is_empty(),
            "any_evasion mismatch on {sfen}"
        );
    }
}

#[test]
fn est_mode_static_adaptive_and_delayed_interpositions_soundness() {
    use rust_tsume::control::Control;
    use rust_tsume::dfpn::{EstMode, SolveMode};
    use rust_tsume::oracle::{oracle_solve, OracleVerdict};
    use rust_tsume::proof::{check_proof_dag_for_controlled, verify_proof_dag_covering};

    let oracle_positions = [
        // Mate in 1
        "4k4/9/4P4/9/9/9/9/9/9 b G 1",
        // NoMate bare king with pawn (uchifuzume forbidden)
        "4k4/9/9/9/9/9/9/9/9 b P 1",
        // Checkless no-mate
        "9/9/9/9/4k4/9/9/9/9 b - 1",
        // Interposition-heavy sibling of the F3 position: Mate in 1
        // (oracle, 13 nodes). Corrected per finding F3; was
        // mislabelled "bounded NoMate".
        "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b G2p 1",
        // 3-ply mate with checkless decoy
        "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
    ];

    for (mode, delay) in [
        (EstMode::Static, false),
        (EstMode::Static, true),
        (EstMode::Adaptive, true),
    ] {
        for sfen in oracle_positions {
            let board = Board::from_sfen(sfen).unwrap();
            let (expected, _) = oracle_solve(&board, 20_000);
            let mut s = DfpnSolver::new(20_000);
            s.set_est_mode(mode);
            s.set_delayed_interpositions(delay);
            s.set_solve_mode(SolveMode::ProofDagOnly);
            match (expected, s.solve(&board)) {
                (OracleVerdict::Mate(_), DfpnResult::Mate { pv, .. }) => {
                    assert!(!pv.is_empty());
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
                (OracleVerdict::NoMate, DfpnResult::NoMate { .. }) => {}
                (OracleVerdict::Unknown, DfpnResult::Unknown { .. }) => {}
                (exp, got) => panic!("parity mismatch for {mode:?}/delay={delay} on {sfen}: expected {exp:?}, got {got:?}"),
            }
        }

        // Full minimization & strict DAG verification on z076 and z010-family small mate
        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut s_full = DfpnSolver::new(500_000);
        s_full.set_est_mode(mode);
        s_full.set_delayed_interpositions(delay);
        match s_full.solve(&z076) {
            DfpnResult::Mate { pv, pv_minimal, .. } => {
                assert!(pv_minimal);
                assert_eq!(pv.len(), 3);
                let dag = s_full.last_proof_dag().unwrap();
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &z076,
                        dag,
                        z076.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
            }
            other => {
                panic!("expected z076 minimal Mate under {mode:?}/delay={delay}, got {other:?}")
            }
        }
    }
}

#[test]
fn est_mode_static_and_delayed_interpositions_respect_cancellation() {
    use rust_tsume::dfpn::EstMode;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let board = Board::from_sfen("9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1").unwrap();
    for (mode, delay) in [(EstMode::Static, true), (EstMode::Adaptive, true)] {
        let mut s = DfpnSolver::new(1_000_000);
        s.set_est_mode(mode);
        s.set_delayed_interpositions(delay);
        let stop = Arc::new(AtomicBool::new(true));
        s.set_cancellation(Some(stop), None);
        assert!(matches!(s.solve(&board), DfpnResult::Unknown { .. }));

        let mut s_dl = DfpnSolver::new(1_000_000);
        s_dl.set_est_mode(mode);
        s_dl.set_delayed_interpositions(delay);
        s_dl.set_cancellation(None, Some(Instant::now() - Duration::from_millis(5)));
        assert!(matches!(s_dl.solve(&board), DfpnResult::Unknown { .. }));
    }
}

#[test]
fn verified_tt_engine_is_the_default() {
    // Default flipped in PR-C: definite verdicts must come from the
    // certificate-checked engine unless RT_TT_ENGINE disables it.
    if std::env::var_os("RT_TT_ENGINE").is_none() {
        let s = DfpnSolver::new(1_000);
        assert!(s.use_tt_engine(), "TT engine must be the default");
        if std::env::var_os("RT_TT_MB").is_none() {
            assert_eq!(s.tt_mb(), rust_tsume::dfpn::DEFAULT_TT_MB);
            assert_eq!(rust_tsume::dfpn::DEFAULT_TT_MB, 64);
        }
    }
}
