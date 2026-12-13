//! Issue #257 (AGY-005): Four-predicate separation (B改) and separation of
//! basic-model equal-length variation detection from composition-evaluation
//! defect confirmation.
//!
//! Verifies the 4 mathematically separated predicates:
//! 1. Basic-model equal-length variation detection (`BasicEqualLengthDetection`
//!    via `VariationClassificationReport::basic_equal_length_detection` and
//!    `CheckResult::basic_equal_length_variation`), without futile-interposition
//!    exclusion.
//! 2. Composition-evaluation futile-interposition classification `U(x)`
//!    (`FutileStatus` via `AlternativeVerdict::futile_status()`, distinguishing
//!    `InterpositionKind::Drop` and `InterpositionKind::Move`).
//! 3. REQ-002 baseline-value-preserving pair (`crate::priced_graph`, defined
//!    over all `I(P)` in `SEMANTICS.md §4` with certification-scope drop
//!    restriction documented in `priced_graph.rs`).
//! 4. Convention-based completeness and defect evaluation (`crate::check`:
//!    `CheckResult::non_limited_defence`, `Defect::NonLimitedDefence`,
//!    `Completeness`), ensuring `BasicEqualLengthDetection::Detected` alone
//!    never confirms a defect when moving-interposition futility is
//!    `Undetermined` or drop futility is `Futile`.

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{
    check_composition, check_composition_with_control_and_usage, check_composition_with_ruleset,
    classify_check_outcome, classify_completeness_with_notes, classify_defects_with_ruleset,
    extra_conditions_undetermined, Completeness, Defect, MateStatus,
};
use rust_tsume::convention::{ConventionRuleset, NonLimitedDefencePolicy, SameLengthSurplusPolicy};
use rust_tsume::derive::{derive_sakui, SakuiFlags, SakuiOutcome as DeriveOutcome};
use rust_tsume::movegen::checking_moves;
use rust_tsume::sakui::{
    analyze_line, analyze_line_budgeted, analyze_line_controlled, classify_variations,
    classify_variations_controlled_with_usage, classify_variations_with_options,
    composition_defender_uniqueness, composition_equal_length_variations, defender_uniqueness,
    equal_length_variations, interposition_kind, verify_sakui_budgeted, AltBudgetPlan,
    AlternativeVerdict, BasicEqualLengthDetection, CountingModel, DeciderCascadeConfig,
    DefenderBranchClassification, DefenderBranchKind, DefenderUniqueness, FutileStatus,
    GeneralHenbetsuStatus, InterpositionKind, LineAnalysis, PlyAnalysis, PlyBudget, SakuiOutcome,
    VariationClassificationReport, Verdict,
};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

fn non_limited_only_ruleset() -> ConventionRuleset {
    ConventionRuleset {
        non_limited_defence: NonLimitedDefencePolicy::Defect,
        same_length_surplus_hand: SameLengthSurplusPolicy::AllowedNote,
        ..ConventionRuleset::DEFAULT
    }
}

/// Coexistence case (両立ケース): moving interposition `2a2b` on `6Spk` mates
/// directly within nominal remaining plies AND admits checking capture `6f2b+`
/// collapsing to 0 plies.
///
/// - Predicate 1 (basic model): `2a2b` is detected as an equal-length branch
///   (`BasicEqualLengthDetection::Detected`).
/// - Predicate 2 (`U(x)`): because `2a2b` is a moving interposition with a
///   checking capture, `futile_status()` MUST remain `FutileStatus::Undetermined`
///   across fast-prover and decider-forced paths (`mate_in == None`), leaving
///   composition `defender_uniqueness == DefenderUniqueness::Undetermined`.
/// - Predicate 4 (completeness/defect): under `DEFAULT` (`R_0`), `completeness`
///   is `CompleteWithNotes` (`basic_equal_length_variation == Detected`,
///   `non_limited_defence == false`); under `STRICT_DEFENDER` and
///   `non_limited_only`, `Defect::NonLimitedDefence` is NOT confirmed and
///   `completeness` remains `Completeness::Unknown`.
#[test]
fn issue257_6spk_coexistence_separates_basic_detection_from_undetermined_defect() {
    let board = Board::from_sfen("6Spk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let line = usi_line("5e5d 1a1b 2d1c");
    let ply2_board = board.apply(line[0]);
    let mv_2a2b = Move::from_usi("2a2b").unwrap();
    assert_eq!(
        interposition_kind(&ply2_board, mv_2a2b),
        InterpositionKind::Move
    );

    // Predicate 1: BasicAllLegal variation classification detects 2a2b as SameLengthSurplus.
    let vc = classify_variations(&board, &line, 100_000, 40_000);
    assert!(vc.line_valid && vc.inspection_completed);
    assert_eq!(
        vc.basic_equal_length_detection(),
        BasicEqualLengthDetection::Detected
    );
    assert!(vc
        .equal_length_branches()
        .iter()
        .any(|b| b.reply == mv_2a2b && matches!(b.kind, DefenderBranchKind::SameLengthSurplus)));

    // Predicate 2: analyze_line (default, controlled, budgeted default, decider-forced).
    let decider_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 1,
            decider_multiplier: 100_000,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: Some(2_000_000),
    };
    let a_conv = analyze_line(&board, &line, 200_000);
    let a_ctrl = analyze_line_controlled(&board, &line, 200_000, Some(2_000_000), None, None);
    let a_bud_default = analyze_line_budgeted(&board, &line, &AltBudgetPlan::uniform(200_000));
    let a_bud_decider = analyze_line_budgeted(&board, &line, &decider_plan);

    for (label, analysis) in [
        ("conv", &a_conv),
        ("ctrl", &a_ctrl),
        ("bud_default", &a_bud_default),
        ("bud_decider", &a_bud_decider),
    ] {
        assert!(analysis.line_valid, "{label}");
        let alt_2a2b = analysis.plies[1]
            .alternatives
            .iter()
            .find(|a| a.mv == mv_2a2b)
            .expect("2a2b must be listed at ply 2");
        assert_eq!(alt_2a2b.verdict, Verdict::Yes, "{label}");
        assert_eq!(
            alt_2a2b.futile_status(),
            FutileStatus::Undetermined,
            "{label}: moving interposition with checking capture must stay Undetermined"
        );
        assert!(!alt_2a2b.futile_interposition, "{label}");
        assert!(alt_2a2b.futile_undetermined, "{label}");
        assert_eq!(alt_2a2b.mate_in, None, "{label}");
        assert!(
            equal_length_variations(analysis).is_empty()
                && composition_equal_length_variations(analysis).is_empty(),
            "{label}: Undetermined alternative must not appear in composition equal_length_variations"
        );
        assert_eq!(
            defender_uniqueness(analysis),
            DefenderUniqueness::Undetermined,
            "{label}"
        );
        assert_eq!(
            composition_defender_uniqueness(analysis),
            DefenderUniqueness::Undetermined,
            "{label}"
        );
    }

    // Predicate 4: R_0 vs STRICT_DEFENDER / non_limited_only.
    let r_r0 = check_composition(&board, 100_000, 2_000_000);
    assert_eq!(r_r0.mate_status, MateStatus::ProvenMate);
    assert_eq!(
        r_r0.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(!r_r0.non_limited_defence);
    assert!(r_r0.unverified.defender_uniqueness_undetermined);
    assert!(r_r0.defects.is_empty());
    assert_eq!(r_r0.completeness, Completeness::CompleteWithNotes);

    let non_limited_only = non_limited_only_ruleset();
    for (label, ruleset) in [
        ("non_limited_only", &non_limited_only),
        ("STRICT_DEFENDER", &ConventionRuleset::STRICT_DEFENDER),
    ] {
        let r = check_composition_with_ruleset(&board, 100_000, 2_000_000, ruleset);
        assert_eq!(r.mate_status, MateStatus::ProvenMate, "{label}");
        assert_eq!(
            r.basic_equal_length_variation,
            BasicEqualLengthDetection::Detected,
            "{label}"
        );
        assert!(!r.non_limited_defence, "{label}");
        assert!(r.unverified.defender_uniqueness_undetermined, "{label}");
        assert!(
            r.defects.is_empty(),
            "{label}: basic-model detection alone must NOT confirm Defect::NonLimitedDefence when 2a2b U(x) is Undetermined, got {:?}",
            r.defects
        );
        assert_eq!(r.completeness, Completeness::Unknown, "{label}");
    }
}

/// Collapse-only moving interposition case (縮約のみ成立ケース):
/// `8k/7p1/5P3/6B2/6L2/7g1/9/9/7R1 b - 1`, composed line `2i1i 1a2a 3d1b+`.
/// At ply 2, moving interposition `2f1f` (and `2f1g`) does NOT mate directly in
/// 1 ply because it blocks `1i` rook's defense of `1b`, while checking capture
/// `1i1f` restores the defense and mates in 2 plies (`<= nominal_at_parent = 2`).
///
/// Because `U(x)` for moving interpositions with checking captures is
/// `Undetermined`, `2f1f` MUST stay `(Verdict::Unknown, FutileStatus::Undetermined)`
/// (neither `Yes/Futile` nor `No/NotFutile`), and `STRICT_DEFENDER` completeness
/// MUST stay `Unknown`.
#[test]
fn issue257_moving_interposition_collapse_only_stays_unknown_and_undetermined() {
    let board = Board::from_sfen("8k/7p1/5P3/6B2/6L2/7g1/9/9/7R1 b - 1").unwrap();
    let line = usi_line("2i1i 1a2a 3d1b+");
    let ply2_board = board.apply(line[0]);
    let mv_2f1f = Move::from_usi("2f1f").unwrap();
    assert_eq!(
        interposition_kind(&ply2_board, mv_2f1f),
        InterpositionKind::Move
    );
    let after_2f1f = ply2_board.apply(mv_2f1f);
    assert!(
        checking_moves(&after_2f1f)
            .into_iter()
            .any(|cap| cap.from.is_some() && cap.to == mv_2f1f.to),
        "precondition: 2f1f must admit a checking capture"
    );

    // Predicate 1: basic model finds 2f1f is a 5-ply Hencho (not equal-length).
    let vc = classify_variations(&board, &line, 100_000, 40_000);
    assert!(vc.line_valid && vc.inspection_completed);
    assert_eq!(
        vc.basic_equal_length_detection(),
        BasicEqualLengthDetection::NotDetected
    );
    assert!(vc
        .hencho_branches()
        .iter()
        .any(|b| b.reply == mv_2f1f && b.eval.is_some_and(|e| e.plies == 5)));

    // Predicate 2: both fast-prover-enabled and decider-forced paths keep
    // 2f1f as (Verdict::Unknown, FutileStatus::Undetermined).
    let decider_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 1,
            decider_multiplier: 100_000,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: Some(2_000_000),
    };
    let a_conv = analyze_line(&board, &line, 200_000);
    let a_ctrl = analyze_line_controlled(&board, &line, 200_000, Some(2_000_000), None, None);
    let a_bud_default = analyze_line_budgeted(&board, &line, &AltBudgetPlan::uniform(200_000));
    let a_bud_decider = analyze_line_budgeted(&board, &line, &decider_plan);

    for (label, analysis) in [
        ("conv", &a_conv),
        ("ctrl", &a_ctrl),
        ("bud_default", &a_bud_default),
        ("bud_decider", &a_bud_decider),
    ] {
        assert!(analysis.line_valid, "{label}");
        let alt_2f1f = analysis.plies[1]
            .alternatives
            .iter()
            .find(|a| a.mv == mv_2f1f)
            .expect("2f1f must be listed at ply 2");
        assert_eq!(
            alt_2f1f.verdict,
            Verdict::Unknown,
            "{label}: collapse-only moving interposition 2f1f must stay Verdict::Unknown"
        );
        assert_eq!(
            alt_2f1f.futile_status(),
            FutileStatus::Undetermined,
            "{label}"
        );
        assert!(!alt_2f1f.futile_interposition, "{label}");
        assert!(alt_2f1f.futile_undetermined, "{label}");
        assert_eq!(alt_2f1f.mate_in, None, "{label}");
        assert_eq!(
            defender_uniqueness(analysis),
            DefenderUniqueness::Undetermined,
            "{label}"
        );
    }

    let sakui = verify_sakui_budgeted(&board, &line, &AltBudgetPlan::uniform(100_000));
    assert_eq!(sakui.outcome, SakuiOutcome::Unknown);

    // Predicate 4: STRICT_DEFENDER / non_limited_only must report Unknown, not Complete or Incomplete.
    let non_limited_only = non_limited_only_ruleset();
    for (label, ruleset) in [
        ("non_limited_only", &non_limited_only),
        ("STRICT_DEFENDER", &ConventionRuleset::STRICT_DEFENDER),
    ] {
        let r = check_composition_with_ruleset(&board, 100_000, 2_000_000, ruleset);
        assert_eq!(r.mate_status, MateStatus::ProvenMate, "{label}");
        assert_eq!(
            r.basic_equal_length_variation,
            BasicEqualLengthDetection::NotDetected,
            "{label}"
        );
        assert!(!r.non_limited_defence, "{label}");
        assert!(r.unverified.defender_uniqueness_undetermined, "{label}");
        assert!(r.defects.is_empty(), "{label}");
        assert_eq!(r.completeness, Completeness::Unknown, "{label}");
    }
}

/// Drop `Futile` propagation:
/// `7sl/6lpk/6n2/6lR1/6GN1/9/9/9/4K4 b p 1`, line `2d1d 1b2c 3e2d`, ply-2 alt `P*1c`.
///
/// - Predicate 1 (basic model): `P*1c` mates in 3 plies (`SameLengthSurplus`),
///   so `basic_equal_length_detection() == Detected`.
/// - Predicate 2 (`U(x)`): `P*1c` is `InterpositionKind::Drop` and collapses
///   to 0 plies -> `FutileStatus::Futile`, `mate_in == Some(0)`.
/// - Predicate 4: `P*1c` is excluded from composition `non_limited_defence`, so
///   `Defect::NonLimitedDefence` is NOT emitted (`Completeness::CompleteWithNotes`
///   under `non_limited_only`).
#[test]
fn issue257_drop_futile_appears_in_basic_detection_but_excluded_from_defect() {
    let board = Board::from_sfen("7sl/6lpk/6n2/6lR1/6GN1/9/9/9/4K4 b p 1").unwrap();
    let line = usi_line("2d1d 1b2c 3e2d");
    let ply2_board = board.apply(line[0]);
    let mv_p1c = Move::from_usi("P*1c").unwrap();
    assert_eq!(
        interposition_kind(&ply2_board, mv_p1c),
        InterpositionKind::Drop
    );

    // Predicate 1: BasicAllLegal detects P*1c as equal-length (SameLengthSurplus).
    let vc = classify_variations(&board, &line, 100_000, 40_000);
    assert!(vc.line_valid && vc.inspection_completed);
    assert_eq!(
        vc.basic_equal_length_detection(),
        BasicEqualLengthDetection::Detected
    );
    assert!(vc
        .equal_length_branches()
        .iter()
        .any(|b| b.reply == mv_p1c && matches!(b.kind, DefenderBranchKind::SameLengthSurplus)));

    // Predicate 2: P*1c is Futile and excluded from composition defender_uniqueness.
    let analysis = analyze_line(&board, &line, 200_000);
    let p_1c = analysis.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv == mv_p1c)
        .expect("P*1c must be listed");
    assert_eq!(p_1c.verdict, Verdict::Yes);
    assert_eq!(p_1c.futile_status(), FutileStatus::Futile);
    assert_eq!(p_1c.mate_in, Some(0));
    assert!(equal_length_variations(&analysis).is_empty());
    assert_eq!(defender_uniqueness(&analysis), DefenderUniqueness::Unique);

    // Predicate 4: basic detection is Detected, yet non_limited_defence is false.
    let non_limited_only = non_limited_only_ruleset();
    let r_nlo = check_composition_with_ruleset(&board, 100_000, 2_000_000, &non_limited_only);
    assert_eq!(
        r_nlo.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(!r_nlo.non_limited_defence);
    assert!(!r_nlo.unverified.defender_uniqueness_undetermined);
    assert!(!r_nlo.defects.contains(&Defect::NonLimitedDefence));
    assert_eq!(r_nlo.completeness, Completeness::CompleteWithNotes);

    let r_strict_def = check_composition_with_ruleset(
        &board,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(
        r_strict_def.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(!r_strict_def.non_limited_defence);
    assert!(!r_strict_def.defects.contains(&Defect::NonLimitedDefence));
}

/// Drop `Undetermined` + Drop `NotFutile` + Moving `NotFutile` (double-pinned
/// checking slider with zero legal checking captures) end-to-end propagation.
#[test]
fn issue257_drop_undetermined_and_not_futile_interposition_propagation() {
    // 1. Drop Undetermined: P*1e with decider_multiplier=0 stays Undetermined
    // and prevents false Unique / NotUnique claims.
    let drop_und_board = Board::from_sfen("9/7sl/6lpk/6n2/6l2/6GN1/6s2/9/4K4 b GL2p 1").unwrap();
    let drop_und_line = usi_line("L*1g 1c2d G*2e");
    let starved_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 100_000,
            decider_multiplier: 0,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: None,
    };
    let starved = analyze_line_budgeted(&drop_und_board, &drop_und_line, &starved_plan);
    let p_1e = starved.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "P*1e")
        .expect("P*1e must be listed");
    assert_eq!(
        interposition_kind(&drop_und_board.apply(drop_und_line[0]), p_1e.mv),
        InterpositionKind::Drop
    );
    assert_eq!(p_1e.verdict, Verdict::Yes);
    assert_eq!(p_1e.futile_status(), FutileStatus::Undetermined);
    assert_eq!(p_1e.mate_in, None);
    assert_eq!(
        defender_uniqueness(&starved),
        DefenderUniqueness::Undetermined
    );

    // 2. Moving NotFutile (double-pinned checking rook `2h`, zero checking captures of `2f`/`2g`):
    //    - 2h is pinned to 1i K by 5e b, and 5e b is pinned to 2b k by 6f B.
    //    - 1f2f / 1f2g are moving interpositions with zero checking captures -> NotFutile!
    let move_nf_board = Board::from_sfen("6plp/6pk1/9/6P1P/4b1P2/3B4g/7N1/7R1/8K b S 1").unwrap();
    let line = usi_line("2g1e 2b1b S*1c");
    let mv_1f2f = Move::from_usi("1f2f").unwrap();
    let ply2_move = move_nf_board.apply(line[0]);
    assert_eq!(
        interposition_kind(&ply2_move, mv_1f2f),
        InterpositionKind::Move
    );
    assert!(
        !checking_moves(&ply2_move.apply(mv_1f2f))
            .into_iter()
            .any(|cap| cap.from.is_some() && cap.to == mv_1f2f.to),
        "precondition: double pin eliminates all checking captures on 2f"
    );

    let a_move_nf = analyze_line(&move_nf_board, &line, 200_000);
    let alt_1f2f = a_move_nf.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv == mv_1f2f)
        .expect("1f2f must be listed");
    assert_eq!(alt_1f2f.verdict, Verdict::Yes);
    assert_eq!(alt_1f2f.futile_status(), FutileStatus::NotFutile);
    assert_eq!(alt_1f2f.mate_in, Some(1));
    assert_eq!(
        defender_uniqueness(&a_move_nf),
        DefenderUniqueness::NotUnique
    );

    let non_limited_only = non_limited_only_ruleset();
    for (label, ruleset) in [
        ("non_limited_only", &non_limited_only),
        ("STRICT_DEFENDER", &ConventionRuleset::STRICT_DEFENDER),
    ] {
        let r = check_composition_with_ruleset(&move_nf_board, 100_000, 2_000_000, ruleset);
        assert_eq!(
            r.basic_equal_length_variation,
            BasicEqualLengthDetection::Detected,
            "{label}"
        );
        assert!(r.non_limited_defence, "{label}");
        assert!(!r.unverified.defender_uniqueness_undetermined, "{label}");
        assert!(r.defects.contains(&Defect::NonLimitedDefence), "{label}");
        assert_eq!(r.completeness, Completeness::Incomplete, "{label}");
    }

    // 3. Drop NotFutile (same double-pinned rook with defender pawn in hand):
    //    - P*2e has zero checking captures -> FutileStatus::NotFutile, mate_in = Some(1).
    let drop_nf_board = Board::from_sfen("6plp/6pk1/9/6P1P/4b1P2/3B5/7N1/7R1/8K b Sp 1").unwrap();
    let mv_p2e = Move::from_usi("P*2e").unwrap();
    let ply2_drop = drop_nf_board.apply(line[0]);
    assert_eq!(
        interposition_kind(&ply2_drop, mv_p2e),
        InterpositionKind::Drop
    );
    assert!(
        !checking_moves(&ply2_drop.apply(mv_p2e))
            .into_iter()
            .any(|cap| cap.from.is_some() && cap.to == mv_p2e.to),
        "precondition: double pin eliminates all checking captures on 2e"
    );

    let a_drop_nf = analyze_line(&drop_nf_board, &line, 200_000);
    let alt_p2e = a_drop_nf.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv == mv_p2e)
        .expect("P*2e must be listed");
    assert_eq!(alt_p2e.verdict, Verdict::Yes);
    assert_eq!(alt_p2e.futile_status(), FutileStatus::NotFutile);
    assert_eq!(alt_p2e.mate_in, Some(1));
    assert_eq!(
        defender_uniqueness(&a_drop_nf),
        DefenderUniqueness::NotUnique
    );

    for (label, ruleset) in [
        ("non_limited_only", &non_limited_only),
        ("STRICT_DEFENDER", &ConventionRuleset::STRICT_DEFENDER),
    ] {
        let r = check_composition_with_ruleset(&drop_nf_board, 100_000, 2_000_000, ruleset);
        assert_eq!(
            r.basic_equal_length_variation,
            BasicEqualLengthDetection::Detected,
            "{label}"
        );
        assert!(r.non_limited_defence, "{label}");
        assert!(!r.unverified.defender_uniqueness_undetermined, "{label}");
        assert!(r.defects.contains(&Defect::NonLimitedDefence), "{label}");
        assert_eq!(r.completeness, Completeness::Incomplete, "{label}");
    }
}

/// Six-way propagation matrix across `{Drop, Move} × {Futile, NotFutile, Undetermined}`
/// plus edge-case invariants (`futile_undetermined` priority over `futile_interposition`,
/// and cancellation/abort path leaving interposition `futile_undetermined = true`).
#[test]
fn issue257_six_way_futile_status_propagation_matrix() {
    let non_limited_only = non_limited_only_ruleset();
    let drop_mv = Move::from_usi("P*2e").unwrap();
    let move_mv = Move::from_usi("3e2e").unwrap();

    // Verify `futile_status()` never lets `futile_interposition: true` mask `futile_undetermined: true`.
    let contradictory = AlternativeVerdict {
        mv: move_mv,
        verdict: Verdict::Yes,
        mate_in: Some(1),
        futile_interposition: true,
        futile_undetermined: true,
    };
    assert_eq!(contradictory.futile_status(), FutileStatus::Undetermined);

    let cases = [
        (
            "drop_futile",
            drop_mv,
            FutileStatus::Futile,
            Some(0),
            DefenderUniqueness::Unique,
            false,
            Completeness::CompleteWithNotes,
        ),
        (
            "drop_not_futile",
            drop_mv,
            FutileStatus::NotFutile,
            Some(1),
            DefenderUniqueness::NotUnique,
            true,
            Completeness::Incomplete,
        ),
        (
            "drop_undetermined",
            drop_mv,
            FutileStatus::Undetermined,
            None,
            DefenderUniqueness::Undetermined,
            false,
            Completeness::Unknown,
        ),
        (
            "move_futile",
            move_mv,
            FutileStatus::Futile,
            Some(0),
            DefenderUniqueness::Unique,
            false,
            Completeness::CompleteWithNotes,
        ),
        (
            "move_not_futile",
            move_mv,
            FutileStatus::NotFutile,
            Some(1),
            DefenderUniqueness::NotUnique,
            true,
            Completeness::Incomplete,
        ),
        (
            "move_undetermined",
            move_mv,
            FutileStatus::Undetermined,
            None,
            DefenderUniqueness::Undetermined,
            false,
            Completeness::Unknown,
        ),
    ];

    for (label, mv, status, mate_in, expected_du, expected_defect, expected_nlo_comp) in cases {
        let (futile_interposition, futile_undetermined) = match status {
            FutileStatus::Futile => (true, false),
            FutileStatus::NotFutile => (false, false),
            FutileStatus::Undetermined => (false, true),
        };
        let alt = AlternativeVerdict {
            mv,
            verdict: Verdict::Yes,
            mate_in,
            futile_interposition,
            futile_undetermined,
        };
        assert_eq!(alt.futile_status(), status, "{label}");

        let analysis = LineAnalysis {
            line_valid: true,
            plies: vec![PlyAnalysis {
                ply: 2,
                attacker: false,
                chosen: Move::from_usi("1a1b").unwrap(),
                chosen_mate_in: Some(1),
                alternatives: vec![alt],
            }],
        };
        let du = defender_uniqueness(&analysis);
        assert_eq!(du, expected_du, "{label}");
        assert_eq!(
            composition_defender_uniqueness(&analysis),
            expected_du,
            "{label}"
        );

        let eq_vars = equal_length_variations(&analysis);
        if status == FutileStatus::NotFutile {
            assert_eq!(eq_vars, vec![(2, mv)], "{label}");
        } else {
            assert!(eq_vars.is_empty(), "{label}");
        }

        let flags = SakuiFlags {
            unique: true,
            defender_uniqueness: du,
            strict_unique: du == DefenderUniqueness::Unique,
            tsumekawari: false,
            final_move_yozume: false,
            yozume_undetermined: false,
            variations: true,
            surplus: false,
            surplus_undetermined: false,
        };

        // Under R_0 (DEFAULT): never Defect::NonLimitedDefence, always CompleteWithNotes.
        let (defects_r0, _) = classify_defects_with_ruleset(&flags, &ConventionRuleset::DEFAULT);
        assert!(defects_r0.is_empty(), "{label}");
        assert_eq!(
            classify_completeness_with_notes(
                &defects_r0,
                false,
                false,
                extra_conditions_undetermined(&ConventionRuleset::DEFAULT, du),
                true,
            ),
            Completeness::CompleteWithNotes,
            "{label}"
        );

        // Under non_limited_only: follows Predicate 2 -> Predicate 4 strictly.
        let (defects_nlo, _) = classify_defects_with_ruleset(&flags, &non_limited_only);
        assert_eq!(
            defects_nlo.contains(&Defect::NonLimitedDefence),
            expected_defect,
            "{label}"
        );
        assert_eq!(
            classify_completeness_with_notes(
                &defects_nlo,
                false,
                false,
                extra_conditions_undetermined(&non_limited_only, du),
                true,
            ),
            expected_nlo_comp,
            "{label}"
        );

        // Under STRICT_DEFENDER: Defect::NonLimitedDefence only if NotUnique;
        // otherwise Unknown (either because Undetermined or unchecked same_length_surplus).
        let (defects_sd, _) =
            classify_defects_with_ruleset(&flags, &ConventionRuleset::STRICT_DEFENDER);
        assert_eq!(
            defects_sd.contains(&Defect::NonLimitedDefence),
            expected_defect,
            "{label}"
        );
        let expected_sd_comp = if expected_defect {
            Completeness::Incomplete
        } else {
            Completeness::Unknown
        };
        assert_eq!(
            classify_completeness_with_notes(
                &defects_sd,
                false,
                false,
                extra_conditions_undetermined(&ConventionRuleset::STRICT_DEFENDER, du),
                true,
            ),
            expected_sd_comp,
            "{label}"
        );
    }

    // Cancellation during `nominal_remaining_controlled` must mark interposition
    // alternatives as `futile_undetermined: true` (never `NotFutile`).
    let board = Board::from_sfen("6Spk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let line = usi_line("5e5d 1a1b 2d1c");
    let stop = AtomicBool::new(true);
    let cancelled = analyze_line_controlled(&board, &line, 200_000, Some(1), Some(&stop), None);
    if cancelled.line_valid {
        let alt_2a2b = cancelled.plies[1]
            .alternatives
            .iter()
            .find(|a| a.mv.to_usi() == "2a2b")
            .expect("2a2b must be listed");
        assert_eq!(alt_2a2b.verdict, Verdict::Unknown);
        assert_eq!(alt_2a2b.futile_status(), FutileStatus::Undetermined);
        assert!(alt_2a2b.futile_undetermined);
    }
}

/// Issue #258 (P2-1 & Director Conditions #1/#2/#5/#6):
/// 1. Once at least one equal-length defender branch (`Hendo` or
///    `SameLengthSurplus`) is proven in the basic model (`BasicAllLegal`),
///    `basic_equal_length_detection()` MUST stay `Detected` even when other
///    branches are `Undetermined` and `inspection_completed == false`.
/// 2. If NO equal-length branch was found and inspection is incomplete (or a
///    branch stayed `Undetermined`), it MUST remain `Undetermined` (never
///    `NotDetected`).
/// 3. `Detected` + `!inspection_completed` coexists cleanly with `Completeness::Incomplete`
///    (when another defect is proven) and `Completeness::Unknown` (when only
///    `NonLimitedDefence` is requested and `U(x)` is `Undetermined`), and
///    normal vs controlled paths agree semantically while honouring shared
///    budget, `stop`, and `deadline`.
#[test]
fn issue258_p2_1_basic_detection_preserved_when_other_branch_incomplete() {
    let make_branch = |reply: &str, kind: DefenderBranchKind| DefenderBranchClassification {
        branch_ply: 1,
        reply: Move::from_usi(reply).unwrap(),
        composed_reply: Move::from_usi("1a1b").unwrap(),
        composed_total_plies: 3,
        eval: None,
        kind,
        witness_line: Vec::new(),
        terminal_attacker_hand: None,
    };

    // 1. Synthetic matrix: Hendo / SameLengthSurplus + Undetermined with inspection_completed=false.
    let hendo_partial = VariationClassificationReport {
        counting_model: CountingModel::BasicAllLegal,
        ruleset: ConventionRuleset::DEFAULT,
        composed_total_plies: 3,
        line_valid: true,
        model_supported: true,
        inspection_completed: false,
        defender_branches: vec![
            make_branch(
                "2a2b",
                DefenderBranchKind::Hendo {
                    is_final_composed_reply: true,
                    optimal_remaining_two: None,
                },
            ),
            make_branch("P*5e", DefenderBranchKind::Undetermined),
        ],
        in_variation_alt_mates: Vec::new(),
        one_step_henbetsu: Vec::new(),
        general_henbetsu: GeneralHenbetsuStatus::Unknown,
        undetermined_in_variation_attacker_checks: 0,
    };
    assert!(!hendo_partial.inspection_completed);
    assert!(!hendo_partial.all_defender_branches_determined());
    assert_eq!(
        hendo_partial.basic_equal_length_detection(),
        BasicEqualLengthDetection::Detected,
        "proven Hendo branch must preserve Detected even when another branch is Undetermined"
    );

    let surplus_partial = VariationClassificationReport {
        defender_branches: vec![
            make_branch("2a2b", DefenderBranchKind::SameLengthSurplus),
            make_branch("P*5e", DefenderBranchKind::Undetermined),
        ],
        ..hendo_partial.clone()
    };
    assert!(!surplus_partial.inspection_completed);
    assert!(!surplus_partial.all_defender_branches_determined());
    assert_eq!(
        surplus_partial.basic_equal_length_detection(),
        BasicEqualLengthDetection::Detected,
        "proven SameLengthSurplus branch must preserve Detected even when another branch is Undetermined"
    );

    let no_eq_partial = VariationClassificationReport {
        defender_branches: vec![
            make_branch(
                "2a1b",
                DefenderBranchKind::ShortVariation { surplus: false },
            ),
            make_branch("P*5e", DefenderBranchKind::Undetermined),
        ],
        ..hendo_partial.clone()
    };
    assert_eq!(
        no_eq_partial.basic_equal_length_detection(),
        BasicEqualLengthDetection::Undetermined,
        "absence must NOT be claimed when no equal-length branch was found and search is incomplete"
    );

    let invalid_line_report = VariationClassificationReport {
        line_valid: false,
        ..hendo_partial.clone()
    };
    assert_eq!(
        invalid_line_report.basic_equal_length_detection(),
        BasicEqualLengthDetection::Undetermined
    );

    let unsupported_model_report = VariationClassificationReport {
        model_supported: false,
        ..hendo_partial
    };
    assert_eq!(
        unsupported_model_report.basic_equal_length_detection(),
        BasicEqualLengthDetection::Undetermined
    );

    // 2. Real-board partial inspection (normal vs controlled + budget/stop/deadline):
    //    `6Spk` with White pawn in hand (`b p 1`): `2a2b` is proven `SameLengthSurplus`
    //    via fast 1-ply check `6f2b+` (0 df-pn nodes), while distant pawn drops
    //    stay `Undetermined` under `node_limit = 1, nr_budget = 1`.
    let partial_board = Board::from_sfen("6Spk/9/9/7GP/4P4/3B5/9/9/9 b p 1").unwrap();
    let partial_line = usi_line("5e5d 1a1b 2d1c");

    let vc_conv = classify_variations_with_options(
        &partial_board,
        &partial_line,
        1,
        1,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
    );
    let (vc_ctrl, usage_partial) = classify_variations_controlled_with_usage(
        &partial_board,
        &partial_line,
        1,
        1,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(1),
        None,
        None,
    );
    assert!(usage_partial <= 1);
    assert_eq!(vc_ctrl.defender_branches, vc_conv.defender_branches);
    assert_eq!(vc_ctrl.inspection_completed, vc_conv.inspection_completed);
    for (label, vc) in [("conv_partial", &vc_conv), ("ctrl_partial", &vc_ctrl)] {
        assert!(vc.line_valid && vc.model_supported, "{label}");
        assert!(!vc.inspection_completed, "{label}");
        assert!(!vc.all_defender_branches_determined(), "{label}");
        assert!(
            !vc.undetermined_defender_branches().is_empty(),
            "{label}: expected at least one Undetermined defender branch"
        );
        assert!(
            !vc.equal_length_branches().is_empty(),
            "{label}: expected 2a2b to be proven SameLengthSurplus"
        );
        assert_eq!(
            vc.basic_equal_length_detection(),
            BasicEqualLengthDetection::Detected,
            "{label}: partial search with proven equal-length branch must report Detected"
        );
    }

    // Full budget: normal vs controlled agree with inspection_completed == true.
    let vc_full_conv = classify_variations_with_options(
        &partial_board,
        &partial_line,
        100_000,
        40_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
    );
    let (vc_full_ctrl, usage_full) = classify_variations_controlled_with_usage(
        &partial_board,
        &partial_line,
        100_000,
        40_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(500_000),
        None,
        None,
    );
    assert!(usage_full <= 500_000);
    assert!(vc_full_conv.inspection_completed && vc_full_ctrl.inspection_completed);
    assert_eq!(
        vc_full_conv.basic_equal_length_detection(),
        BasicEqualLengthDetection::Detected
    );
    assert_eq!(
        vc_full_ctrl.basic_equal_length_detection(),
        vc_full_conv.basic_equal_length_detection()
    );
    assert_eq!(
        vc_full_ctrl.defender_branches,
        vc_full_conv.defender_branches
    );

    // Pre-cancelled stop and expired deadline must stop immediately with 0 nodes.
    let stop = Arc::new(AtomicBool::new(true));
    let (vc_stopped, usage_stopped) = classify_variations_controlled_with_usage(
        &partial_board,
        &partial_line,
        100_000,
        40_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(500_000),
        Some(stop),
        None,
    );
    assert_eq!(usage_stopped, 0);
    assert!(!vc_stopped.inspection_completed);
    assert_eq!(
        vc_stopped.basic_equal_length_detection(),
        BasicEqualLengthDetection::Undetermined
    );

    let past_deadline = Some(Instant::now() - Duration::from_secs(1));
    let (vc_expired, usage_expired) = classify_variations_controlled_with_usage(
        &partial_board,
        &partial_line,
        100_000,
        40_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(500_000),
        None,
        past_deadline,
    );
    assert_eq!(usage_expired, 0);
    assert!(!vc_expired.inspection_completed);
    assert_eq!(
        vc_expired.basic_equal_length_detection(),
        BasicEqualLengthDetection::Undetermined
    );

    // 3. Predicate separation, `Detected` + `Incomplete` coexistence, `Unknown`
    //    vs defect separation, and normal vs controlled `check_composition` parity.
    let board_6spk = Board::from_sfen("6Spk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let derived_6spk = match derive_sakui(&board_6spk, 100_000, 2_000_000) {
        DeriveOutcome::Derived(mut d) => {
            d.variation_classification = surplus_partial;
            d
        }
        other => panic!("expected Derived on 6Spk, got {other:?}"),
    };
    let nlo = non_limited_only_ruleset();
    for (label, ruleset) in [
        ("non_limited_only", &nlo),
        ("STRICT_DEFENDER", &ConventionRuleset::STRICT_DEFENDER),
    ] {
        let checked = classify_check_outcome(
            &board_6spk,
            DeriveOutcome::Derived(derived_6spk.clone()),
            ruleset,
        );
        assert_eq!(
            checked.basic_equal_length_variation,
            BasicEqualLengthDetection::Detected,
            "{label}"
        );
        assert!(
            !checked
                .variation_classification
                .as_ref()
                .unwrap()
                .inspection_completed,
            "{label}"
        );
        assert!(!checked.non_limited_defence, "{label}");
        assert!(
            checked.unverified.defender_uniqueness_undetermined,
            "{label}"
        );
        assert!(checked.defects.is_empty(), "{label}");
        assert_eq!(checked.completeness, Completeness::Unknown, "{label}");
    }

    // `Detected` + `!inspection_completed` coexisting with `Completeness::Incomplete`
    // via an independent proven defect (`Defect::SideSolution` under `STRICT`).
    let checked_strict = classify_check_outcome(
        &board_6spk,
        DeriveOutcome::Derived(derived_6spk),
        &ConventionRuleset::STRICT,
    );
    assert_eq!(
        checked_strict.basic_equal_length_variation,
        BasicEqualLengthDetection::Detected
    );
    assert!(
        !checked_strict
            .variation_classification
            .as_ref()
            .unwrap()
            .inspection_completed
    );
    assert!(!checked_strict.non_limited_defence);
    assert_eq!(checked_strict.defects, vec![Defect::SideSolution]);
    assert_eq!(checked_strict.completeness, Completeness::Incomplete);

    // Normal vs controlled `check_composition` parity on both `Incomplete`
    // (`NotFutile` 5c4c) and `Unknown` (`Undetermined` 6Spk) under `STRICT_DEFENDER`.
    let proven_nf_board =
        Board::from_sfen("9/2ppbpp2/2p1k1p2/2pp2p2/5P3/4SL3/3PRP3/9/9 b - 1").unwrap();
    let r_nf_conv = check_composition_with_ruleset(
        &proven_nf_board,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    let (r_nf_ctrl, usage_nf) = check_composition_with_control_and_usage(
        &proven_nf_board,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
        None,
        None,
    );
    assert!(usage_nf.total() <= 2_000_000);
    for (label, r) in [("nf_conv", &r_nf_conv), ("nf_ctrl", &r_nf_ctrl)] {
        assert_eq!(
            r.basic_equal_length_variation,
            BasicEqualLengthDetection::Detected,
            "{label}"
        );
        assert!(r.non_limited_defence, "{label}");
        assert!(!r.unverified.defender_uniqueness_undetermined, "{label}");
        assert_eq!(r.defects, vec![Defect::NonLimitedDefence], "{label}");
        assert_eq!(r.completeness, Completeness::Incomplete, "{label}");
    }

    let r_6spk_conv = check_composition_with_ruleset(
        &board_6spk,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    let (r_6spk_ctrl, usage_6spk) = check_composition_with_control_and_usage(
        &board_6spk,
        100_000,
        2_000_000,
        &ConventionRuleset::STRICT_DEFENDER,
        None,
        None,
    );
    assert!(usage_6spk.total() <= 2_000_000);
    for (label, r) in [("6spk_conv", &r_6spk_conv), ("6spk_ctrl", &r_6spk_ctrl)] {
        assert_eq!(
            r.basic_equal_length_variation,
            BasicEqualLengthDetection::Detected,
            "{label}"
        );
        assert!(!r.non_limited_defence, "{label}");
        assert!(r.unverified.defender_uniqueness_undetermined, "{label}");
        assert!(r.defects.is_empty(), "{label}");
        assert_eq!(r.completeness, Completeness::Unknown, "{label}");
    }
}
