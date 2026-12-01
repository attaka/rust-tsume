//! Differential tests for disproof-direction hand dominance (Phase A-5).
//!
//! Compares `DfpnSolver` (`proof_only = true`, with `use_dominance` both
//! enabled and disabled) against the independent least-fixed-point
//! `oracle_solve` across single-king, nifu, uchifuzume, double-king +
//! reverse-check, capture-replenished, white-attacker, and cyclic
//! position families, and verifies non-vacuous oracle/dominance coverage.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SimpleVerdict {
    Mate,
    NoMate,
    Unknown,
}

#[derive(Debug, Default)]
struct DiffStats {
    oracle_decided: usize,
    both_decided: usize,
    total_dom_hits: u64,
}

fn dfpn_verdict(sfen: &str, use_dom: bool, budget: u64) -> (SimpleVerdict, u64) {
    let board = Board::from_sfen(sfen).unwrap_or_else(|e| panic!("bad SFEN {sfen}: {e}"));
    let mut solver = DfpnSolver::new(budget);
    solver.set_proof_only(true);
    solver.set_use_dominance(use_dom);
    // Keep estimation lightweight in debug differential tests so thousands
    // of df-pn nodes (and dominance lookups) are exercised quickly.
    solver.set_est_config(1, 40, true);
    let verdict = match solver.solve(&board) {
        DfpnResult::Mate { .. } => SimpleVerdict::Mate,
        DfpnResult::NoMate { .. } => SimpleVerdict::NoMate,
        DfpnResult::Unknown { .. } => SimpleVerdict::Unknown,
    };
    (verdict, solver.dominance_hits())
}

fn check_against_oracle(cases: &[(&str, &str)], oracle_cap: usize, dfpn_budget: u64) -> DiffStats {
    let mut stats = DiffStats::default();
    for &(label, sfen) in cases {
        let board = Board::from_sfen(sfen).unwrap_or_else(|e| panic!("{label}: bad SFEN: {e}"));
        let (oracle, _) = oracle_solve(&board, oracle_cap);
        let (dom_on, dom_hits) = dfpn_verdict(sfen, true, dfpn_budget);
        let (dom_off, off_hits) = dfpn_verdict(sfen, false, dfpn_budget);
        assert_eq!(
            off_hits, 0,
            "{label}: dominance_hits must be 0 when disabled"
        );
        stats.total_dom_hits += dom_hits;

        if dom_on != SimpleVerdict::Unknown && dom_off != SimpleVerdict::Unknown {
            stats.both_decided += 1;
            assert_eq!(
                dom_on, dom_off,
                "{label} ({sfen}): dominance ON ({dom_on:?}) != OFF ({dom_off:?})"
            );
        }
        match oracle {
            OracleVerdict::Mate(_) => {
                stats.oracle_decided += 1;
                assert_ne!(
                    dom_on,
                    SimpleVerdict::NoMate,
                    "{label} ({sfen}): dom_on claimed NoMate on oracle Mate"
                );
                assert_ne!(
                    dom_off,
                    SimpleVerdict::NoMate,
                    "{label} ({sfen}): dom_off claimed NoMate on oracle Mate"
                );
            }
            OracleVerdict::NoMate => {
                stats.oracle_decided += 1;
                assert_ne!(
                    dom_on,
                    SimpleVerdict::Mate,
                    "{label} ({sfen}): dom_on claimed Mate on oracle NoMate"
                );
                assert_ne!(
                    dom_off,
                    SimpleVerdict::Mate,
                    "{label} ({sfen}): dom_off claimed Mate on oracle NoMate"
                );
            }
            OracleVerdict::Unknown => {}
        }
    }
    assert!(
        stats.oracle_decided > 0 && stats.both_decided > 0,
        "differential check must not be vacuous: {stats:?}"
    );
    stats
}

#[test]
fn dominance_actually_prunes_during_search() {
    let sfen = "8k/7P1/7L1/9/9/9/9/9/9 b GP 1";
    let (dom_on, hits_on) = dfpn_verdict(sfen, true, 100_000);
    let (dom_off, hits_off) = dfpn_verdict(sfen, false, 100_000);
    assert_eq!(dom_on, SimpleVerdict::NoMate);
    assert_eq!(dom_off, SimpleVerdict::NoMate);
    assert!(
        hits_on >= 2,
        "expected dominance pruning hits > 0 during search on {sfen}, got {hits_on}"
    );
    assert_eq!(
        hits_off, 0,
        "dominance_hits must stay 0 when dominance is disabled"
    );

    // Also verify bounded oracle agreement on direct NoMate corner positions.
    for nomate_sfen in ["8k/9/9/9/9/9/9/9/9 b P 1", "8k/9/9/9/9/9/9/9/9 b Gp 1"] {
        let board = Board::from_sfen(nomate_sfen).unwrap();
        let (oracle, _) = oracle_solve(&board, 5_000);
        let (dom, _) = dfpn_verdict(nomate_sfen, true, 30_000);
        assert_eq!(oracle, OracleVerdict::NoMate, "{nomate_sfen}");
        assert_eq!(dom, SimpleVerdict::NoMate, "{nomate_sfen}");
    }
}

#[test]
fn dominance_matches_oracle_across_single_king_and_monotonic_hands() {
    let cases = [
        ("mate1_gold", "8k/9/8P/9/9/9/9/9/7R1 b G 1"),
        ("mate1_extra_silver", "8k/9/8P/9/9/9/9/9/7R1 b GS 1"),
        ("mate1_def_pawn", "8k/9/8P/9/9/9/9/9/7R1 b Gp 1"),
        ("mate1_def_gold", "8k/9/8P/9/9/9/9/9/7R1 b Gg 1"),
        ("mate1_only_silver", "8k/9/8P/9/9/9/9/9/7R1 b S 1"),
        ("nomate_corner_pawn", "8k/9/9/9/9/9/9/9/9 b P 1"),
        ("nomate_corner_pawn_def_gp", "8k/9/9/9/9/9/9/9/9 b Pgp 1"),
        ("nomate_corner_gold_def_p", "8k/9/9/9/9/9/9/9/9 b Gp 1"),
        ("nomate_edge_silver", "4k4/9/9/9/9/9/9/9/9 b S 1"),
        ("nomate_edge_silver_def_2p", "4k4/9/9/9/9/9/9/9/9 b S2p 1"),
    ];
    let stats = check_against_oracle(&cases, 5_000, 30_000);
    assert!(stats.oracle_decided >= 8);
}

#[test]
fn dominance_matches_oracle_on_nifu_and_uchifuzume_families() {
    let cases = [
        // Nifu: Black already has a pawn on file 1
        ("nifu_blocked", "8k/9/8P/9/9/4B4/9/9/7R1 b P 1"),
        ("nifu_with_def_hand", "8k/9/8P/9/9/4B4/9/9/7R1 b Pp 1"),
        ("nifu_with_extra_atk", "8k/9/8P/9/9/4B4/9/9/7R1 b PG 1"),
        // Uchifuzume: P*1b would mate WK 1a, so it is illegal regardless of extra hands
        ("uchifuzume_base", "8k/9/9/9/9/4B4/9/9/7R1 b P 1"),
        ("uchifuzume_extra_def_p", "8k/9/9/9/9/4B4/9/9/7R1 b Pp 1"),
        ("uchifuzume_extra_def_gp", "8k/9/9/9/9/4B4/9/9/7R1 b Pgp 1"),
        ("uchifuzume_extra_atk_s", "8k/9/9/9/9/4B4/9/9/7R1 b PS 1"),
        // Simple non-mating uchifuzume where all pawns/pieces are verifiable by oracle
        ("uchifuzume_closed_no_rook", "8k/9/9/9/9/4B4/9/9/9 b P 1"),
        ("uchifuzume_closed_def_p", "8k/9/9/9/9/4B4/9/9/9 b Pp 1"),
    ];
    let stats = check_against_oracle(&cases, 4_000, 15_000);
    assert!(stats.oracle_decided >= 2);
}

#[test]
fn dominance_matches_oracle_on_double_king_and_reverse_check() {
    let cases = [
        // Double-king where Black checks and White can answer with reverse check
        ("dk_reverse_check_base", "k6r1/9/9/9/9/9/9/6g2/6B1K b - 1"),
        ("dk_reverse_check_atk_p", "k6r1/9/9/9/9/9/9/6g2/6B1K b P 1"),
        ("dk_reverse_check_def_p", "k6r1/9/9/9/9/9/9/6g2/6B1K b p 1"),
        // Double-king where defender reverse pawn drop could be uchifuzume on attacker king
        (
            "dk_def_rev_uchifuzume_base",
            "k8/9/9/9/9/9/6B2/6g2/8K b - 1",
        ),
        (
            "dk_def_rev_uchifuzume_def_p",
            "k8/9/9/9/9/9/6B2/6g2/8K b p 1",
        ),
        (
            "dk_def_rev_uchifuzume_atk_g",
            "k8/9/9/9/9/9/6B2/6g2/8K b Gp 1",
        ),
        // Double-king mate-in-1 with rook/gold
        ("dk_mate1", "8k/9/8P/9/9/9/9/9/K6R1 b G 1"),
        ("dk_mate1_def_p", "8k/9/8P/9/9/9/9/9/K6R1 b Gp 1"),
        // Double-king no-mate with gold in hand
        ("dk_nomate_gold", "8k/9/9/9/9/9/9/9/K8 b G 1"),
        ("dk_nomate_gold_def_p", "8k/9/9/9/9/9/9/9/K8 b Gp 1"),
    ];
    let stats = check_against_oracle(&cases, 4_000, 30_000);
    assert!(stats.oracle_decided >= 4);
}

#[test]
fn dominance_matches_oracle_on_captures_white_attacker_and_cycles() {
    let cases = [
        // Capture replenishes attacker hand
        ("capture_mate", "7gk/9/8P/9/9/9/9/9/7R1 b R 1"),
        ("capture_mate_def_p", "7gk/9/8P/9/9/9/9/9/7R1 b Rp 1"),
        ("capture_nomate", "7gk/9/9/9/9/9/9/9/9 b P 1"),
        // White-to-move attacker
        ("white_atk_mate1", "1r7/9/9/9/9/9/p8/9/K8 w g 1"),
        ("white_atk_mate1_def_p", "1r7/9/9/9/9/9/p8/9/K8 w gP 1"),
        ("white_atk_nomate", "8K/9/9/9/9/9/9/9/9 w g 1"),
        ("white_atk_nomate_def_p", "8K/9/9/9/9/9/9/9/9 w gP 1"),
        // Cyclic (bare king + rook): GHI stopgap makes df-pn return Unknown, never false Mate
        ("cyclic_rook_bare_king", "9/9/9/9/4k4/9/9/9/4R4 b - 1"),
        ("cyclic_rook_def_p", "9/9/9/9/4k4/9/9/9/4R4 b p 1"),
    ];
    let stats = check_against_oracle(&cases, 8_000, 30_000);
    assert!(stats.oracle_decided >= 6);
}

#[test]
fn dominance_monotonicity_across_hand_lattice() {
    // Direct pair comparisons between (P_strong, P_weak) where
    // atk(P_weak) <= atk(P_strong) and def(P_weak) >= def(P_strong):
    // NoMate at P_strong implies NoMate at P_weak, and Mate at P_weak
    // implies Mate at P_strong.
    let pairs = [
        // (board, strong_hand, weak_hand)
        ("8k/9/9/9/9/9/9/9/9", "b P 1", "b Pp 1"),
        ("8k/9/9/9/9/9/9/9/9", "b S 1", "b Sp 1"),
        ("8k/9/9/9/9/9/9/9/9", "b G 1", "b Gp 1"),
        ("4k4/9/9/9/9/9/9/9/9", "b P 1", "b Pp 1"),
        ("4k4/9/9/9/9/9/9/9/9", "b S 1", "b Sp 1"),
        ("8k/9/8P/9/9/9/9/9/7R1", "b GS 1", "b G 1"),
        ("8k/9/8P/9/9/9/9/9/7R1", "b G 1", "b Gp 1"),
        ("k6r1/9/9/9/9/9/9/6g2/6B1K", "b P 1", "b p 1"),
    ];
    let mut verified_nomate_pairs = 0usize;
    let mut verified_mate_pairs = 0usize;
    for (base, strong_h, weak_h) in pairs {
        let s_sfen = format!("{base} {strong_h}");
        let w_sfen = format!("{base} {weak_h}");
        let (o_strong, _) = oracle_solve(&Board::from_sfen(&s_sfen).unwrap(), 10_000);
        let (o_weak, _) = oracle_solve(&Board::from_sfen(&w_sfen).unwrap(), 10_000);
        let (d_strong, _) = dfpn_verdict(&s_sfen, true, 50_000);
        let (d_weak, _) = dfpn_verdict(&w_sfen, true, 50_000);

        if o_strong == OracleVerdict::NoMate {
            assert_eq!(
                o_weak,
                OracleVerdict::NoMate,
                "oracle monotonicity broken on {s_sfen} -> {w_sfen}"
            );
            assert_ne!(d_strong, SimpleVerdict::Mate);
            assert_ne!(d_weak, SimpleVerdict::Mate);
            if d_strong == SimpleVerdict::NoMate && d_weak == SimpleVerdict::NoMate {
                verified_nomate_pairs += 1;
            }
        }
        if matches!(o_weak, OracleVerdict::Mate(_)) {
            assert!(
                matches!(o_strong, OracleVerdict::Mate(_)),
                "oracle mate monotonicity broken on {w_sfen} -> {s_sfen}"
            );
            assert_ne!(d_weak, SimpleVerdict::NoMate);
            assert_ne!(d_strong, SimpleVerdict::NoMate);
            if d_weak == SimpleVerdict::Mate && d_strong == SimpleVerdict::Mate {
                verified_mate_pairs += 1;
            }
        }
    }
    assert!(
        verified_nomate_pairs >= 4,
        "expected >=4 verified NoMate pairs, got {verified_nomate_pairs}"
    );
    assert!(
        verified_mate_pairs >= 2,
        "expected >=2 verified Mate pairs, got {verified_mate_pairs}"
    );
}
