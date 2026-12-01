//! Differential tests for disproof-direction hand dominance (Phase A-5).
//!
//! Compares `DfpnSolver` (`proof_only = true`, with `use_dominance` both
//! enabled and disabled) against the independent least-fixed-point
//! `oracle_solve` across single-king, nifu, uchifuzume, double-king +
//! reverse-check, capture-replenished, white-attacker, and cyclic
//! position families.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SimpleVerdict {
    Mate,
    NoMate,
    Unknown,
}

fn dfpn_verdict(sfen: &str, use_dom: bool, budget: u64) -> SimpleVerdict {
    let board = Board::from_sfen(sfen).unwrap_or_else(|e| panic!("bad SFEN {sfen}: {e}"));
    let mut solver = DfpnSolver::new(budget);
    solver.set_proof_only(true);
    solver.set_use_dominance(use_dom);
    // Keep estimation lightweight in debug differential tests so thousands
    // of df-pn nodes (and dominance lookups) are exercised quickly.
    solver.set_est_config(1, 40, true);
    match solver.solve(&board) {
        DfpnResult::Mate { .. } => SimpleVerdict::Mate,
        DfpnResult::NoMate { .. } => SimpleVerdict::NoMate,
        DfpnResult::Unknown { .. } => SimpleVerdict::Unknown,
    }
}

fn check_against_oracle(cases: &[(&str, &str)], oracle_cap: usize, dfpn_budget: u64) {
    for &(label, sfen) in cases {
        let board = Board::from_sfen(sfen).unwrap_or_else(|e| panic!("{label}: bad SFEN: {e}"));
        let (oracle, _) = oracle_solve(&board, oracle_cap);
        let dom_on = dfpn_verdict(sfen, true, dfpn_budget);
        let dom_off = dfpn_verdict(sfen, false, dfpn_budget);

        if dom_on != SimpleVerdict::Unknown && dom_off != SimpleVerdict::Unknown {
            assert_eq!(
                dom_on, dom_off,
                "{label} ({sfen}): dominance ON ({dom_on:?}) != OFF ({dom_off:?})"
            );
        }
        match oracle {
            OracleVerdict::Mate(_) => {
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
    check_against_oracle(&cases, 5_000, 30_000);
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
        // Sliding-check uchifuzume where defender can drop interposition or not
        ("slide_pawn_drop", "8k/9/9/9/9/9/9/9/8R b P 1"),
        ("slide_pawn_drop_def_p", "8k/9/9/9/9/9/9/9/8R b Pp 1"),
    ];
    check_against_oracle(&cases, 2_000, 10_000);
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
    ];
    check_against_oracle(&cases, 4_000, 30_000);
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
        ("white_atk_nomate", "9/9/9/9/4K4/9/9/9/9 w g 1"),
        ("white_atk_nomate_def_p", "9/9/9/9/4K4/9/9/9/9 w gP 1"),
        // Cyclic (bare king + rook): GHI stopgap makes df-pn return Unknown, never false Mate
        ("cyclic_rook_bare_king", "9/9/9/9/4k4/9/9/9/4R4 b - 1"),
        ("cyclic_rook_def_p", "9/9/9/9/4k4/9/9/9/4R4 b p 1"),
    ];
    check_against_oracle(&cases, 4_000, 30_000);
}

#[test]
fn dominance_monotonicity_across_hand_lattice() {
    // Whenever attacker hand shrinks and defender hand grows from a
    // disproven position, dominance-enabled df-pn must never turn a
    // NoMate into Mate.
    let boards = [
        "8k/9/9/9/9/9/9/9/9",
        "4k4/9/9/9/9/9/9/9/9",
        "k6r1/9/9/9/9/9/9/6g2/6B1K",
    ];
    let hands = ["b - 1", "b P 1", "b p 1", "b Pp 1", "b G 1", "b Gp 1"];
    for base in boards {
        for h in hands {
            let sfen = format!("{base} {h}");
            let board = Board::from_sfen(&sfen).unwrap();
            let (oracle, _) = oracle_solve(&board, 4_000);
            let dom_on = dfpn_verdict(&sfen, true, 30_000);
            let dom_off = dfpn_verdict(&sfen, false, 30_000);
            if dom_on != SimpleVerdict::Unknown && dom_off != SimpleVerdict::Unknown {
                assert_eq!(dom_on, dom_off, "mismatch on {sfen}");
            }
            if let OracleVerdict::NoMate = oracle {
                assert_ne!(dom_on, SimpleVerdict::Mate, "false mate on {sfen}");
            }
            if let OracleVerdict::Mate(_) = oracle {
                assert_ne!(dom_on, SimpleVerdict::NoMate, "false nomate on {sfen}");
            }
        }
    }
}
