//! Issue #223 Stage 3 (#222 §3・§5) & PR #229 Codex review P1/P2 regressions:
//! - Expansion of side-solution (余詰) checking from main-line / nominal-length
//!   to `C(x) / ~_x` across `P_star^A` (including side solutions strictly longer
//!   than the main line and off-main-line optimal defender branches).
//! - New default completeness convention `R_0`:
//!   `Unique_{R_0}(x) <=> (N >= 3 && d(x) == 1) || (|C(x)/~_x| == 1)`
//!   with `Extra_{R_0} == true` (defender equal-length variations / same-length
//!   surplus hand are detection facts, not defects under `R_0`).
//! - Optional strict convention `R_strict` (`ConventionRuleset::STRICT`):
//!   `Unique_{R_strict}(x) <=> |C(x)/~_x| == 1`.
//! - Individual defender-strict convention (`ConventionRuleset::STRICT_DEFENDER`).
//! - §5 proof boundary (`ProofBound`: `\underline{n}`, `\overline{n}`, strict
//!   separation of `Unknown` from proven `NoMate`, fallback provisional witnesses
//!   never promoting to `Defect::SideSolution`, and ruleset-aware
//!   `Completeness::Unknown` when required uniqueness is undetermined).

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{
    check_composition, check_composition_with_ruleset, classify_check_outcome,
    classify_completeness, classify_completeness_with_extra, classify_defects_with_ruleset,
    extra_conditions_undetermined, Completeness, Defect, MateStatus,
};
use rust_tsume::convention::{
    ConventionRuleset, NonLimitedDefencePolicy, SameLengthSurplusPolicy, UniquenessPolicy,
};
use rust_tsume::derive::{derive_sakui, SakuiFlags, SakuiOutcome as DeriveOutcome, YozumeReport};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::movegen::evasion_moves;
use rust_tsume::sakui::{
    evaluate_unbounded_check_candidate, BasicEqualLengthDetection, DefenderUniqueness, ProofBound,
    Verdict,
};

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
    let alt = mv("9b8a+");

    // P2-1: Independently certify that `9b8a+` has NO mate within 11 plies
    // (exact minimal length across all legal evasions is 19 > 11, proving
    // `\underline{n}(x_{9b8a+}) = \overline{n}(x_{9b8a+}) = 19 > 11`).
    let alt_child = board.apply(alt);
    let (mut evasions, inter) = evasion_moves(&alt_child);
    evasions.extend(inter);
    assert!(!evasions.is_empty());
    let mut certified_min_len = 0usize;
    for ev in evasions {
        let next = alt_child.apply(ev);
        let mut solver = DfpnSolver::new(1_000_000);
        match solver.solve(&next) {
            DfpnResult::Mate {
                pv_minimal: true, ..
            } => {
                let exact = solver
                    .last_proven_upper_bound()
                    .expect("certified minimal bound");
                certified_min_len = certified_min_len.max(2 + exact);
            }
            other => panic!("expected certified minimal mate after 9b8a+ {ev:?}, got {other:?}"),
        }
    }
    assert_eq!(
        certified_min_len, 19,
        "9b8a+ must be independently certified as an exact 19-ply (> 11) mate"
    );

    // Direct unbounded C(x) candidate check on `9b8a+`: must prove mate (> 11 plies).
    let b_alt = evaluate_unbounded_check_candidate(&board, alt, 500_000);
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
                        && w.alt_mv == alt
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
    // Synthetic 3-ply mate with UNIQUE ply 1 (`5e5d` discovered check from `6f`
    // Bishop), UNIQUE ply 2 (`1a1b`), and MULTIPLE non-`~_x` 1-ply mates at
    // ply 3 (`d(x) == 1`, e.g., `2d1c` and `6f2b+`), all with empty hand:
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
    assert_eq!(r_r0.solution.as_ref().unwrap().nominal_len, Some(1));
    assert_eq!(r_r0.completeness, Completeness::Incomplete);
    assert_eq!(r_r0.defects, vec![Defect::SideSolution]);
    assert!(r_r0.final_move_yozume);

    let r_strict =
        check_composition_with_ruleset(&board, 100_000, 2_000_000, &ConventionRuleset::STRICT);
    assert_eq!(r_strict.completeness, Completeness::Incomplete);
    assert_eq!(r_strict.defects, vec![Defect::SideSolution]);
}

#[test]
fn stage3_p1_1_fallback_line_alternatives_stay_provisional_not_defect() {
    // PR #229 P1-1 regression: when `(n, r)` refinement fails (`alt_budget = 1`),
    // `derive_sakui` falls back to `fallback_line_attacker_states` (`proven_in_p_star = false`).
    // Any alternative detected on that fallback line must be recorded ONLY in
    // `yozume.provisional_witnesses`, NEVER promoted to `Defect::SideSolution`,
    // and `check_composition` must return `Completeness::Unknown`.
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b G 1").unwrap();

    match derive_sakui(&board, 100_000, 1) {
        DeriveOutcome::Derived(d) => {
            assert!(!d.value_refined, "alt_budget=1 must trigger fallback");
            assert!(!d.yozume.p_star_complete);
            assert!(
                !d.yozume.provisional_witnesses.is_empty(),
                "fallback detection must be preserved as provisional_witnesses"
            );
            assert!(
                d.yozume.non_final_witnesses.is_empty() && d.yozume.final_move_witnesses.is_empty(),
                "unproven fallback line must never populate proven witness lists"
            );
            assert!(!d.flags.tsumekawari);
            assert!(!d.flags.final_move_yozume);
            assert!(d.flags.yozume_undetermined);
        }
        other => panic!("expected Derived, got {other:?}"),
    }

    for ruleset in [&ConventionRuleset::DEFAULT, &ConventionRuleset::STRICT] {
        let r = check_composition_with_ruleset(&board, 100_000, 1, ruleset);
        assert_eq!(r.mate_status, MateStatus::ProvenMate);
        assert!(
            r.defects.is_empty(),
            "fallback provisional detection must not emit Defect::SideSolution under {ruleset:?}"
        );
        assert!(r.unverified.yozume_undetermined);
        assert_eq!(r.completeness, Completeness::Unknown);
    }
}

#[test]
fn stage3_p1_2_default_r0_treats_equal_length_defender_variation_as_fact_not_defect() {
    // PR #229 P1-2 / Issue #258 (B改, #222 §5 `Extra_{R_0} == true`):
    // Equal-length defender variation (`変同`) is a detection fact under `R_0`,
    // NOT a defect; opting into `ConventionRuleset::STRICT_DEFENDER` classifies
    // it as `Defect::NonLimitedDefence` ONLY when composition evaluation proves
    // `FutileStatus::NotFutile`.
    // 1. `6Spk`: moving interposition `2a2b` admits checking capture `6f2b+`.
    //    Basic-model detection is `Detected`, while `U(x)` stays `Undetermined`,
    //    so `non_limited_defence == false` and `STRICT_DEFENDER` stays `Unknown`.
    let board = Board::from_sfen("6Spk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();

    let r_r0 = check_composition(&board, 100_000, 2_000_000);
    assert_eq!(r_r0.mate_status, MateStatus::ProvenMate);
    assert_eq!(
        r_r0.ruleset.non_limited_defence,
        NonLimitedDefencePolicy::AllowedNote
    );
    assert_eq!(
        r_r0.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected,
        "basic-model equal-length defender variation must be reported as Detected"
    );
    assert!(!r_r0.non_limited_defence);
    assert!(r_r0.unverified.defender_uniqueness_undetermined);
    assert!(
        !r_r0.defects.contains(&Defect::NonLimitedDefence),
        "default R_0 (Extra_R0 == true) must not classify 変同 as a defect"
    );
    assert!(r_r0.defects.is_empty());
    assert_eq!(r_r0.completeness, Completeness::CompleteWithNotes);

    let r_strict_def = check_composition_with_ruleset(
        &board,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(r_strict_def.mate_status, MateStatus::ProvenMate);
    assert_eq!(
        r_strict_def.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(!r_strict_def.non_limited_defence);
    assert!(r_strict_def.unverified.defender_uniqueness_undetermined);
    assert!(!r_strict_def.defects.contains(&Defect::NonLimitedDefence));
    assert!(r_strict_def.defects.is_empty());
    assert_eq!(r_strict_def.completeness, Completeness::Unknown);

    // 2. Proven `NotFutile` equal-length variation (king evasion `5c4c`):
    //    `R_0` keeps it as a detection fact (`CompleteWithNotes`), while
    //    `STRICT_DEFENDER` classifies it as `Defect::NonLimitedDefence` (`Incomplete`).
    let proven_nf_board =
        Board::from_sfen("9/2ppbpp2/2p1k1p2/2pp2p2/5P3/4SL3/3PRP3/9/9 b - 1").unwrap();
    let r_nf_r0 = check_composition(&proven_nf_board, 100_000, 2_000_000);
    assert_eq!(r_nf_r0.mate_status, MateStatus::ProvenMate);
    assert_eq!(
        r_nf_r0.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(
        r_nf_r0.non_limited_defence,
        "proven NotFutile equal-length defender variation must be reported as a detection fact"
    );
    assert!(!r_nf_r0.unverified.defender_uniqueness_undetermined);
    assert!(
        !r_nf_r0.defects.contains(&Defect::NonLimitedDefence),
        "default R_0 (Extra_R0 == true) must not classify 変同 as a defect"
    );
    assert!(r_nf_r0.defects.is_empty());
    assert_eq!(r_nf_r0.completeness, Completeness::CompleteWithNotes);

    let r_nf_strict_def = check_composition_with_ruleset(
        &proven_nf_board,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(
        r_nf_strict_def.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(r_nf_strict_def.non_limited_defence);
    assert_eq!(r_nf_strict_def.completeness, Completeness::Incomplete);
    assert!(r_nf_strict_def.defects.contains(&Defect::NonLimitedDefence));
}

#[test]
fn stage3_p1_3_final_move_only_unknown_splits_r0_and_r_strict_completeness() {
    // PR #229 P1-3 regression (#222 §5):
    // On an N >= 3 work where `P_star^A` is complete, no non-final state is
    // unknown, no defect is proven, and ONLY a final-move state (`d(x) == 1`)
    // has an unresolved candidate:
    // - Under `R_0`: `(N >= 3 && d(x) == 1)` holds -> `yozume_undetermined == false`
    //   -> `Completeness::CompleteWithNotes`.
    // - Under `R_strict`: `|C(x)/~_x| == 1` is required at `d(x) == 1` ->
    //   `yozume_undetermined == true` -> `Completeness::Unknown`.
    let yozume = YozumeReport {
        p_star_complete: true,
        checked_attacker_states: 2,
        non_final_witnesses: Vec::new(),
        final_move_witnesses: Vec::new(),
        provisional_witnesses: Vec::new(),
        unknown_non_final_states: 0,
        unknown_final_states: 1,
        unknown_candidates: 1,
    };
    let flags = SakuiFlags {
        unique: true,
        defender_uniqueness: DefenderUniqueness::Unique,
        strict_unique: true,
        tsumekawari: yozume.has_defect_under(3, UniquenessPolicy::R0),
        final_move_yozume: !yozume.final_move_witnesses.is_empty(),
        yozume_undetermined: yozume.is_undetermined_under(3, UniquenessPolicy::R0),
        variations: false,
        surplus: false,
        surplus_undetermined: false,
    };

    let (defects_r0, _) = classify_defects_with_ruleset(&flags, &ConventionRuleset::DEFAULT);
    let und_r0 = yozume.is_undetermined_under(3, ConventionRuleset::DEFAULT.uniqueness);
    assert!(defects_r0.is_empty());
    assert!(!und_r0);
    assert_eq!(
        classify_completeness(&defects_r0, und_r0, flags.surplus_undetermined),
        Completeness::CompleteWithNotes
    );

    let (defects_strict, _) = classify_defects_with_ruleset(&flags, &ConventionRuleset::STRICT);
    let und_strict = yozume.is_undetermined_under(3, ConventionRuleset::STRICT.uniqueness);
    assert!(defects_strict.is_empty());
    assert!(und_strict);
    assert_eq!(
        classify_completeness(&defects_strict, und_strict, flags.surplus_undetermined),
        Completeness::Unknown
    );
}

#[test]
fn stage3_p2_2_starved_budget_returns_unknown_completeness() {
    // PR #229 P2-2 regression: with no proven defect and starved `alt_budget = 0`,
    // `check_composition` must return `Completeness::Unknown` (never Complete /
    // CompleteWithNotes), in addition to surfacing `unverified.yozume_undetermined`.
    let board = Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let r = check_composition(&board, 100_000, 0);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    assert!(r.defects.is_empty());
    assert!(r.unverified.yozume_undetermined);
    assert_eq!(
        r.completeness,
        Completeness::Unknown,
        "budget-starved check with no proven defect must return Completeness::Unknown"
    );
}

#[test]
fn stage3_p2_2_off_mainline_p_star_branch_yozume_is_detected() {
    // PR #229 P2-2 / review #2 P2-1 regression (#222 §3):
    // 3-ply mate (`1. 5f6e` is the ONLY legal check in the root position,
    // discovered check by `5g` Rook) with two equal-value `(3, 1)` optimal
    // defender replies in `O(y)`:
    // - `2. 5c6c`: unique mate `3. 5g5c+` (selected as representative `d.line[1]`)
    // - `2. 5c4c`: two non-`~_x` mates (`3. 5g5c+` and `3. 4e4d` defended by `4f` Lance)
    // Both branches belong to `P_star^A`, so `checked_attacker_states == 3`
    // (root + both ply-3 branches), and yozume on the off-main-line `5c4c`
    // optimal branch is detected even though `d.line` follows `2. 5c6c`.
    let board = Board::from_sfen("9/2ppbpp2/2p1k1p2/2pp2p2/5P3/4SL3/3PRP3/9/9 b - 1").unwrap();

    match derive_sakui(&board, 100_000, 2_000_000) {
        DeriveOutcome::Derived(d) => {
            assert_eq!(d.line.len(), 3, "expected 3-ply mate, got {:?}", d.line);
            assert_eq!(d.line[0], mv("5f6e"));
            assert_eq!(
                d.line[1],
                mv("5c6c"),
                "representative line must follow the unique 5c6c branch so 5c4c is strictly off-main-line"
            );
            assert!(d.yozume.p_star_complete);
            assert_eq!(
                d.yozume.checked_attacker_states, 3,
                "P_star^A must enumerate root + both optimal defender branches (5c6c and 5c4c)"
            );
            assert!(
                d.yozume.non_final_witnesses.is_empty(),
                "expected no non-final yozume, got {:?}",
                d.yozume.non_final_witnesses
            );
            assert!(
                !d.yozume.final_move_witnesses.is_empty(),
                "expected yozume witness on the 5c4c optimal branch in P_star^A"
            );
            let mut line_boards = vec![board.clone()];
            for &m in &d.line {
                line_boards.push(line_boards.last().unwrap().apply(m));
            }
            let branch_4c = board.apply(mv("5f6e")).apply(mv("5c4c"));
            assert!(
                d.yozume.final_move_witnesses.iter().all(|w| {
                    w.board.position_key() == branch_4c.position_key()
                        && !line_boards
                            .iter()
                            .any(|b| b.position_key() == w.board.position_key())
                }),
                "witness must come exclusively from the off-main-line 5c4c branch, got {:?}",
                d.yozume.final_move_witnesses
            );
        }
        other => panic!("expected Derived, got {other:?}"),
    }

    // Default R_0: N >= 3 final-move yozume + equal-length defender variation
    // are both facts (not defects) -> CompleteWithNotes.
    let r_r0 = check_composition(&board, 100_000, 2_000_000);
    assert_eq!(r_r0.mate_status, MateStatus::ProvenMate);
    assert!(r_r0.final_move_yozume);
    assert!(r_r0.non_limited_defence);
    assert!(r_r0.defects.is_empty());
    assert_eq!(r_r0.completeness, Completeness::CompleteWithNotes);

    // Optional R_strict: rejects the off-main-line P_star^A final-move yozume.
    let r_strict =
        check_composition_with_ruleset(&board, 100_000, 2_000_000, &ConventionRuleset::STRICT);
    assert_eq!(r_strict.completeness, Completeness::Incomplete);
    assert!(r_strict.defects.contains(&Defect::SideSolution));
}

#[test]
fn stage3_review2_p1_strict_defender_extra_conditions_gate_completeness() {
    // PR #229 review #2 P1 regression:
    // Rulesets that classify extra conditions (`Extra_R`: `non_limited_defence`,
    // `same_length_surplus_hand`, `variable_length_defence`) as defects must NOT
    // return `CompleteWithNotes` when those required conditions are unchecked or
    // undetermined — they must return `Completeness::Unknown`. Meanwhile, `R_0`
    // (`DEFAULT`) and `R_strict` (`STRICT`) completeness remain unchanged.

    // 1. Unique 3-ply mate (unique ply 1 `5e5d`, unique ply 2 `1a1b`, final-move
    //    yozume allowed under R_0, no equal-length defender variation).
    let unique_def_board = Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();

    // Under DEFAULT (`R_0`), extra conditions are AllowedNote -> CompleteWithNotes.
    let r_r0 = check_composition(&unique_def_board, 100_000, 2_000_000);
    assert_eq!(r_r0.completeness, Completeness::CompleteWithNotes);
    assert!(r_r0.defects.is_empty());

    // Under STRICT_DEFENDER (`non_limited_defence: Defect`,
    // `same_length_surplus_hand: Defect`): no defect is proven, but
    // `same_length_surplus_hand` is NOT checked yet -> must return Unknown.
    let r_strict_def = check_composition_with_ruleset(
        &unique_def_board,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(r_strict_def.mate_status, MateStatus::ProvenMate);
    assert!(r_strict_def.defects.is_empty());
    assert_eq!(
        r_strict_def.completeness,
        Completeness::Unknown,
        "STRICT_DEFENDER must return Unknown while same_length_surplus_hand is unchecked"
    );

    // 2. Under STRICT_DEFENDER:
    //    - On `6Spk` (moving interposition `2a2b` with checking capture -> `U(x)`
    //      is `Undetermined`), basic-model detection is `Detected`, yet no defect
    //      is confirmed and completeness stays `Unknown`.
    //    - On a proven `NotFutile` equal-length variation (`5c4c` king evasion),
    //      proven `Defect::NonLimitedDefence` takes priority over unchecked
    //      `same_length_surplus_hand` and yields `Incomplete`.
    let undetermined_interpos_board = Board::from_sfen("6Spk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let r_strict_def_und = check_composition_with_ruleset(
        &undetermined_interpos_board,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(r_strict_def_und.mate_status, MateStatus::ProvenMate);
    assert_eq!(
        r_strict_def_und.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(!r_strict_def_und.non_limited_defence);
    assert!(r_strict_def_und.unverified.defender_uniqueness_undetermined);
    assert!(r_strict_def_und.defects.is_empty());
    assert_eq!(r_strict_def_und.completeness, Completeness::Unknown);

    let proven_not_futile_board =
        Board::from_sfen("9/2ppbpp2/2p1k1p2/2pp2p2/5P3/4SL3/3PRP3/9/9 b - 1").unwrap();
    let r_strict_def_defect = check_composition_with_ruleset(
        &proven_not_futile_board,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(
        r_strict_def_defect.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(r_strict_def_defect.non_limited_defence);
    assert!(
        !r_strict_def_defect
            .unverified
            .defender_uniqueness_undetermined
    );
    assert_eq!(r_strict_def_defect.completeness, Completeness::Incomplete);
    assert!(r_strict_def_defect
        .defects
        .contains(&Defect::NonLimitedDefence));

    // 3. Individual ruleset requiring ONLY `non_limited_defence: Defect`
    //    (`same_length_surplus_hand: AllowedNote`):
    //    - When defender uniqueness is proven `Unique` -> CompleteWithNotes.
    //    - When defender uniqueness is `Undetermined` (`6Spk`) -> Unknown (even
    //      though `basic_equal_length_variation == Detected`).
    //    - When defender uniqueness is proven `NotUnique` (`NotFutile`) -> Incomplete.
    let non_limited_only = ConventionRuleset {
        non_limited_defence: NonLimitedDefencePolicy::Defect,
        same_length_surplus_hand: SameLengthSurplusPolicy::AllowedNote,
        ..ConventionRuleset::DEFAULT
    };

    let r_proven_unique =
        check_composition_with_ruleset(&unique_def_board, 100_000, 2_000_000, &non_limited_only);
    assert!(r_proven_unique.defects.is_empty());
    assert!(!r_proven_unique.unverified.defender_uniqueness_undetermined);
    assert_eq!(
        r_proven_unique.completeness,
        Completeness::CompleteWithNotes
    );

    let r_nlo_und = check_composition_with_ruleset(
        &undetermined_interpos_board,
        100_000,
        2_000_000,
        &non_limited_only,
    );
    assert_eq!(
        r_nlo_und.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(!r_nlo_und.non_limited_defence);
    assert!(r_nlo_und.unverified.defender_uniqueness_undetermined);
    assert!(r_nlo_und.defects.is_empty());
    assert_eq!(r_nlo_und.completeness, Completeness::Unknown);

    let r_proven_defect = check_composition_with_ruleset(
        &proven_not_futile_board,
        100_000,
        2_000_000,
        &non_limited_only,
    );
    assert_eq!(
        r_proven_defect.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(r_proven_defect.non_limited_defence);
    assert!(!r_proven_defect.unverified.defender_uniqueness_undetermined);
    assert_eq!(r_proven_defect.completeness, Completeness::Incomplete);
    assert!(r_proven_defect.defects.contains(&Defect::NonLimitedDefence));

    // Direct completeness gate check when `defender_uniqueness == Undetermined`
    // while core yozume & surplus are determined:
    assert!(extra_conditions_undetermined(
        &non_limited_only,
        DefenderUniqueness::Undetermined
    ));
    assert_eq!(
        classify_completeness_with_extra(
            &[],
            false,
            false,
            extra_conditions_undetermined(&non_limited_only, DefenderUniqueness::Undetermined),
        ),
        Completeness::Unknown
    );
    assert!(!extra_conditions_undetermined(
        &ConventionRuleset::DEFAULT,
        DefenderUniqueness::Undetermined
    ));
    assert!(!extra_conditions_undetermined(
        &ConventionRuleset::STRICT,
        DefenderUniqueness::Undetermined
    ));
    assert_eq!(
        classify_completeness_with_extra(
            &[],
            false,
            false,
            extra_conditions_undetermined(
                &ConventionRuleset::DEFAULT,
                DefenderUniqueness::Undetermined,
            ),
        ),
        Completeness::CompleteWithNotes
    );
}

#[test]
fn stage3_review2_p2_2_final_move_only_unknown_splits_r0_and_r_strict_via_public_api() {
    // PR #229 review #2 P2-2 regression:
    // Verify the public API `check_composition_with_ruleset` directly on a real
    // 3-ply position (`N = 3`) where:
    // - `1. 5f6e` is the ONLY legal check at ply 1 (`unknown_non_final_states == 0`)
    // - `2. 5c6c` is the ONLY legal evasion at ply 2
    // - `3. 5g5c+` is the unique 1-ply mate at ply 3 (`d(x) == 1`)
    // - `3. 6e7d` is a non-1-ply sacrificial check allowing `4. 6c7d` into open
    //   space, so with tight `alt_budget = 10` (`per_ev_budget = 5`),
    //   `(n, r)` refinement and `P_star^A` enumeration finish completely while
    //   ONLY the final-move (`d(x) == 1`) check candidate stays `Unknown`.
    // Public API contract:
    // - `ConventionRuleset::DEFAULT` (`R_0`): `CompleteWithNotes`, `yozume_undetermined == false`
    // - `ConventionRuleset::STRICT` (`R_strict`): `Unknown`, `yozume_undetermined == true`
    let board = Board::from_sfen("4p4/2ppbpp2/2p1kpp2/3p1p3/5P3/4S4/3PRP3/4L4/1R7 b - 1").unwrap();
    let alt_budget = 10;

    match derive_sakui(&board, 100_000, alt_budget) {
        DeriveOutcome::Derived(d) => {
            assert_eq!(d.line.len(), 3, "expected 3-ply mate, got {:?}", d.line);
            assert!(d.value_refined, "nr refinement must finish within budget");
            assert!(d.yozume.p_star_complete, "P_star^A must be complete");
            assert_eq!(
                d.yozume.unknown_non_final_states, 0,
                "ply 1 has only one legal check so non-final states must be determined"
            );
            assert_eq!(
                d.yozume.unknown_final_states, 1,
                "ply 3 non-mate check must be undetermined under tight alt_budget, yozume={:?}",
                d.yozume
            );
            assert!(d.yozume.non_final_witnesses.is_empty());
            assert!(d.yozume.final_move_witnesses.is_empty());
        }
        other => panic!("expected Derived, got {other:?}"),
    }

    let r_r0 =
        check_composition_with_ruleset(&board, 100_000, alt_budget, &ConventionRuleset::DEFAULT);
    assert_eq!(r_r0.mate_status, MateStatus::ProvenMate);
    assert!(r_r0.defects.is_empty());
    assert!(!r_r0.unverified.yozume_undetermined);
    assert!(!r_r0.unverified.surplus_undetermined);
    assert_eq!(r_r0.completeness, Completeness::CompleteWithNotes);

    let r_strict =
        check_composition_with_ruleset(&board, 100_000, alt_budget, &ConventionRuleset::STRICT);
    assert_eq!(r_strict.mate_status, MateStatus::ProvenMate);
    assert!(r_strict.defects.is_empty());
    assert!(r_strict.unverified.yozume_undetermined);
    assert!(!r_strict.unverified.surplus_undetermined);
    assert_eq!(r_strict.completeness, Completeness::Unknown);
}

#[test]
fn stage3_review3_p2_defender_uniqueness_undetermined_gates_completeness_deterministically() {
    // PR #229 review #3 P2 regression (Option B: pure extraction):
    // Exercise `classify_check_outcome` — the exact classification body that
    // `check_composition_with_ruleset` delegates to directly — on a real
    // `SakuiDerivation` where `surplus_undetermined == false` and
    // `yozume_undetermined == false`, isolating `defender_uniqueness` as the
    // sole undetermined condition.
    let board = Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let base = match derive_sakui(&board, 100_000, 2_000_000) {
        DeriveOutcome::Derived(d) => d,
        other => panic!("expected Derived, got {other:?}"),
    };
    assert!(!base.flags.surplus_undetermined);
    assert!(!base.flags.yozume_undetermined);
    assert_eq!(base.flags.defender_uniqueness, DefenderUniqueness::Unique);

    // Ruleset requiring ONLY `non_limited_defence: Defect` (with
    // `same_length_surplus_hand: AllowedNote`), so unchecked
    // `same_length_surplus_hand` cannot mask a broken `defender_uniqueness`
    // wiring.
    let non_limited_only = ConventionRuleset {
        same_length_surplus_hand: SameLengthSurplusPolicy::AllowedNote,
        ..ConventionRuleset::STRICT_DEFENDER
    };

    // 1. Sole undetermined factor: `defender_uniqueness == Undetermined` while
    //    `surplus_undetermined == false` and `yozume_undetermined == false`.
    let mut und_derivation = base.clone();
    und_derivation.flags.defender_uniqueness = DefenderUniqueness::Undetermined;
    und_derivation.flags.strict_unique = false;

    let r_non_limited_und = classify_check_outcome(
        &board,
        DeriveOutcome::Derived(und_derivation.clone()),
        &non_limited_only,
    );
    assert_eq!(r_non_limited_und.mate_status, MateStatus::ProvenMate);
    assert!(r_non_limited_und.defects.is_empty());
    assert!(!r_non_limited_und.unverified.surplus_undetermined);
    assert!(!r_non_limited_und.unverified.yozume_undetermined);
    assert!(
        r_non_limited_und
            .unverified
            .defender_uniqueness_undetermined
    );
    assert_eq!(
        r_non_limited_und.completeness,
        Completeness::Unknown,
        "non_limited_defence: Defect must return Unknown when defender_uniqueness is Undetermined"
    );

    // Under STRICT_DEFENDER, the same Undetermined outcome also yields Unknown.
    let r_strict_def_und = classify_check_outcome(
        &board,
        DeriveOutcome::Derived(und_derivation.clone()),
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(r_strict_def_und.mate_status, MateStatus::ProvenMate);
    assert!(r_strict_def_und.defects.is_empty());
    assert!(r_strict_def_und.unverified.defender_uniqueness_undetermined);
    assert_eq!(r_strict_def_und.completeness, Completeness::Unknown);

    // Under default R_0 (`Extra_{R_0} == true`), `defender_uniqueness == Undetermined`
    // does NOT downgrade completeness to Unknown.
    let r_r0_und = classify_check_outcome(
        &board,
        DeriveOutcome::Derived(und_derivation),
        &ConventionRuleset::DEFAULT,
    );
    assert!(r_r0_und.defects.is_empty());
    assert!(r_r0_und.unverified.defender_uniqueness_undetermined);
    assert_eq!(r_r0_und.completeness, Completeness::CompleteWithNotes);

    // 2. Contrast: when `defender_uniqueness` IS determined (`Unique`),
    //    `non_limited_only` does NOT return Unknown -> CompleteWithNotes.
    let r_non_limited_unique = classify_check_outcome(
        &board,
        DeriveOutcome::Derived(base.clone()),
        &non_limited_only,
    );
    assert!(r_non_limited_unique.defects.is_empty());
    assert!(!r_non_limited_unique.unverified.surplus_undetermined);
    assert!(!r_non_limited_unique.unverified.yozume_undetermined);
    assert!(
        !r_non_limited_unique
            .unverified
            .defender_uniqueness_undetermined
    );
    assert_eq!(
        r_non_limited_unique.completeness,
        Completeness::CompleteWithNotes
    );

    // 3. Contrast: when `defender_uniqueness` IS determined (`NotUnique`),
    //    both `non_limited_only` and `STRICT_DEFENDER` return Incomplete with
    //    `Defect::NonLimitedDefence`.
    let mut not_unique_derivation = base;
    not_unique_derivation.flags.defender_uniqueness = DefenderUniqueness::NotUnique;
    not_unique_derivation.flags.strict_unique = false;
    for ruleset in [&non_limited_only, &ConventionRuleset::STRICT_DEFENDER] {
        let r_defect = classify_check_outcome(
            &board,
            DeriveOutcome::Derived(not_unique_derivation.clone()),
            ruleset,
        );
        assert_eq!(r_defect.completeness, Completeness::Incomplete);
        assert!(r_defect.defects.contains(&Defect::NonLimitedDefence));
        assert!(!r_defect.unverified.defender_uniqueness_undetermined);
    }
}
