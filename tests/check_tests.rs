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
    assert_eq!(sol.nominal_len, Some(1));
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
    use rust_tsume::check::check_composition_with_ruleset;
    use rust_tsume::convention::ConventionRuleset;

    // z076: nominal 3 (mudaai-filtered), strict bound 9 (REQ-003: report both
    // separately). It has a proven *equal-length* defender variation (`変同`):
    // - Under #222 §5 default `R_0` (`Extra_{R_0} == true`), `変同` is reported
    //   as a detection fact (`non_limited_defence == true`) rather than a defect.
    // - Under the individual ruleset `STRICT_DEFENDER` (`NonLimitedDefencePolicy::Defect`),
    //   it is classified as `Defect::NonLimitedDefence` (`Completeness::Incomplete`).
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let r = check_composition(&board, 2_000_000, 2_000_000);
    let sol = r.solution.expect("z076 must solve");
    assert_eq!(sol.nominal_len, Some(3), "nominal length");
    assert_eq!(sol.line.len(), 3);
    assert_eq!(sol.proven_bound_strict, 9, "strict bound");
    assert!(
        sol.proven_bound_strict > sol.nominal_len.unwrap(),
        "strict > nominal"
    );
    assert!(
        r.non_limited_defence,
        "equal-length defender variation must be reported as a detection fact"
    );
    assert!(
        !r.defects.contains(&Defect::NonLimitedDefence),
        "default R_0 (Extra_R0 == true) must not classify 変同 as a defect"
    );

    let r_strict_def = check_composition_with_ruleset(
        &board,
        2_000_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(r_strict_def.completeness, Completeness::Incomplete);
    assert!(r_strict_def.defects.contains(&Defect::NonLimitedDefence));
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
    assert_eq!(sol.nominal_len, Some(7), "nominal length");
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

#[test]
fn req001_eleven_ply_solution_and_longer_side_solution_reported_separately() {
    use rust_tsume::board::Move;
    use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
    use rust_tsume::movegen::evasion_moves;

    // 12-piece zero-hand single-king corridor position:
    // - `9a8b+`: shortest forced mate in 11 plies (nominal = strict = 11).
    // - `9b8a+`: alternative first-move side solution (余詰) in 19 plies.
    // REQ-001: solve result (11-ply mate) and completeness incompleteness
    // (`Defect::SideSolution`) must be reported separately.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let r = check_composition(&board, 2_000_000, 2_000_000);
    let sol = r.solution.expect("11-ply mate must still be solved");
    assert_eq!(
        sol.nominal_len,
        Some(11),
        "intended shortest mate is 11 plies"
    );
    assert_eq!(sol.proven_bound_strict, 11);
    assert_eq!(sol.line.len(), 11);
    assert_eq!(sol.line[0], Move::from_usi("9a8b+").unwrap());
    assert_eq!(r.completeness, Completeness::Incomplete);
    // Under #222 §2 `(n, r)` aggregation, at ply 7 `6b6c` captures a pawn and
    // still mates in 11 plies (`(11, 0)`), strictly dominating `6b5b`
    // (`(11, 1)`), so `SurplusHand` (and `NonLimitedDefence`) surface
    // alongside the 19-ply `SideSolution`.
    assert!(r.defects.contains(&Defect::SideSolution));
    assert!(r.defects.contains(&Defect::SurplusHand));

    // Independently verify that the side-solution first move `9b8a+` forces
    // a strictly longer (19-ply) mate across all legal evasions.
    let alt_mv = Move::from_usi("9b8a+").unwrap();
    let alt_child = board.apply(alt_mv);
    let (mut evasions, inter) = evasion_moves(&alt_child);
    evasions.extend(inter);
    assert!(!evasions.is_empty());
    let mut worst_alt_plies = 0usize;
    for ev in evasions {
        let next = alt_child.apply(ev);
        let mut solver = DfpnSolver::new(1_000_000);
        match solver.solve(&next) {
            DfpnResult::Mate {
                pv_minimal: true, ..
            } => {
                let ub = solver
                    .last_proven_upper_bound()
                    .expect("known strict bound");
                worst_alt_plies = worst_alt_plies.max(2 + ub);
            }
            other => panic!("expected minimal mate after 9b8a+ {ev:?}, got {other:?}"),
        }
    }
    assert_eq!(
        worst_alt_plies, 19,
        "alternative first move 9b8a+ must force a 19-ply side solution"
    );
}

// Completeness classification priority (supervisor decision 2026-12-13):
// Incomplete (proven defect) > Unknown (required item undetermined) >
// CompleteWithNotes (all determined, allowed notes) / Complete (all
// determined, no notes). "No defect detected" must never be reported as
// proven defect-freeness.
#[test]
fn completeness_classification_priority_table() {
    use rust_tsume::check::classify_completeness_with_notes;

    let defect = [Defect::SideSolution];
    // 欠陥あり + 未確定あり -> Incomplete (defect wins over undetermined),
    // with or without notes.
    for notes in [false, true] {
        assert_eq!(
            classify_completeness_with_notes(&defect, true, true, true, notes),
            Completeness::Incomplete
        );
        assert_eq!(
            classify_completeness_with_notes(&defect, false, false, false, notes),
            Completeness::Incomplete
        );
    }
    // 欠陥なし + 未確定あり -> Unknown, whichever required item is
    // undetermined and whether or not allowed notes are present.
    for (yozume, surplus, extra) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, true, true),
    ] {
        for notes in [false, true] {
            assert_eq!(
                classify_completeness_with_notes(&[], yozume, surplus, extra, notes),
                Completeness::Unknown,
                "undetermined ({yozume}, {surplus}, {extra}) notes={notes} must be Unknown"
            );
        }
    }
    // 欠陥なし + 未確定なし + 注記あり -> CompleteWithNotes.
    assert_eq!(
        classify_completeness_with_notes(&[], false, false, false, true),
        Completeness::CompleteWithNotes
    );
    // 欠陥なし + 未確定なし + 注記なし -> Complete.
    assert_eq!(
        classify_completeness_with_notes(&[], false, false, false, false),
        Completeness::Complete
    );
}
