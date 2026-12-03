//! Check-layer regression tests (Issue #128: PR #100 rework).
//!
//! These pin the completeness classification contract: the solve result and
//! the completeness assessment are reported separately (REQ-001), and
//! detection facts (variations) are separated from defect evaluation
//! (REQ-005). The slow `z147` / `z027` cases are `#[ignore]`d and run in
//! release.

use rust_tsume::board::Board;
use rust_tsume::check::{check_composition, Completeness, Defect};

#[test]
fn unique_mate_is_solved_without_defect() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let r = check_composition(&board, 100_000, 2_000_000);
    let sol = r.solution.expect("mate must be solved");
    assert_eq!(sol.line.len(), 1, "mate in one");
    assert_eq!(sol.nominal_len, 1);
    assert!(!sol.nominal_certified, "nominal length is not certified");
    assert!(sol.proven_bound_strict >= 1);
    // No defect proven, but the alternative check is bounded, so we can only
    // claim CompleteWithNotes, never Complete (REQ-005: Complete requires
    // full-domain verification to finish).
    assert_eq!(r.completeness, Completeness::CompleteWithNotes);
    assert!(r.defects.is_empty());
    assert!(!r.unverified.defender_uniqueness_undetermined);
}

#[test]
fn side_solution_is_reported_as_incomplete_but_still_solved() {
    // G*1b and G*2b both mate: a proven 余詰.
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let r = check_composition(&board, 100_000, 2_000_000);
    // REQ-001: the solve result is still reported, separately from the
    // completeness assessment.
    assert!(r.solution.is_some(), "solve result must be reported");
    assert_eq!(r.completeness, Completeness::Incomplete);
    assert!(r.defects.contains(&Defect::SideSolution));
}

#[test]
fn surplus_hand_is_reported_as_incomplete() {
    // G*5b mates but one gold remains in hand -> 駒余り.
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let r = check_composition(&board, 100_000, 2_000_000);
    assert!(r.solution.is_some());
    assert_eq!(r.completeness, Completeness::Incomplete);
    assert!(r.defects.contains(&Defect::SurplusHand));
}

#[test]
fn no_mate_is_unknown_completeness() {
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    let r = check_composition(&board, 100_000, 2_000_000);
    assert_eq!(r.completeness, Completeness::Unknown);
    assert!(r.solution.is_none());
}

#[test]
fn starved_alt_budget_surfaces_undetermined_uniqueness() {
    // A starved equal-length check must not look defect-free: the solve
    // result survives, but the undetermined uniqueness is reported. z076 has
    // a defender ply, so a zero analysis budget leaves it unmeasured.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let r = check_composition(&board, 2_000_000, 0);
    assert!(r.solution.is_some(), "solve result must survive");
    assert!(
        r.unverified.defender_uniqueness_undetermined,
        "starved uniqueness check must be visible: {:?}",
        r.unverified
    );
}

#[test]
fn z076_reports_nominal_strict_and_equal_length_variation() {
    // z076: nominal 3 (mudaai-filtered), strict bound 9 (REQ-003: report both
    // separately). It has a proven *equal-length* defender variation, so it is
    // a genuine NonLimitedDefence (the positive case for the Issue #128 fix).
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let r = check_composition(&board, 2_000_000, 2_000_000);
    let sol = r.solution.expect("z076 must solve");
    assert_eq!(sol.nominal_len, 3, "nominal length");
    assert_eq!(sol.line.len(), 3);
    assert_eq!(sol.proven_bound_strict, 9, "strict bound");
    assert!(
        sol.proven_bound_strict > sol.nominal_len,
        "strict > nominal"
    );
    assert_eq!(r.completeness, Completeness::Incomplete);
    assert!(r.defects.contains(&Defect::NonLimitedDefence));
}

// z147 has defender *short* variations (some alternative defence mates sooner)
// and no *proven* equal-length variation; the equal-length check is
// budget-undetermined. The old `flags.variations -> Defect` mapping
// misclassified it as NonLimitedDefence. Release-only: ~12 s solve.
#[test]
#[ignore]
fn z147_short_variation_is_not_a_defect() {
    let board = Board::from_sfen("9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1").unwrap();
    let r = check_composition(&board, 3_000_000, 2_000_000);
    let sol = r.solution.expect("z147 must solve");
    assert_eq!(sol.nominal_len, 7, "nominal length");
    assert_eq!(sol.proven_bound_strict, 29, "strict bound");
    // Short variations are a detection fact, not a defect.
    assert!(r.variations, "short variations must be reported as a fact");
    assert!(
        r.unverified.defender_uniqueness_undetermined,
        "z147's equal-length check is budget-undetermined"
    );
    assert!(
        !r.defects.contains(&Defect::NonLimitedDefence),
        "short variations must not be classified as NonLimitedDefence"
    );
    assert_eq!(r.completeness, Completeness::CompleteWithNotes);
}

// z027 exhibits `report.holds == false` on current main (a real defect is
// proven there), so the unverified-range record must be visible in the result.
// Release-only.
#[test]
#[ignore]
fn z027_unverified_holds_is_visible() {
    let board =
        Board::from_sfen("3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1").unwrap();
    let r = check_composition(&board, 2_000_000, 2_000_000);
    assert!(r.solution.is_some(), "z027 must solve");
    assert_eq!(r.completeness, Completeness::Incomplete);
    assert_eq!(
        r.unverified.report_holds,
        Some(false),
        "z027's report.holds == false must be visible in the result"
    );
}
