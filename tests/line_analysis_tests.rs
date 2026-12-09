use rust_tsume::board::{Board, Move};
use rust_tsume::sakui::{analyze_line, Verdict};

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

#[test]
fn rejected_alternatives_are_explained_as_no() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let line = usi_line("G*5b");
    let analysis = analyze_line(&board, &line, 2_000_000);
    assert!(analysis.line_valid);
    assert_eq!(analysis.plies.len(), 1);
    assert!(analysis.plies[0].attacker);
    assert!(!analysis.plies[0].alternatives.is_empty());
    assert!(
        analysis.plies[0]
            .alternatives
            .iter()
            .all(|a| a.verdict != Verdict::Yes),
        "unexpected mating alternative: {:?}",
        analysis.plies[0].alternatives
    );
}

#[test]
fn ambiguous_first_move_is_visible_as_yes() {
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let analysis = analyze_line(&board, &usi_line("G*1b"), 2_000_000);
    assert!(analysis.line_valid);
    let yes: Vec<_> = analysis.plies[0]
        .alternatives
        .iter()
        .filter(|a| a.verdict == Verdict::Yes)
        .map(|a| a.mv.to_usi())
        .collect();
    assert_eq!(yes, vec!["G*2b".to_string()]);
}

#[test]
fn mudaai_appendix_does_not_make_the_longer_line_a_yes_alternative() {
    let board = Board::from_sfen("6G1k/4S4/9/8B/9/8R/9/9/K8 b p 1").unwrap();
    let analysis = analyze_line(&board, &usi_line("1d2c+ P*1e 1f1e"), 2_000_000);
    assert!(analysis.line_valid);
    let alt = analysis.plies[0]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "1d3b+")
        .expect("1d3b+ is a checking alternative");
    assert_ne!(alt.verdict, Verdict::Yes);
}

#[test]
fn renders_natural_language_and_marks_non_uniqueness() {
    use rust_tsume::sakui::render_analysis;
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let analysis = analyze_line(&board, &usi_line("G*1b"), 2_000_000);
    let text = render_analysis(&analysis);
    assert!(text.contains("ply 1 (attacker)"), "text: {text}");
    assert!(text.contains("alt G*2b"), "text: {text}");
    assert!(text.contains("non-unique"), "text: {text}");
}

#[test]
fn ambiguous_alternative_reports_continuation_length() {
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let analysis = analyze_line(&board, &usi_line("G*1b"), 2_000_000);
    let alt = analysis.plies[0]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "G*2b")
        .expect("G*2b alternative");
    assert_eq!(alt.verdict, Verdict::Yes);
    assert_eq!(alt.mate_in, Some(0), "the alternative move mates directly");
}

#[test]
fn equal_length_variations_compare_continuation_lengths() {
    use rust_tsume::sakui::{
        equal_length_variations, AlternativeVerdict, LineAnalysis, PlyAnalysis,
    };
    let chosen = Move::from_usi("P*1e").unwrap();
    let same = Move::from_usi("P*2e").unwrap();
    let longer = Move::from_usi("P*3e").unwrap();
    let futile = Move::from_usi("P*4e").unwrap();
    let analysis = LineAnalysis {
        line_valid: true,
        plies: vec![PlyAnalysis {
            ply: 2,
            attacker: false,
            chosen,
            chosen_mate_in: Some(2),
            alternatives: vec![
                AlternativeVerdict {
                    mv: same,
                    verdict: Verdict::Yes,
                    mate_in: Some(2),
                    futile_interposition: false,
                },
                AlternativeVerdict {
                    mv: longer,
                    verdict: Verdict::Yes,
                    mate_in: Some(4),
                    futile_interposition: false,
                },
                AlternativeVerdict {
                    mv: futile,
                    verdict: Verdict::Yes,
                    mate_in: Some(2),
                    futile_interposition: true,
                },
            ],
        }],
    };
    assert_eq!(equal_length_variations(&analysis), vec![(2, same)]);
}

#[test]
fn decider_overturn_futile_interposition_not_misclassified_as_not_unique() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, defender_uniqueness, equal_length_variations, verify_sakui_budgeted,
        AltBudgetPlan, DefenderUniqueness, DiscrepancyKind,
    };
    // z086 tail (plies 13..=15): 2f3f 2d3d L*3e.
    // At defender ply 2 (original ply 14), all 18 file-2 interpositions fail the
    // strict fast prover (No) and are overturned by the decider via REQ-002
    // futile-interposition folding (Yes, futile_interposition = true).
    let z086_root =
        Board::from_sfen("8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1").unwrap();
    let full_line =
        usi_line("3f2f N*3g 3h3g 3d2d N*1f 2d1d 3g3d 3b3d 1f2d 1d2d N*3f 3d3f 2f3f 2d3d L*3e");
    let mut tail_board = z086_root;
    for &mv in &full_line[..12] {
        tail_board = tail_board.apply(mv);
    }
    let tail_line = &full_line[12..];

    let plan = AltBudgetPlan::uniform(2_000);
    let sakui = verify_sakui_budgeted(&tail_board, tail_line, &plan);
    assert!(sakui.holds());
    let sakui_ply2 = &sakui.plies[1];
    assert_eq!(sakui_ply2.alternatives, 18);
    assert_eq!(sakui_ply2.discrepancies.len(), 18);
    assert!(sakui_ply2
        .discrepancies
        .iter()
        .all(|d| d.kind == DiscrepancyKind::FutileInterpositionFold));

    let analysis = analyze_line_budgeted(&tail_board, tail_line, &plan);
    assert!(analysis.line_valid);
    let ply2 = &analysis.plies[1];
    assert!(!ply2.attacker);
    assert_eq!(ply2.chosen_mate_in, Some(1));
    assert_eq!(ply2.alternatives.len(), 18);
    for a in &ply2.alternatives {
        assert_eq!(
            a.verdict,
            Verdict::Yes,
            "futile interposition {} must be overturned to Yes by decider",
            a.mv.to_usi()
        );
        assert!(
            a.futile_interposition,
            "futile interposition {} must be flagged futile_interposition=true",
            a.mv.to_usi()
        );
        assert_eq!(
            a.mate_in,
            Some(2),
            "decider-proven futile interposition {} must report nominal post-capture mate_in=Some(2), not None",
            a.mv.to_usi()
        );
    }
    assert!(
        equal_length_variations(&analysis).is_empty(),
        "futile interpositions must not appear in equal_length_variations"
    );
    assert_eq!(
        defender_uniqueness(&analysis),
        DefenderUniqueness::Unique,
        "futile interpositions must not be misclassified as NotUnique"
    );
}

#[test]
fn decider_yes_measures_nominal_mate_in_when_fast_prover_does_not_decide() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, defender_uniqueness, AltBudgetPlan, DeciderCascadeConfig,
        DefenderUniqueness, PlyBudget,
    };
    // Symmetric 3-ply mate with an equal-length non-futile defender variation:
    // 1. R*5c, 2. 5a6a (or symmetric 5a4a), 3. 6c6b (or 4c4b).
    // Starve fast_nodes to 1 so the fast prover cannot decide (returns Unknown),
    // while giving the decider enough pool to prove Yes and measure nominal mate_in.
    let board = Board::from_sfen("4k4/2P3P2/3G1G3/3L1L3/9/9/9/9/4K4 b R 1").unwrap();
    let line = usi_line("R*5c 5a6a 6c6b");
    let plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 1,
            decider_multiplier: 100_000,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
    };
    let analysis = analyze_line_budgeted(&board, &line, &plan);
    assert!(analysis.line_valid);
    let ply2 = &analysis.plies[1];
    assert!(!ply2.attacker);
    assert_eq!(ply2.chosen_mate_in, Some(1));
    assert!(
        !ply2.alternatives.is_empty(),
        "expected defender alternatives at ply 2"
    );
    let yes_alts: Vec<_> = ply2
        .alternatives
        .iter()
        .filter(|a| a.verdict == Verdict::Yes)
        .collect();
    assert!(
        !yes_alts.is_empty(),
        "decider must prove mating defender alternatives"
    );
    for a in &yes_alts {
        assert!(
            a.mate_in.is_some(),
            "decider-proven Yes alternative {} must have measured nominal mate_in, not None",
            a.mv.to_usi()
        );
    }
    assert_eq!(
        defender_uniqueness(&analysis),
        DefenderUniqueness::NotUnique
    );

    // Zero budget starves both fast prover and decider -> mate_in stays None,
    // every non-immediate-mate alternative stays Verdict::Unknown, and
    // defender_uniqueness stays honestly Undetermined.
    let zero = analyze_line(&board, &line, 0);
    assert!(zero.line_valid);
    assert_eq!(zero.plies[1].chosen_mate_in, None);
    // At ply 1 (attacker), immediate checkmate leaves (e.g. 6c5b) are terminal
    // `is_mated` checks that require 0 search nodes, while all non-mating
    // alternatives must stay Unknown.
    let ply1_unknown: Vec<_> = zero.plies[0]
        .alternatives
        .iter()
        .filter(|a| a.verdict == Verdict::Unknown)
        .collect();
    assert!(
        !ply1_unknown.is_empty(),
        "expected Unknown alternatives at zero-budget ply 1"
    );
    for a in &zero.plies[0].alternatives {
        if a.verdict == Verdict::Unknown {
            assert_eq!(a.mate_in, None);
        } else {
            assert_eq!(
                a.verdict,
                Verdict::Yes,
                "zero-budget ply 1 alt {} must not be decided No",
                a.mv.to_usi()
            );
            assert_eq!(a.mate_in, Some(0));
        }
    }
    // At ply 2 (defender), every alternative requires search and must stay Unknown.
    assert!(!zero.plies[1].alternatives.is_empty());
    for a in &zero.plies[1].alternatives {
        assert_eq!(
            a.verdict,
            Verdict::Unknown,
            "zero-budget ply 2 alt {} must be Verdict::Unknown",
            a.mv.to_usi()
        );
        assert_eq!(
            a.mate_in,
            None,
            "zero-budget ply 2 alt {} must have mate_in=None",
            a.mv.to_usi()
        );
    }
    assert_eq!(defender_uniqueness(&zero), DefenderUniqueness::Undetermined);
}

#[test]
fn interior_futile_interposition_measures_nominal_length_not_strict() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, defender_uniqueness, equal_length_variations, verify_sakui_budgeted,
        AltBudgetPlan, DeciderCascadeConfig, DefenderUniqueness, PlyBudget,
    };
    // 7-ply composed line (nominal remaining = 5 after ply 2):
    //   1. P*5b 2. 5a6a 3. 8e7c 4. 6a7a 5. 9e8c 6. 7a8b 7. 9d9c
    // At defender ply 2:
    // - Chosen defence 5a6a has strict = 5 and nominal = 5.
    // - Alternative defence 5a4a has strict = 5 (via interior futile
    //   interposition: 1d4d P*4b 4d4b+ 4a3a 1b2b) but nominal = 3!
    // Mixing strict and nominal scales would measure 5a4a as 5 and falsely
    // classify the line as NotUnique.
    let board = Board::from_sfen("p3k2p1/n1nl2p1G/4K2P1/GS6R/NN7/9/9/9/9 b Pp 1").unwrap();
    let line = usi_line("P*5b 5a6a 8e7c 6a7a 9e8c 7a8b 9d9c");
    let plan = AltBudgetPlan::uniform(100_000);

    let sakui = verify_sakui_budgeted(&board, &line, &plan);
    assert!(
        sakui.holds(),
        "composed line must be valid and complete: valid={} outcome={:?} ce={:?}",
        sakui.line_valid,
        sakui.outcome,
        sakui.counterexample
    );

    let analysis = analyze_line_budgeted(&board, &line, &plan);
    assert!(analysis.line_valid);
    let ply2 = &analysis.plies[1];
    assert!(!ply2.attacker);
    assert_eq!(ply2.chosen_mate_in, Some(5));
    let alt_4a = ply2
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "5a4a")
        .expect("5a4a must be a defender alternative at ply 2");
    assert_eq!(alt_4a.verdict, Verdict::Yes);
    assert!(!alt_4a.futile_interposition);
    assert_eq!(
        alt_4a.mate_in,
        Some(3),
        "5a4a must be measured on the nominal scale (3 plies), not the strict scale (5 plies)"
    );
    assert!(
        equal_length_variations(&analysis).is_empty(),
        "5a4a (nominal 3) must not be treated as equal-length to 5a6a (nominal 5)"
    );
    assert_eq!(defender_uniqueness(&analysis), DefenderUniqueness::Unique);

    // When the fast strict prover has enough budget to prove Verdict::Yes at
    // strict depth 5, but the nominal decider is starved (decider_multiplier=0):
    // - 5a6a has no interpositions anywhere in its refutation below 5, so its
    //   nominal length Some(5) is still soundly proved.
    // - 5a4a depends on an interior interposition (P*4b), so strict length 5
    //   must NOT be adopted as nominal length: mate_in stays None and
    //   defender_uniqueness stays honestly Undetermined.
    let starved_decider = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 100_000,
            decider_multiplier: 0,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
    };
    let starved = analyze_line_budgeted(&board, &line, &starved_decider);
    assert!(starved.line_valid);
    let starved_ply2 = &starved.plies[1];
    assert_eq!(starved_ply2.chosen_mate_in, Some(5));
    let starved_4a = starved_ply2
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "5a4a")
        .expect("5a4a alternative");
    assert_eq!(starved_4a.verdict, Verdict::Yes);
    assert_eq!(starved_4a.mate_in, None);
    assert_eq!(
        defender_uniqueness(&starved),
        DefenderUniqueness::Undetermined
    );
}

#[test]
fn fast_prover_and_decider_both_unknown_preserves_unknown_verdict() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, verify_sakui_budgeted, AltBudgetPlan, DeciderCascadeConfig,
        PlyBudget, SakuiOutcome,
    };
    // z123 ply 1 (9-ply line): fast_nodes=1 forces fast prover to Unknown,
    // and decider_multiplier=1 (pool=1) also starves the decider so the
    // candidate remains undecided.
    let board =
        Board::from_sfen("9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1").unwrap();
    let line = usi_line("B*9d G*8e G*5h 6g7g 7e7f 8e7f 8c8f+ 7f8f 5h6g");
    let starved_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 1,
            decider_multiplier: 1,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
    };
    let sakui = verify_sakui_budgeted(&board, &line, &starved_plan);
    assert_eq!(sakui.outcome, SakuiOutcome::Unknown);
    assert!(sakui.plies[0].unknown_alternatives > 0);

    let analysis = analyze_line_budgeted(&board, &line, &starved_plan);
    assert!(analysis.line_valid);
    let ply1 = &analysis.plies[0];
    let unknown_alts: Vec<_> = ply1
        .alternatives
        .iter()
        .filter(|a| a.verdict == Verdict::Unknown)
        .collect();
    assert_eq!(
        unknown_alts.len(),
        sakui.plies[0].unknown_alternatives,
        "analyze_line unknown count must match verify_sakui"
    );
    let target = ply1
        .alternatives
        .iter()
        .find(|a| a.verdict == Verdict::Unknown)
        .expect("at least one Unknown alternative at ply 1");
    assert_eq!(target.verdict, Verdict::Unknown);
    assert_eq!(target.mate_in, None);
}

#[test]
fn analyze_line_matches_verify_sakui_verdicts_on_representative_works() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, verify_sakui_budgeted, AltBudgetPlan, SakuiOutcome,
    };
    use std::collections::BTreeMap;

    // Build z123 5-ply tail (after B*9d G*8e G*5h 6g7g).
    let z123_root =
        Board::from_sfen("9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1").unwrap();
    let z123_full = usi_line("B*9d G*8e G*5h 6g7g 7e7f 8e7f 8c8f+ 7f8f 5h6g");
    let mut z123_tail_board = z123_root;
    for &mv in &z123_full[..4] {
        z123_tail_board = z123_tail_board.apply(mv);
    }

    let cases: [(&str, Board, Vec<Move>); 3] = [
        (
            "z076",
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap(),
            usi_line("7e7b+ 9d9g 7f7c"),
        ),
        (
            "midline_mudaai",
            Board::from_sfen("8k/9/9/6B2/6L2/9/9/9/7R1 b p 1").unwrap(),
            usi_line("2i1i 1a2a 3d1b+"),
        ),
        ("z123_tail", z123_tail_board, z123_full[4..].to_vec()),
    ];
    let plan = AltBudgetPlan::uniform(100_000);
    for (name, board, line) in cases {
        let sakui = verify_sakui_budgeted(&board, &line, &plan);
        let analysis = analyze_line_budgeted(&board, &line, &plan);
        assert_eq!(sakui.line_valid, analysis.line_valid, "{name} line_valid");
        assert!(sakui.holds(), "{name} expected Complete sakui");
        assert_eq!(sakui.plies.len(), analysis.plies.len(), "{name} ply count");

        // Build per-(ply, move) verdict map from analyze_line and verify every
        // individual alternative matches verify_sakui's authoritative verdict.
        let mut actual: BTreeMap<(usize, String), Verdict> = BTreeMap::new();
        for (sr, ap) in sakui.plies.iter().zip(analysis.plies.iter()) {
            assert_eq!(sr.ply, ap.ply, "{name} ply number");
            assert_eq!(
                sr.alternatives,
                ap.alternatives.len(),
                "{name} ply {} alt count",
                sr.ply
            );
            let expected_verdict = if sr.defender {
                Verdict::Yes
            } else {
                Verdict::No
            };
            for a in &ap.alternatives {
                let key = (ap.ply, a.mv.to_usi());
                assert!(
                    actual.insert(key.clone(), a.verdict).is_none(),
                    "{name} duplicate alternative {key:?}"
                );
                assert_eq!(
                    a.verdict, expected_verdict,
                    "{name} ply {} alt {} verdict mismatch",
                    ap.ply, key.1
                );
            }
            for d in &sr.discrepancies {
                let key = (sr.ply, d.mv.to_usi());
                assert_eq!(
                    actual.get(&key),
                    Some(&Verdict::Yes),
                    "{name} discrepancy {key:?} must be Verdict::Yes in analyze_line"
                );
            }
        }
    }

    // Mixed-verdict parity check (attacker ply with one Yes counterexample and
    // multiple No alternatives): verify exact per-(ply, move) agreement.
    let mixed_board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let mixed_line = usi_line("G*1b");
    let mixed_sakui = verify_sakui_budgeted(&mixed_board, &mixed_line, &plan);
    let mixed_analysis = analyze_line_budgeted(&mixed_board, &mixed_line, &plan);
    assert_eq!(mixed_sakui.outcome, SakuiOutcome::Incomplete);
    let ce = mixed_sakui
        .counterexample
        .expect("mixed case must report counterexample");
    assert_eq!(ce.ply, 1);
    assert_eq!(ce.mv.to_usi(), "G*2b");
    assert_eq!(mixed_sakui.plies[0].mating_alternatives, 1);
    assert_eq!(mixed_sakui.plies[0].unknown_alternatives, 0);
    for a in &mixed_analysis.plies[0].alternatives {
        let expected = if a.mv == ce.mv {
            Verdict::Yes
        } else {
            Verdict::No
        };
        assert_eq!(
            a.verdict,
            expected,
            "mixed case ply 1 alt {} verdict mismatch",
            a.mv.to_usi()
        );
    }
}
