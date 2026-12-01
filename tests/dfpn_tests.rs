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
            max_ms: Some(500),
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
    let mut s_small = DfpnSolver::new(2_000_000);
    s_small.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 50,
        max_ms: None,
    });
    match s_small.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
            let t = s_small.last_timings();
            assert!(t.pp_root_rebuild_nodes >= 50);
            assert!(!t.pp_root_rebuilt);
            assert_eq!(t.pp_root_rebuild_stop, Some(StopReason::NodeBudget));
        }
        other => panic!("expected z076 Mate, got {other:?}"),
    }

    // Ample budget rebuilds root cleanly and populates clone counters
    let mut s_ok = DfpnSolver::new(2_000_000);
    s_ok.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 500_000,
        max_ms: None,
    });
    match s_ok.solve(&z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert_eq!(pv.len(), 3);
            assert!(pv_minimal);
            let t = s_ok.last_timings();
            assert!(t.pp_root_rebuilt);
            assert!(t.pp_root_rebuild_nodes > 0);
            assert!(t.pp_root_rebuild_calls > 0);
            assert!(t.pp_root_rebuild_clone_calls > 0);
            assert!(t.pp_root_rebuild_clone_nodes >= t.pp_root_rebuild_clone_calls);
            assert_eq!(t.pp_root_rebuild_stop, None);
        }
        other => panic!("expected z076 Mate, got {other:?}"),
    }
}
