//! Issue #223 Stage 2 (#219 / #222 §3): Same-solution equivalence `~_x`
//! under default convention `R_0`.
//!
//! Under `R_0`, two legal checking moves `m1, m2 ∈ L_0(x)` are equivalent iff:
//! 1. `m1 == m2`, OR
//! 2. Final-move promote/unpromote pair: same board piece (`from` matches),
//!    same destination (`to` matches), `m1.promote != m2.promote`, both legal,
//!    both reach strict checkmate `M` in 1 move, and attacker hand matches.

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{check_composition, Completeness, Defect, MateStatus};
use rust_tsume::derive::{derive_sakui, SakuiOutcome as DeriveOutcome};
use rust_tsume::movegen::{checking_moves, is_mated};
use rust_tsume::sakui::{
    analyze_line, derive_root_mating_moves, same_solution_r0, verify_sakui, SakuiOutcome, Verdict,
};

fn mv(usi: &str) -> Move {
    Move::from_usi(usi).expect("valid USI move")
}

#[test]
fn t18_issue219_final_promote_unpromote_pair_is_same_solution_under_r0() {
    let board = Board::from_sfen("6Bpk/9/5R3/9/9/9/9/9/9 b - 1").unwrap();
    let unprom = mv("4c1c");
    let prom = mv("4c1c+");

    // Legal move enumeration and strict 1-ply mate detection remain unchanged.
    let checks = checking_moves(&board);
    assert!(checks.contains(&unprom));
    assert!(checks.contains(&prom));
    assert!(is_mated(&board.apply(unprom)));
    assert!(is_mated(&board.apply(prom)));
    let root = derive_root_mating_moves(&board, 1, 20_000);
    assert!(root.mates.contains(&unprom));
    assert!(root.mates.contains(&prom));

    // Equivalence relation properties on T18.
    assert!(same_solution_r0(&board, unprom, unprom));
    assert!(same_solution_r0(&board, prom, prom));
    assert!(same_solution_r0(&board, unprom, prom));
    assert!(same_solution_r0(&board, prom, unprom));

    // verify_sakui treats both members of the pair as Complete (no counterexample).
    for line in [vec![unprom], vec![prom]] {
        let report = verify_sakui(&board, &line);
        assert!(report.line_valid);
        assert_eq!(report.outcome, SakuiOutcome::Complete);
        assert!(report.holds);
        assert_eq!(report.counterexample, None);
        assert_eq!(report.attackers[0].mating_alternatives, 0);

        let analysis = analyze_line(&board, &line, 20_000);
        assert!(analysis.line_valid);
        assert!(
            analysis.plies[0]
                .alternatives
                .iter()
                .all(|a| a.verdict != Verdict::Yes),
            "R0-equivalent twin must not appear as a mating alternative"
        );
    }

    // derive_sakui and check_composition do not flag SideSolution or Incomplete.
    match derive_sakui(&board, 20_000, 2_000_000) {
        DeriveOutcome::Derived(d) => {
            assert!(d.unique);
            assert!(!d.flags.tsumekawari);
            assert!(!d.flags.surplus);
            assert!(!d.flags.surplus_undetermined);
            assert!(d.report.holds);
        }
        other => panic!("expected Derived, got {other:?}"),
    }

    let r = check_composition(&board, 20_000, 2_000_000);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    let sol = r.solution.expect("proven mate solution");
    assert_eq!(sol.nominal_len, Some(1));
    assert_eq!(sol.proven_bound_strict, 1);
    assert_eq!(r.completeness, Completeness::CompleteWithNotes);
    assert!(!r.defects.contains(&Defect::SideSolution));
    assert!(r.defects.is_empty());
}

#[test]
fn non_final_promote_unpromote_pair_is_not_same_solution() {
    // 3-ply mate where ply 1 has both 4c1c and 4c1c+ forcing mate in 3 plies
    // (4c1c / 4c1c+, 2b1c, G*2b). Neither reaches M in 1 move, so under #222 §3
    // R_0 they are NOT equivalent and must remain Defect::SideSolution.
    let board = Board::from_sfen("6GSk/7g1/5R3/9/7L1/9/9/9/9 b G 1").unwrap();
    let unprom = mv("4c1c");
    let prom = mv("4c1c+");

    let checks = checking_moves(&board);
    assert!(checks.contains(&unprom));
    assert!(checks.contains(&prom));
    assert!(!is_mated(&board.apply(unprom)));
    assert!(!is_mated(&board.apply(prom)));

    assert!(!same_solution_r0(&board, unprom, prom));
    assert!(!same_solution_r0(&board, prom, unprom));

    let line = vec![unprom, mv("2b1c"), mv("G*2b")];
    let report = verify_sakui(&board, &line);
    assert_eq!(report.outcome, SakuiOutcome::Incomplete);
    assert!(!report.holds);
    assert!(report.attackers[0].mating_alternatives >= 1);

    let analysis = analyze_line(&board, &line, 50_000);
    assert!(
        analysis.plies[0]
            .alternatives
            .iter()
            .any(|a| a.mv == prom && a.verdict == Verdict::Yes),
        "non-final promote twin 4c1c+ must remain a mating alternative"
    );

    let r = check_composition(&board, 50_000, 2_000_000);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    let sol = r.solution.expect("proven 3-ply mate");
    assert_eq!(sol.nominal_len, Some(3));
    assert_eq!(r.completeness, Completeness::Incomplete);
    assert!(r.defects.contains(&Defect::SideSolution));
}

#[test]
fn contrast_different_move_or_piece_or_non_mate_are_never_same_solution() {
    // 1. Different destination square (T09: 2c2a+ vs 2c1c+, also different hand):
    //    NOT equivalent -> SideSolution remains detected.
    let t09 = Board::from_sfen("6Gpk/9/7R1/9/9/9/9/9/9 b - 1").unwrap();
    assert!(!same_solution_r0(&t09, mv("2c2a+"), mv("2c1c+")));
    let r_t09 = check_composition(&t09, 20_000, 2_000_000);
    assert_eq!(r_t09.completeness, Completeness::Incomplete);
    assert!(r_t09.defects.contains(&Defect::SideSolution));

    // 2. Different drop destinations (G*1b vs G*2b): NOT equivalent -> SideSolution.
    let drops = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    assert!(!same_solution_r0(&drops, mv("G*1b"), mv("G*2b")));
    let r_drops = check_composition(&drops, 20_000, 2_000_000);
    assert_eq!(r_drops.completeness, Completeness::Incomplete);
    assert!(r_drops.defects.contains(&Defect::SideSolution));

    // 3. Different board pieces moving to the same square (2c1b vs 1c1b? Use
    //    two golds on 2c and 1c, or gold on 2c + rook on 1i, dropping vs moving):
    //    8k/9/7G1/9/9/9/9/9/K7R b G 1 -> 2c1b (board move) vs G*1b (drop).
    let board_vs_drop = Board::from_sfen("8k/9/7G1/9/9/9/9/9/K7R b G 1").unwrap();
    assert!(is_mated(&board_vs_drop.apply(mv("2c1b"))));
    assert!(is_mated(&board_vs_drop.apply(mv("G*1b"))));
    assert!(!same_solution_r0(&board_vs_drop, mv("2c1b"), mv("G*1b")));
    let r_bvd = check_composition(&board_vs_drop, 20_000, 2_000_000);
    assert_eq!(r_bvd.completeness, Completeness::Incomplete);
    assert!(r_bvd.defects.contains(&Defect::SideSolution));

    // 4. Only one of the promote/unpromote pair reaches M in 1 move:
    //    7pk/9/5R3/9/9/9/9/9/9 b - 1 -> 4c1c+ mates in 1, 4c1c allows 1a2b.
    let one_mates = Board::from_sfen("7pk/9/5R3/9/9/9/9/9/9 b - 1").unwrap();
    assert!(is_mated(&one_mates.apply(mv("4c1c+"))));
    assert!(!is_mated(&one_mates.apply(mv("4c1c"))));
    assert!(!same_solution_r0(&one_mates, mv("4c1c+"), mv("4c1c")));

    // 5. Only one of the pair is legal (unpromoted lance to rank 1 is illegal):
    //    8k/9/7PL/9/9/9/9/9/4K4 b - 1 -> 1c1a+ is legal? Use 1b -> 1a? Even simpler:
    //    8k/8P/7G1/9/9/9/9/9/4K4 b - 1 -> 1b1a+ is legal, 1b1a is illegal.
    let one_legal = Board::from_sfen("8k/7P1/7G1/9/9/9/9/9/4K4 b - 1").unwrap();
    let checks = checking_moves(&one_legal);
    assert!(checks.contains(&mv("2b2a+")));
    assert!(!checks.contains(&mv("2b2a")));
    assert!(!same_solution_r0(&one_legal, mv("2b2a+"), mv("2b2a")));
}
