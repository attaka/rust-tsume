//! Regression tests for Method A (proof -> refine transfer of
//! certified disproof facts, `DfpnSolver::set_tt_disproof_transfer`,
//! cap `TT_DISPROOF_TRANSFER_CAP` = 16,384, default on).
//!
//! Independent-review conditions (Issue #25 comment 7384051693):
//! item 2a (on/off differential) and 2d (root sentinel) live here;
//! 2b (export purity) is a `tt_dfpn` unit test and 2c (cap) a `dfpn`
//! unit test, where the TT and the retained facts are directly
//! visible.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};

const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const INTERPOSITION: &str = "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1";

fn solver(transfer: bool) -> DfpnSolver {
    let mut s = DfpnSolver::new(10_000_000);
    s.set_use_tt_engine(true);
    s.set_tt_mb(4);
    s.set_tt_disproof_transfer(transfer);
    s
}

/// (verdict tag, pv_minimal, certified strict upper bound) — the
/// quantities the review requires to be transfer-invariant. `visits`
/// and the refined PV itself may legitimately differ: the seeds only
/// change the bounded search's trajectory.
fn outcome(s: &DfpnSolver, r: &DfpnResult) -> (u8, Option<bool>, Option<usize>) {
    let tag = match r {
        DfpnResult::Mate { .. } => 0,
        DfpnResult::NoMate { .. } => 1,
        DfpnResult::Unknown { .. } => 2,
    };
    let minimal = match r {
        DfpnResult::Mate { pv_minimal, .. } => Some(*pv_minimal),
        _ => None,
    };
    (tag, minimal, s.last_proven_upper_bound())
}

#[test]
fn method_a_transfer_on_off_differential() {
    // Review condition 2a. No deadline is set and the visit budget is
    // generous, so nothing here is under deadline pressure: any
    // on/off difference would be a semantic difference, not a
    // scheduling artifact. The flag must also default to on
    // (default-on adoption, Issue #25 comment 7391190509).
    let mut default_solver = DfpnSolver::new(10_000_000);
    default_solver.set_use_tt_engine(true);
    assert!(
        default_solver.tt_disproof_transfer(),
        "transfer must default to on"
    );

    let corpus = [
        // Mate in 1.
        "8k/9/8P/9/9/9/9/9/7R1 b G 1",
        // 3-ply mate with checkless decoy.
        "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
        // Interposition-heavy (strict mate in 5).
        INTERPOSITION,
        // Exports dozens of certified disproof facts.
        Z076,
        // NoMate control (the transfer only engages on the Mate path).
        "9/9/9/9/4k4/9/9/9/9 b G 1",
        // Repetition-prone NoMate (history-dependent search).
        "9/9/9/9/4k4/9/9/9/4R4 b - 1",
    ];
    for sfen in corpus {
        let board = Board::from_sfen(sfen).unwrap();
        let mut off = solver(false);
        let r_off = off.solve(&board);
        assert_eq!(
            off.tt_disproof_facts_len(),
            0,
            "off must retain no facts ({sfen})"
        );
        let mut on = solver(true);
        let r_on = on.solve(&board);
        assert_eq!(
            outcome(&on, &r_on),
            outcome(&off, &r_off),
            "transfer changed the outcome on {sfen}"
        );
    }

    // The transfer actually engages where facts exist.
    let board = Board::from_sfen(Z076).unwrap();
    let mut on = solver(true);
    let _ = on.solve(&board);
    assert!(on.tt_disproof_facts_len() > 0);
}

#[test]
fn method_a_facts_never_cross_root_boards() {
    // Review condition 2d (root sentinel): facts are retained on the
    // solver instance for a warm refine of the *same* root board and
    // must never be recorded into a different board's refine.
    let a = Board::from_sfen(Z076).unwrap();
    let b = Board::from_sfen(INTERPOSITION).unwrap();

    // Baselines: B alone, transfer on and off.
    let mut b_on = solver(true);
    let r_b_on = b_on.solve(&b);
    let base_on = outcome(&b_on, &r_b_on);
    let mut b_off = solver(false);
    let r_b_off = b_off.solve(&b);
    assert_eq!(outcome(&b_off, &r_b_off), base_on);

    // One instance: B fresh (its own facts are recorded into its
    // refine), then A (the retained facts are replaced by A's), then
    // B again — the second B solve hits the proof-pieces cache and
    // refines warm, with A's facts still retained on the instance.
    let mut s = solver(true);
    let r1 = s.solve(&b);
    assert_eq!(outcome(&s, &r1), base_on);
    let seeded_b = s
        .last_shortest_stats()
        .expect("B's refine must run")
        .seeded_disproofs;
    assert!(seeded_b > 0, "B's own facts must be recorded for B");
    assert_eq!(seeded_b, s.tt_disproof_facts_len());

    let ra = s.solve(&a);
    assert!(matches!(ra, DfpnResult::Mate { .. }));
    assert!(
        s.tt_disproof_facts_len() > 0,
        "A's facts must be retained after solving A"
    );

    let r2 = s.solve(&b);
    assert_eq!(outcome(&s, &r2), base_on, "warm B result must not change");
    let seeded_warm = s
        .last_shortest_stats()
        .expect("warm B refine must run")
        .seeded_disproofs;
    assert_eq!(
        seeded_warm, 0,
        "A's facts must not be recorded into B's refine"
    );
}
