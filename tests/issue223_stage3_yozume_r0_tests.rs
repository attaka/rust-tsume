//! Issue #223 Stage 3 (#222 §3・§5):
//! - Expansion of side-solution (余詰) checking from main-line / nominal-length
//!   to `C(x) / ~_x` across `P_star^A` (including side solutions strictly longer
//!   than the main line).
//! - New default completeness convention `R_0`:
//!   `Unique_{R_0}(x) <=> (N >= 3 && d(x) == 1) || (|C(x)/~_x| == 1)`
//!   with `Extra_{R_0} == true`.
//! - Optional strict convention `R_strict` (`ConventionRuleset::STRICT`):
//!   `Unique_{R_strict}(x) <=> |C(x)/~_x| == 1`.
//! - §5 proof boundary (`ProofBound`: `\underline{n}`, `\overline{n}`, and
//!   strict separation of `Unknown` from proven `NoMate`).

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{
    check_composition, check_composition_with_ruleset, Completeness, Defect, MateStatus,
};
use rust_tsume::convention::{ConventionRuleset, UniquenessPolicy};
use rust_tsume::derive::{derive_sakui, SakuiOutcome as DeriveOutcome};
use rust_tsume::sakui::{evaluate_unbounded_check_candidate, ProofBound, Verdict};

fn mv(usi: &str) -> Move {
    Move::from_usi(usi).expect("valid USI move")
}

#[test]
fn stage3_uniqueness_policy_and_proof_boundary_unit_laws() {
    // #222 §5 Unique_R(x) formula:
    // R_0: (N >= 3 && d(x) == 1) || |C(x)/~_x| == 1
    assert!(UniquenessPolicy::R0.is_unique(1, 1, 1));
    assert!(!UniquenessPolicy::R0.is_unique(1, 1, 2)); // 1-ply final-move yozume is NOT allowed
    assert!(UniquenessPolicy::R0.is_unique(3, 1, 2)); // N >= 3 final-move yozume IS allowed
    assert!(UniquenessPolicy::R0.is_unique(5, 1, 3));
    assert!(!UniquenessPolicy::R0.is_unique(3, 3, 2)); // non-final yozume is NOT allowed
    assert!(UniquenessPolicy::R0.is_unique(3, 3, 1));

    // R_strict: |C(x)/~_x| == 1 at every length
    assert!(UniquenessPolicy::RStrict.is_unique(1, 1, 1));
    assert!(!UniquenessPolicy::RStrict.is_unique(1, 1, 2));
    assert!(!UniquenessPolicy::RStrict.is_unique(3, 1, 2)); // disallowed under R_strict
    assert!(!UniquenessPolicy::RStrict.is_unique(3, 3, 2));
    assert!(UniquenessPolicy::RStrict.is_unique(3, 1, 1));

    // #222 §5 ProofBound laws:
    assert_eq!(ProofBound::exact(5).exact_len(), Some(5));
    assert_eq!(ProofBound::exact(5).in_c_set(), Verdict::Yes);
    assert_eq!(ProofBound::upper_only(5).exact_len(), None);
    assert_eq!(ProofBound::upper_only(5).in_c_set(), Verdict::Yes);
    assert_eq!(ProofBound::lower_only(3).exact_len(), None);
    assert_eq!(ProofBound::lower_only(3).in_c_set(), Verdict::Unknown);
    assert_eq!(ProofBound::proven_no_mate().exact_len(), None);
    assert_eq!(ProofBound::proven_no_mate().in_c_set(), Verdict::No);
    assert_eq!(ProofBound::unknown().exact_len(), None);
    assert_eq!(ProofBound::unknown().in_c_set(), Verdict::Unknown);
}

#[test]
fn stage3_longer_side_solution_is_detected_in_c_set() {
    // 11-ply shortest mate (`9a8b+`) with a strictly longer 19-ply side solution
    // (`9b8a+`) at the root (`depth_from_root == 0`, `remaining_plies == 11`).
    // Under #222 §3, `9b8a+ ∈ C(x_0)` even though `d(x_{9b8a+}) > 11`.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();

    // Direct unbounded C(x) candidate check on `9b8a+`: must prove mate (> 11 plies).
    let b_alt = evaluate_unbounded_check_candidate(&board, mv("9b8a+"), 500_000);
    assert_eq!(b_alt.in_c_set(), Verdict::Yes);
    assert!(
        b_alt.upper.is_some_and(|u| u > 11),
        "9b8a+ must be proven as a strictly longer (> 11 ply) side solution, got {b_alt:?}"
    );

    // End-to-end derive_sakui and check_composition (both R_0 and R_strict):
    // must detect `9b8a+` at depth 0 as a non-final side-solution witness.
    match derive_sakui(&board, 2_000_000, 2_000_000) {
        DeriveOutcome::Derived(d) => {
            assert_eq!(d.line.len(), 11);
            assert_eq!(d.line[0], mv("9a8b+"));
            assert!(
                d.yozume.non_final_witnesses.iter().any(|w| {
                    w.depth_from_root == 0
                        && w.alt_mv == mv("9b8a+")
                        && w.alt_bound.in_c_set() == Verdict::Yes
                        && w.alt_bound.upper.is_some_and(|u| u > 11)
                }),
                "expected root longer side-solution witness 9b8a+, got {:?}",
                d.yozume.non_final_witnesses
            );
            assert!(d.flags.tsumekawari);
        }
        other => panic!("expected Derived, got {other:?}"),
    }

    let r_r0 = check_composition(&board, 2_000_000, 2_000_000);
    assert_eq!(r_r0.mate_status, MateStatus::ProvenMate);
    assert_eq!(r_r0.completeness, Completeness::Incomplete);
    assert!(r_r0.defects.contains(&Defect::SideSolution));

    let r_strict =
        check_composition_with_ruleset(&board, 2_000_000, 2_000_000, &ConventionRuleset::STRICT);
    assert_eq!(r_strict.completeness, Completeness::Incomplete);
    assert!(r_strict.defects.contains(&Defect::SideSolution));
}

#[test]
fn stage3_three_ply_final_move_yozume_allowed_under_r0_and_rejected_under_r_strict() {
    // Synthetic 3-ply mate with UNIQUE ply 1 (`4d4c` discovered check from `5e`
    // Bishop), UNIQUE ply 2 (`1a1b`), and MULTIPLE non-`~_x` 1-ply mates at
    // ply 3 (`d(x) == 1`, e.g., `2c2b`, `2d1c`, `5e2b+`), all with empty hand:
    // - Under new default `R_0` (`ConventionRuleset::DEFAULT`): complete
    //   (`CompleteWithNotes`, zero defects), while recording `final_move_yozume = true`
    //   as a detection fact.
    // - Under `R_strict` (`ConventionRuleset::STRICT`): `Incomplete` with
    //   `Defect::SideSolution`.
    let board = Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();

    match derive_sakui(&board, 100_000, 2_000_000) {
        DeriveOutcome::Derived(d) => {
            assert_eq!(d.line.len(), 3, "expected 3-ply mate, got {:?}", d.line);
            assert_eq!(d.line[0], mv("5e5d"));
            assert_eq!(d.line[1], mv("1a1b"));
            assert!(d.yozume.p_star_complete);
            assert!(
                d.yozume.non_final_witnesses.is_empty(),
                "must have no non-final side solution, got {:?}",
                d.yozume.non_final_witnesses
            );
            assert!(
                !d.yozume.final_move_witnesses.is_empty(),
                "must detect final-move yozume at ply 3"
            );
            assert!(
                !d.flags.tsumekawari,
                "R_0 allows final-move yozume for N >= 3"
            );
            assert!(
                d.flags.final_move_yozume,
                "final-move yozume must be recorded as a detection fact"
            );
            assert!(!d.flags.yozume_undetermined);
            assert!(!d.flags.surplus);
            assert!(d.unique);
        }
        other => panic!("expected Derived, got {other:?}"),
    }

    // Default R_0: complete (no SideSolution defect), detection fact preserved.
    let r_r0 = check_composition(&board, 100_000, 2_000_000);
    assert_eq!(r_r0.mate_status, MateStatus::ProvenMate);
    assert_eq!(r_r0.ruleset.uniqueness, UniquenessPolicy::R0);
    assert_eq!(r_r0.completeness, Completeness::CompleteWithNotes);
    assert!(
        r_r0.defects.is_empty(),
        "R_0 must not classify N>=3 final-move yozume as defect, got {:?}",
        r_r0.defects
    );
    assert!(r_r0.final_move_yozume);
    assert!(!r_r0.unverified.yozume_undetermined);

    // Optional R_strict: Incomplete with Defect::SideSolution.
    let r_strict =
        check_composition_with_ruleset(&board, 100_000, 2_000_000, &ConventionRuleset::STRICT);
    assert_eq!(r_strict.mate_status, MateStatus::ProvenMate);
    assert_eq!(r_strict.ruleset.uniqueness, UniquenessPolicy::RStrict);
    assert_eq!(r_strict.completeness, Completeness::Incomplete);
    assert!(r_strict.defects.contains(&Defect::SideSolution));
    assert!(r_strict.final_move_yozume);
}

#[test]
fn stage3_one_ply_yozume_is_rejected_even_under_r0() {
    // 1-ply mate (`N == 1`, `d(x) == 1`) with two non-`~_x` mating moves
    // (`G*1b` and `G*2b`, both leaving empty hand):
    // Under #222 §5 `R_0`, `N >= 3` is false, so final-move yozume IS a defect!
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b G 1").unwrap();

    let r_r0 = check_composition(&board, 100_000, 2_000_000);
    assert_eq!(r_r0.mate_status, MateStatus::ProvenMate);
    assert_eq!(r_r0.solution.as_ref().unwrap().nominal_len, 1);
    assert_eq!(r_r0.completeness, Completeness::Incomplete);
    assert_eq!(r_r0.defects, vec![Defect::SideSolution]);
    assert!(r_r0.final_move_yozume);

    let r_strict =
        check_composition_with_ruleset(&board, 100_000, 2_000_000, &ConventionRuleset::STRICT);
    assert_eq!(r_strict.completeness, Completeness::Incomplete);
    assert_eq!(r_strict.defects, vec![Defect::SideSolution]);
}

#[test]
fn stage3_starved_budget_marks_yozume_undetermined_without_false_proof() {
    // Under #222 §5 proof boundary, a budget-starved check must never treat
    // unexamined candidates as proven non-mate (`V(x) = \infty`).
    let board = Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let r = check_composition(&board, 100_000, 0);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    assert!(
        r.unverified.yozume_undetermined,
        "alt_budget=0 must mark yozume_undetermined=true"
    );
}
