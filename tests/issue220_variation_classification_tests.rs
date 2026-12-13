//! Issue #220 acceptance and regression tests:
//! Evidence-backed variation classification (`変長`・`変同`・`同手数駒余り`・
//! `短手数変化`・`逃れ`・`変化内別詰`・`変別`) per Issue #222 §2・§3・§5.

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{check_composition_with_ruleset, Completeness};
use rust_tsume::convention::{
    AuthorIntentPolicy, ConventionNote, ConventionRuleset, SameLengthSurplusPolicy,
    VariableLengthPolicy,
};
use rust_tsume::movegen::is_mated;
use rust_tsume::sakui::{
    classify_variations, classify_variations_with_options, render_variation_classification,
    CountingModel, DefenderBranchKind, GeneralHenbetsuStatus, HenbetsuExceedance,
};

fn parse_line(usi: &str) -> Vec<Move> {
    usi.split_whitespace()
        .map(|s| Move::from_usi(s).unwrap_or_else(|| panic!("invalid USI move: {s}")))
        .collect()
}

fn apply_line(board: &Board, line: &[Move]) -> Board {
    line.iter().fold(board.clone(), |b, &mv| b.apply(mv))
}

#[test]
fn z010_ply13_separates_hencho_and_henbetsu_by_baseline() {
    // z010 root and 19-ply composed line; advance 12 plies to reach the 13th-ply
    // attacker position (7 plies remaining on the long branch `5i7g 7h7g ...`).
    let root =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let prefix12 = parse_line("3h4g 4f4g 6i5h 4g4f 5g6e S*5g 6h5g 5f5g+ S*4g 5g4g 5h5e 4f5e");
    assert_eq!(prefix12.len(), 12);
    let pos13 = apply_line(&root, &prefix12);

    // Baseline 1: long branch (7 plies: `5i7g 7h7g R*5f 5e6e 8i7g 6e7e G*7f`).
    let long_line = parse_line("5i7g 7h7g R*5f 5e6e 8i7g 6e7e G*7f");
    assert_eq!(long_line.len(), 7);

    let report_long = classify_variations(&pos13, &long_line, 200_000, 100_000);
    println!(
        "=== z010 ply13 (long baseline N=7) ===\n{}",
        render_variation_classification(&report_long)
    );
    assert!(report_long.line_valid);
    assert_eq!(report_long.composed_total_plies, 7);
    assert_eq!(report_long.counting_model, CountingModel::BasicAllLegal);
    assert_eq!(report_long.ruleset, ConventionRuleset::DEFAULT);
    assert!(
        report_long.all_defender_branches_determined(),
        "all defender branches on z010 ply13 must be determined"
    );

    // At branch_ply == 1 (after 5i7g), the short replies `5e6e` and `5e4f`
    // (2 plies incl. reply -> total 3 plies) must be classified as ShortVariation.
    let short_branch = report_long
        .defender_branches
        .iter()
        .find(|b| {
            b.branch_ply == 1
                && matches!(b.kind, DefenderBranchKind::ShortVariation { .. })
                && b.eval.is_some_and(|v| v.plies == 3)
        })
        .expect("must find 2-ply-remaining (total 3-ply) short variation at ply 2");
    assert_eq!(short_branch.witness_line.len(), 1);

    // Single check of the composed line must detect `変化内別詰` and `1回逸脱変別`
    // (with witness mating line) and prove `GeneralHenbetsuStatus::ProvenExists`.
    assert!(
        !report_long.in_variation_alt_mates.is_empty(),
        "must detect 変化内別詰 inside the short variations"
    );
    assert!(
        !report_long.one_step_henbetsu.is_empty(),
        "must detect 1回逸脱変別 on z010 ply13 in a single check"
    );
    assert_eq!(
        report_long.general_henbetsu,
        GeneralHenbetsuStatus::ProvenExists
    );
    let hb = report_long
        .one_step_henbetsu
        .iter()
        .find(|h| h.branch_ply == 1)
        .expect("must find 1-step henbetsu at ply 2 variation");
    assert!(
        !hb.witness_line.is_empty(),
        "henbetsu must carry a witness mating line"
    );
    let mut after_reply = pos13.apply(long_line[0]).apply(hb.defender_reply);
    for &mv in &hb.prefix_from_reply {
        after_reply = after_reply.apply(mv);
    }
    let leaf = apply_line(&after_reply, &hb.witness_line);
    assert!(
        is_mated(&leaf),
        "henbetsu witness line must end in checkmate"
    );

    // Baseline 2: switch baseline to the short branch (3 plies: `5i7g <short_reply> <mate1>`).
    // Now `7h7g` (6 plies incl. reply -> total 7 plies > N=3) must be classified as `変長` (Hencho).
    let short_line = vec![
        long_line[0],
        short_branch.reply,
        short_branch.witness_line[0],
    ];
    let report_short = classify_variations(&pos13, &short_line, 200_000, 100_000);
    println!(
        "=== z010 ply13 (short baseline N=3) ===\n{}",
        render_variation_classification(&report_short)
    );
    assert!(report_short.line_valid);
    assert_eq!(report_short.composed_total_plies, 3);
    assert!(report_short.all_defender_branches_determined());

    let mv_7h7g = Move::from_usi("7h7g").unwrap();
    let hencho_7h7g = report_short
        .defender_branches
        .iter()
        .find(|b| b.branch_ply == 1 && b.reply == mv_7h7g)
        .expect("must classify 7h7g as defender alternative at ply 2");
    assert!(
        matches!(
            hencho_7h7g.kind,
            DefenderBranchKind::Hencho {
                two_ply_longer: false,
                ..
            }
        ),
        "7h7g must be Hencho (7 plies vs N=3, not 2-ply-longer), got {:?}",
        hencho_7h7g.kind
    );
    assert_eq!(
        hencho_7h7g.eval.map(|v| v.plies),
        Some(7),
        "7h7g must evaluate to 7 total plies (1 + 6)"
    );
    assert_eq!(
        hencho_7h7g.witness_line.len(),
        5,
        "witness line after 7h7g must be 5 plies"
    );
    let hencho_leaf = apply_line(
        &pos13.apply(long_line[0]).apply(mv_7h7g),
        &hencho_7h7g.witness_line,
    );
    assert!(
        is_mated(&hencho_leaf),
        "hencho witness line must end in mate"
    );
}

#[test]
fn z123_ply2_separates_ten_non_short_replies_with_terminal_surplus_evidence() {
    let board =
        Board::from_sfen("9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1").unwrap();
    let line = parse_line("B*9d G*8e G*5h 6g7g 7e7f 8e7f 8c8f+ 7f8f 5h6g");
    assert_eq!(line.len(), 9);

    let report = classify_variations(&board, &line, 200_000, 100_000);
    println!(
        "=== z123 (N=9) ===\n{}",
        render_variation_classification(&report)
    );
    assert!(report.line_valid);
    assert_eq!(report.composed_total_plies, 9);
    assert!(report.all_defender_branches_determined());

    // Under #222 §2 basic all-legal counting on z123 ply 2 (N=9, composed reply G*8e):
    // - 6 alternative replies (`5d9d`, `P*7f`, `L*7f`, `N*7f`, `S*7f`, `G*7f`) evaluate
    //   to exact `(9, 0)` -> `SameLengthSurplus`.
    // - 4 alternative interpositions on 8e (`P*8e`, `L*8e`, `N*8e`, `S*8e`) allow a 2-ply
    //   futile interposition `P*7f 8e7f` under basic all-legal counting, so they evaluate to
    //   `(11, 0)` -> `Hencho { surplus: true, two_ply_longer: true }` (9 plies modulo mudaai).
    // Together these account for all 10 non-short replies at ply 2, all ending with surplus
    // pieces in the attacker's hand (0 clean `Hendo` replies at ply 2).
    let ply2_same_len_surplus: Vec<_> = report
        .defender_branches
        .iter()
        .filter(|b| b.branch_ply == 1 && matches!(b.kind, DefenderBranchKind::SameLengthSurplus))
        .collect();
    let ply2_two_ply_hencho: Vec<_> = report
        .defender_branches
        .iter()
        .filter(|b| {
            b.branch_ply == 1
                && matches!(
                    b.kind,
                    DefenderBranchKind::Hencho {
                        surplus: true,
                        two_ply_longer: true,
                    }
                )
        })
        .collect();
    let ply2_hendo_count = report
        .defender_branches
        .iter()
        .filter(|b| b.branch_ply == 1 && matches!(b.kind, DefenderBranchKind::Hendo { .. }))
        .count();
    assert_eq!(ply2_same_len_surplus.len(), 6);
    assert_eq!(ply2_two_ply_hencho.len(), 4);
    assert_eq!(ply2_same_len_surplus.len() + ply2_two_ply_hencho.len(), 10);
    assert_eq!(ply2_hendo_count, 0);

    for b in ply2_same_len_surplus.iter().chain(&ply2_two_ply_hencho) {
        let hand = b
            .terminal_attacker_hand
            .expect("branch must record terminal attacker hand");
        assert!(
            hand.iter().any(|&c| c > 0),
            "reply {} must have non-empty terminal hand",
            b.reply.to_usi()
        );
    }
}

#[test]
fn contrast_same_length_clean_hendo_vs_same_length_surplus_and_attributes() {
    // Symmetric 3-ply Hendo position: 5c is defended by 5d P, so after `S*5b`,
    // both `5a4b -> G*3b` and `5a6b -> G*7b` mate in 3 with empty hand.
    let hendo_board = Board::from_sfen("2n1k1n2/9/2PpPpP2/4P4/9/9/9/9/9 b SG 1").unwrap();
    let hendo_line = parse_line("S*5b 5a4b G*3b");
    let r_hendo = classify_variations(&hendo_board, &hendo_line, 50_000, 50_000);
    assert!(r_hendo.line_valid);
    assert!(r_hendo.all_defender_branches_determined());
    let alt_6b = r_hendo
        .defender_branches
        .iter()
        .find(|b| b.reply == Move::from_usi("5a6b").unwrap())
        .expect("5a6b must be classified");
    assert_eq!(
        alt_6b.kind,
        DefenderBranchKind::Hendo {
            is_final_composed_reply: true,
            optimal_remaining_two: Some(true),
        },
        "final 3-ply clean equal-length reply must be Hendo with both sub-attributes true"
    );
    assert_eq!(alt_6b.terminal_attacker_hand, Some([0; 7]));

    // Contrast: replace 7c P with 7b p + 8c B + 7d R so `5a4b -> G*3b` still mates cleanly,
    // while `5a6b -> 7d7b+` mates in 3 with G + P remaining in hand (`SameLengthSurplus`).
    let surplus_board = Board::from_sfen("2n1k1n2/2p6/1B1pPpP2/2R1P4/9/9/9/9/9 b SG 1").unwrap();
    let r_surplus = classify_variations(&surplus_board, &hendo_line, 50_000, 50_000);
    assert!(r_surplus.line_valid);
    assert!(r_surplus.all_defender_branches_determined());
    let alt_6b_surplus = r_surplus
        .defender_branches
        .iter()
        .find(|b| b.reply == Move::from_usi("5a6b").unwrap())
        .expect("5a6b must be classified");
    assert_eq!(
        alt_6b_surplus.kind,
        DefenderBranchKind::SameLengthSurplus,
        "equal-length reply with surplus attacker hand must be SameLengthSurplus, got {:?}",
        alt_6b_surplus.kind
    );
    let hand = alt_6b_surplus
        .terminal_attacker_hand
        .expect("SameLengthSurplus must record terminal hand");
    assert!(
        hand.iter().any(|&c| c > 0),
        "SameLengthSurplus terminal hand must be non-empty"
    );
    let rendered_hendo = render_variation_classification(&r_hendo);
    assert!(rendered_hendo.contains("is_final_composed_reply=true"));
    assert!(rendered_hendo.contains("optimal_remaining_two=true"));
    assert!(rendered_hendo.contains("defender_branches_undetermined=0"));
    assert!(rendered_hendo.contains("undetermined_in_variation_attacker_checks=0"));

    let rendered = render_variation_classification(&r_surplus);
    assert!(rendered.contains("counting_model=basic-all-legal@issue222-sec2"));
    assert!(rendered.contains("model_supported=true inspection_completed=true"));
    assert!(rendered.contains("same_length_surplus"));
    assert!(rendered.contains("hand=["));
}

#[test]
fn escape_undetermined_non_basic_model_and_general_henbetsu_unknown_contract() {
    // 1. Escape branch: composed line `S*5b 5a4b G*3b` mates along the line,
    //    but the alternative defence `5a6b` escapes mate (`Escape`).
    let esc_board = Board::from_sfen("4k1n2/9/4PpP2/4P4/9/9/9/9/9 b SG 1").unwrap();
    let esc_line = parse_line("S*5b 5a4b G*3b");
    let r_esc = classify_variations(&esc_board, &esc_line, 50_000, 50_000);
    assert!(r_esc.line_valid);
    assert!(
        !r_esc.escape_branches().is_empty(),
        "must classify escaping defender reply as Escape"
    );

    // 2. General 変別 must report Unknown (never "absent") when no 1-step henbetsu is found.
    let hendo_board = Board::from_sfen("2n1k1n2/9/2PpPpP2/4P4/9/9/9/9/9 b SG 1").unwrap();
    let hendo_line = parse_line("S*5b 5a4b G*3b");
    let r_no_hb = classify_variations(&hendo_board, &hendo_line, 50_000, 50_000);
    assert!(r_no_hb.one_step_henbetsu.is_empty());
    assert_eq!(r_no_hb.general_henbetsu, GeneralHenbetsuStatus::Unknown);

    // 3. Zero budget -> Undetermined (never fabricates a verdict).
    let r_zero = classify_variations(&hendo_board, &hendo_line, 0, 0);
    assert!(r_zero.line_valid);
    assert!(!r_zero.all_defender_branches_determined());
    assert_eq!(r_zero.undetermined_defender_branches().len(), 1);
    assert_eq!(r_zero.general_henbetsu, GeneralHenbetsuStatus::Unknown);

    // 4. Non-basic mudaai counting models (#222 §4) stay conservatively Undetermined
    //    and never conflate BasicAllLegal verdicts with mudaai-excluded semantics.
    for model in [
        CountingModel::MudaaiBranchExclusion,
        CountingModel::MudaaiZeroCost,
    ] {
        let r_mudaai = classify_variations_with_options(
            &hendo_board,
            &hendo_line,
            50_000,
            50_000,
            model,
            &ConventionRuleset::DEFAULT,
        );
        assert_eq!(r_mudaai.counting_model, model);
        assert!(!r_mudaai.all_defender_branches_determined());
        assert_eq!(r_mudaai.undetermined_defender_branches().len(), 1);
        assert_eq!(r_mudaai.general_henbetsu, GeneralHenbetsuStatus::Unknown);
    }

    // 5. ConventionNote clearing vs retention under explicit VariableLengthPolicy
    //    on a multi-ply strict position (z010 ply13: real defender branches,
    //    0 SameLengthSurplus, 0 Hencho).
    let z010_root =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let prefix12 = parse_line("3h4g 4f4g 6i5h 4g4f 5g6e S*5g 6h5g 5f5g+ S*4g 5g4g 5h5e 4f5e");
    let pos13 = apply_line(&z010_root, &prefix12);
    let var_defect_ruleset = ConventionRuleset {
        id: "tsume-convention-var-defect",
        version: "0.1.0-test",
        same_length_surplus_hand: SameLengthSurplusPolicy::Defect,
        variable_length_defence: VariableLengthPolicy::Defect,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
        ..ConventionRuleset::DEFAULT
    };
    let checked = check_composition_with_ruleset(&pos13, 200_000, 200_000, &var_defect_ruleset);
    let vc_checked = checked
        .variation_classification
        .as_ref()
        .expect("z010 ply13 must populate variation classification");
    assert!(!vc_checked.defender_branches.is_empty());
    assert!(vc_checked.all_defender_branches_determined());
    assert!(vc_checked.same_length_surplus_branches().is_empty());
    assert!(vc_checked.hencho_branches().is_empty());
    assert!(!checked
        .convention_notes
        .contains(&ConventionNote::VariableLengthNotChecked));
    assert!(!checked
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));

    // When starved (`alt_budget == 0`), defender branches stay Undetermined and
    // both NotChecked notes MUST remain present.
    let starved = check_composition_with_ruleset(&pos13, 200_000, 0, &var_defect_ruleset);
    assert!(starved
        .convention_notes
        .contains(&ConventionNote::VariableLengthNotChecked));
    assert!(starved
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));
}

#[test]
fn p1_1_basic_model_rejects_mudaai_nominal_line_ending() {
    // P1-1 regression: on z076, the derived 3-ply nominal line ends in mate
    // modulo mudaai (not strict checkmate `is_mated`). Under BasicAllLegal
    // (#222 §2), `classify_variations` MUST reject it (`line_valid == false`)
    // rather than adopting N=3 as the basic-model baseline.
    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let var_defect_ruleset = ConventionRuleset {
        id: "tsume-convention-var-defect",
        version: "0.1.0-test",
        same_length_surplus_hand: SameLengthSurplusPolicy::Defect,
        variable_length_defence: VariableLengthPolicy::Defect,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
        ..ConventionRuleset::DEFAULT
    };
    let checked = check_composition_with_ruleset(&z076, 200_000, 200_000, &var_defect_ruleset);
    let sol = checked.solution.as_ref().expect("z076 must solve");
    assert_eq!(sol.nominal_len, Some(3));
    assert_eq!(sol.proven_bound_strict, 9);
    let end_board = apply_line(&z076, &sol.line);
    assert!(
        !is_mated(&end_board),
        "z076 nominal line must not end in strict is_mated"
    );
    assert!(
        rust_tsume::mudaai::is_mate_modulo(&end_board),
        "z076 nominal line must end in mate modulo mudaai"
    );

    let direct = classify_variations(&z076, &sol.line, 200_000, 100_000);
    assert!(!direct.line_valid);
    assert!(direct.model_supported);
    assert!(!direct.inspection_completed);
    assert!(!direct.all_defender_branches_determined());
    assert!(direct.defender_branches.is_empty());

    // Consequently, check_composition must retain NotChecked notes on z076.
    assert!(checked
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));
    assert!(checked
        .convention_notes
        .contains(&ConventionNote::VariableLengthNotChecked));
}

#[test]
fn p1_2_detected_same_length_surplus_and_hencho_preserve_policy_signal() {
    let var_defect_ruleset = ConventionRuleset {
        id: "tsume-convention-var-defect",
        version: "0.1.0-test",
        same_length_surplus_hand: SameLengthSurplusPolicy::Defect,
        variable_length_defence: VariableLengthPolicy::Defect,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
        ..ConventionRuleset::DEFAULT
    };
    // 3-ply strict mate: `N*6c 5a4b G*3b` (clean), while `5a6b -> 7d7b+` mates
    // in 3 plies with `G + P` in hand (`SameLengthSurplus`).
    let surplus_board = Board::from_sfen("2bpkpn2/2p1p4/1B2ppP2/2R3L2/9/9/9/9/9 b GN 1").unwrap();
    let checked =
        check_composition_with_ruleset(&surplus_board, 200_000, 200_000, &var_defect_ruleset);
    let vc = checked
        .variation_classification
        .as_ref()
        .expect("variation classification present");
    assert!(vc.all_defender_branches_determined());
    assert!(!vc.same_length_surplus_branches().is_empty());
    assert!(vc.hencho_branches().is_empty());
    // Existing defect classification is preserved (no new Defect added for
    // SameLengthSurplus), while the convention note explicitly signals that
    // policy evaluation was not applied rather than dropping the signal.
    assert!(!checked
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));
    assert!(checked
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusDetectedPolicyNotApplied));
    assert!(!checked
        .convention_notes
        .contains(&ConventionNote::VariableLengthNotChecked));
    assert!(!checked
        .convention_notes
        .contains(&ConventionNote::VariableLengthDetectedPolicyNotApplied));
}

#[test]
fn p1_3_zero_alternative_replies_require_supported_model_and_positive_budget() {
    // 1-ply mate: zero defender plies / zero alternative defender replies.
    let mate1 = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let line1 = parse_line("G*5b");
    let var_defect_ruleset = ConventionRuleset {
        id: "tsume-convention-var-defect",
        version: "0.1.0-test",
        same_length_surplus_hand: SameLengthSurplusPolicy::Defect,
        variable_length_defence: VariableLengthPolicy::Defect,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
        ..ConventionRuleset::DEFAULT
    };

    // 1. Non-basic model with zero alternative replies must NOT be determined.
    for model in [
        CountingModel::MudaaiBranchExclusion,
        CountingModel::MudaaiZeroCost,
    ] {
        let r = classify_variations_with_options(
            &mate1,
            &line1,
            50_000,
            50_000,
            model,
            &var_defect_ruleset,
        );
        assert!(r.line_valid);
        assert!(r.defender_branches.is_empty());
        assert!(!r.model_supported);
        assert!(!r.inspection_completed);
        assert!(!r.all_defender_branches_determined());
    }

    // 2. Zero budget with zero alternative replies must NOT be determined.
    for (nl, nb) in [(0, 50_000), (50_000, 0), (0, 0)] {
        let r = classify_variations(&mate1, &line1, nl, nb);
        assert!(r.line_valid);
        assert!(r.defender_branches.is_empty());
        assert!(r.model_supported);
        assert!(!r.inspection_completed);
        assert!(!r.all_defender_branches_determined());
    }
    let starved = check_composition_with_ruleset(&mate1, 100_000, 0, &var_defect_ruleset);
    assert!(starved
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));
    assert!(starved
        .convention_notes
        .contains(&ConventionNote::VariableLengthNotChecked));

    // 3. Basic model + positive budget on 1-ply mate IS legitimately determined.
    let ok = check_composition_with_ruleset(&mate1, 100_000, 50_000, &var_defect_ruleset);
    let vc_ok = ok.variation_classification.as_ref().unwrap();
    assert!(vc_ok.all_defender_branches_determined());
    assert!(!ok
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));
    assert!(!ok
        .convention_notes
        .contains(&ConventionNote::VariableLengthNotChecked));
}

#[test]
fn p2_1_and_p2_2_render_includes_attributes_prefixes_and_clear_counter_scope() {
    // z010 ply13 long baseline (N=7): verify prefix=[...] and clear counter names.
    let root =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let prefix12 = parse_line("3h4g 4f4g 6i5h 4g4f 5g6e S*5g 6h5g 5f5g+ S*4g 5g4g 5h5e 4f5e");
    let pos13 = apply_line(&root, &prefix12);
    let long_line = parse_line("5i7g 7h7g R*5f 5e6e 8i7g 6e7e G*7f");
    let r_long = classify_variations(&pos13, &long_line, 200_000, 100_000);
    let rendered_long = render_variation_classification(&r_long);
    assert!(rendered_long.contains("prefix=["));
    assert!(rendered_long.contains("defender_branches_undetermined=0"));
    assert!(rendered_long.contains("undetermined_in_variation_attacker_checks="));
    assert!(!rendered_long.contains("undetermined_variation_checks="));

    // z010 ply13 short baseline (N=3): verify Hencho two_ply_longer=false is rendered.
    let short_branch = r_long
        .defender_branches
        .iter()
        .find(|b| {
            b.branch_ply == 1
                && matches!(b.kind, DefenderBranchKind::ShortVariation { .. })
                && b.eval.is_some_and(|v| v.plies == 3)
        })
        .unwrap();
    let short_line = vec![
        long_line[0],
        short_branch.reply,
        short_branch.witness_line[0],
    ];
    let r_short = classify_variations(&pos13, &short_line, 200_000, 100_000);
    let rendered_short = render_variation_classification(&r_short);
    assert!(rendered_short.contains("two_ply_longer=false"));
}

#[test]
fn henbetsu_alone_is_not_a_defect_but_undetermined_yozume_yields_unknown() {
    // Verify the #222 §3 / §5 contract under the completeness semantics
    // decided by the supervisor on 2026-12-13: "no defect was detected" and
    // "absence of defects was proven" are distinct. On z010 ply 13,
    // `check_composition` derives the 7-ply composed line (unique, no
    // main-line surplus, no equal-length defender variation) AND detects
    // `1回逸脱変別` inside short variations. 変別 alone is an allowed note,
    // never a defect, so `defects` stays empty; but the 余詰 check remains
    // undetermined at this budget (`unverified.yozume_undetermined`), so
    // completeness must be `Unknown`, not `CompleteWithNotes`:
    // CompleteWithNotes requires completeness itself to be proven (every
    // required item determined) with only allowed notes remaining. The
    // determined facts (変別 classification, empty defects) and the
    // undetermined item are all preserved in the result.
    // (This test previously expected CompleteWithNotes under the former
    // main-side semantics; it was updated as a specification change, not an
    // assertion relaxation.)
    let root =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let prefix12 = parse_line("3h4g 4f4g 6i5h 4g4f 5g6e S*5g 6h5g 5f5g+ S*4g 5g4g 5h5e 4f5e");
    let pos13 = apply_line(&root, &prefix12);

    let r = check_composition_with_ruleset(&pos13, 200_000, 200_000, &ConventionRuleset::DEFAULT);
    let vc = r
        .variation_classification
        .as_ref()
        .expect("variation classification must be present");
    assert!(
        !vc.one_step_henbetsu.is_empty(),
        "z010 ply13 must exhibit 1回逸脱変別 inside check_composition"
    );
    assert!(
        r.defects.is_empty(),
        "変別 alone must not produce any Defect; got {:?}",
        r.defects
    );
    assert!(
        r.unverified.yozume_undetermined,
        "the undetermined 余詰 item must be preserved in the result: {:?}",
        r.unverified
    );
    assert_eq!(r.completeness, Completeness::Unknown);

    // The same allowed-note situation with every required item determined
    // is CompleteWithNotes: 変別 is a note, not uncertainty.
    assert_eq!(
        rust_tsume::check::classify_completeness_with_notes(&[], false, false, false, true),
        Completeness::CompleteWithNotes
    );

    for h in &vc.one_step_henbetsu {
        assert!(matches!(
            h.exceedance,
            HenbetsuExceedance::EqualLengthNoSurplus
                | HenbetsuExceedance::LongerThanComposed { .. }
        ));
    }
}
