use rust_tsume::board::Board;
use rust_tsume::check::{check_composition, Completeness, Defect};

#[test]
fn unique_mate_is_solved_without_defect() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let r = check_composition(&board, 100_000, 2_000_000);
    let sol = r.solution.expect("mate must be solved");
    assert_eq!(sol.line.len(), 1, "mate in one");
    assert!(sol.bound >= 1);
    // No defect proven, but the alternative check is bounded, so we can only
    // claim CompleteWithNotes, never Complete (REQ-005: Complete requires
    // full-domain verification to finish).
    assert_eq!(r.completeness, Completeness::CompleteWithNotes);
    assert!(r.defects.is_empty());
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
