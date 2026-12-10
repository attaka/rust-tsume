//! Issue #233 Stage 1 regression tests: separation of proven strict forced-mate
//! upper bound (`bound` / `proven_bound_strict`), strict-model representative
//! line (`strict_line`), and composition-convention candidate (`line` /
//! `candidate_status`) without changing existing verdicts or completeness.

use rust_tsume::board::Board;
use rust_tsume::check::{check_composition, CandidateStatus, CandidateStatusReason, MateStatus};
use rust_tsume::derive::{derive_sakui, SakuiOutcome};
use rust_tsume::mudaai;

#[test]
fn z076_separates_strict_representative_line_and_not_certified_shortened_candidate() {
    // Public position (Kanju No.76 from tests/mudaai_tests.rs & tests/check_tests.rs):
    // strict-model representative line has 9 plies (with 3 futile interposition
    // pairs; reconstructed from `exact_memo` when refined or from the covering
    // `ProofDag` on fallback), while `mudaai::filter_pv` shortens it post-hoc
    // to 3 plies. `bound == 9` (`vp.upper_bound.min(value.plies)`) is proven
    // separately from the post-hoc shortened candidate.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();

    let d = match derive_sakui(&board, 2_000_000, 2_000_000) {
        SakuiOutcome::Derived(d) => d,
        other => panic!("expected Derived, got {other:?}"),
    };

    // (a) `strict_line` preserves the pre-shortening strict-model
    // representative PV (9 plies) and filtering it reproduces `line`
    // (3 plies, 3 dropped pairs).
    assert_eq!(d.strict_line.len(), 9, "strict_line must precede filter_pv");
    assert_eq!(
        d.line.len(),
        3,
        "operational shortened candidate is 3 plies"
    );
    let (re_filtered, dropped) = mudaai::filter_pv(&board, &d.strict_line);
    assert_eq!(re_filtered, d.line);
    assert_eq!(dropped, 3);

    // (b) `candidate_status` is NotCertified and matches `value_refined` / `dropped`.
    let expected_reason = if d.value_refined {
        CandidateStatusReason::PostHocShortenedOnly
    } else {
        CandidateStatusReason::RefinementIncompleteAndPostHocShortened
    };
    assert_eq!(
        d.candidate_status,
        CandidateStatus::NotCertified(expected_reason)
    );
    assert!(!d.candidate_status.is_certified());

    // (c) Proven strict forced-mate upper bound is preserved independently of
    // the shortened candidate and distinct from the single representative PV.
    assert_eq!(d.bound, 9);

    let r = check_composition(&board, 2_000_000, 2_000_000);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    assert_eq!(r.candidate_status, Some(d.candidate_status));
    let sol = r.solution.expect("z076 must solve");
    assert_eq!(sol.strict_line, d.strict_line);
    assert_eq!(sol.line, d.line);
    assert_eq!(sol.nominal_len, 3);
    assert!(!sol.nominal_certified);
    assert_eq!(sol.proven_bound_strict, 9);
    assert_eq!(sol.candidate_status, d.candidate_status);
}

#[test]
fn synthetic_mudaai_position_distinguishes_refined_and_unrefined_not_certified_reasons() {
    // Synthetic 3-ply position (futile pawn interposition + capture) whose
    // strict-model representative line (from `exact_memo` when refined, or
    // covering `ProofDag` fallback when unrefined) has 3 plies and is
    // post-hoc shortened by `filter_pv` to 1 ply (`4c4a`).
    let board = Board::from_sfen("8k/7pl/5R3/9/9/9/9/9/K8 b p 1").unwrap();

    // 1. With budget: `value_refined == true` and `dropped > 0` -> PostHocShortenedOnly.
    let refined = match derive_sakui(&board, 100_000, 2_000_000) {
        SakuiOutcome::Derived(d) => d,
        other => panic!("expected Derived, got {other:?}"),
    };
    assert!(
        refined.value_refined,
        "tiny position must refine within budget"
    );
    assert_eq!(refined.strict_line.len(), 3, "strict_line before filter_pv");
    assert_eq!(refined.line.len(), 1, "post-hoc shortened candidate");
    assert_eq!(refined.bound, 3, "strict bound preserved");
    assert_eq!(
        refined.candidate_status,
        CandidateStatus::NotCertified(CandidateStatusReason::PostHocShortenedOnly)
    );
    assert!(!refined.candidate_status.is_certified());

    let r_refined = check_composition(&board, 100_000, 2_000_000);
    assert_eq!(r_refined.mate_status, MateStatus::ProvenMate);
    assert_eq!(r_refined.candidate_status, Some(refined.candidate_status));
    let sol_refined = r_refined.solution.expect("must solve");
    assert_eq!(sol_refined.strict_line, refined.strict_line);
    assert_eq!(sol_refined.line, refined.line);
    assert_eq!(sol_refined.nominal_len, 1);
    assert_eq!(sol_refined.proven_bound_strict, 3);
    assert!(!sol_refined.nominal_certified);
    assert_eq!(sol_refined.candidate_status, refined.candidate_status);

    // 2. With zero alt_budget: `value_refined == false` and `dropped > 0` ->
    //    RefinementIncompleteAndPostHocShortened.
    let unrefined = match derive_sakui(&board, 100_000, 0) {
        SakuiOutcome::Derived(d) => d,
        other => panic!("expected Derived, got {other:?}"),
    };
    assert!(!unrefined.value_refined);
    assert_eq!(unrefined.strict_line.len(), 3);
    assert_eq!(unrefined.line.len(), 1);
    assert_eq!(unrefined.bound, 3);
    assert_eq!(
        unrefined.candidate_status,
        CandidateStatus::NotCertified(
            CandidateStatusReason::RefinementIncompleteAndPostHocShortened
        )
    );
}

#[test]
fn non_mudaai_position_distinguishes_convention_not_performed_and_refinement_incomplete() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();

    // Refined without dropped pairs -> ConventionComparisonNotPerformed.
    let d_refined = match derive_sakui(&board, 100_000, 2_000_000) {
        SakuiOutcome::Derived(d) => d,
        other => panic!("expected Derived, got {other:?}"),
    };
    assert!(d_refined.value_refined);
    assert_eq!(d_refined.strict_line, d_refined.line);
    assert_eq!(d_refined.strict_line.len(), 1);
    assert_eq!(d_refined.bound, 1);
    assert_eq!(
        d_refined.candidate_status,
        CandidateStatus::NotCertified(CandidateStatusReason::ConventionComparisonNotPerformed)
    );

    // Unrefined without dropped pairs -> RefinementIncomplete.
    let d_unrefined = match derive_sakui(&board, 100_000, 0) {
        SakuiOutcome::Derived(d) => d,
        other => panic!("expected Derived, got {other:?}"),
    };
    assert!(!d_unrefined.value_refined);
    assert_eq!(d_unrefined.strict_line, d_unrefined.line);
    assert_eq!(d_unrefined.strict_line.len(), 1);
    assert_eq!(d_unrefined.bound, 1);
    assert_eq!(
        d_unrefined.candidate_status,
        CandidateStatus::NotCertified(CandidateStatusReason::RefinementIncomplete)
    );
}

#[test]
fn nomate_and_unknown_leave_candidate_status_none() {
    let nomate_board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    let r_nomate = check_composition(&nomate_board, 100_000, 2_000_000);
    assert_eq!(r_nomate.mate_status, MateStatus::NoMate);
    assert!(r_nomate.solution.is_none());
    assert_eq!(r_nomate.candidate_status, None);

    let unknown_board =
        Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let r_unknown = check_composition(&unknown_board, 1, 2_000_000);
    assert_eq!(r_unknown.mate_status, MateStatus::Unknown);
    assert!(r_unknown.solution.is_none());
    assert_eq!(r_unknown.candidate_status, None);
}
