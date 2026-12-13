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
                    futile_undetermined: false,
                },
                AlternativeVerdict {
                    mv: longer,
                    verdict: Verdict::Yes,
                    mate_in: Some(4),
                    futile_interposition: false,
                    futile_undetermined: false,
                },
                AlternativeVerdict {
                    mv: futile,
                    verdict: Verdict::Yes,
                    mate_in: Some(2),
                    futile_interposition: true,
                    futile_undetermined: false,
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
        total_node_budget: None,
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
        total_node_budget: None,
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
fn fast_proved_futile_interposition_excluded_from_equal_length_and_uniqueness() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, defender_uniqueness, equal_length_variations, verify_sakui_budgeted,
        AltBudgetPlan, DeciderCascadeConfig, DefenderUniqueness, PlyBudget,
    };
    // 3-ply line: 1. 2d1d 2. 1b2c 3. 3e2d
    // At defender ply 2 (remaining = 1):
    // - Chosen defence 1b2c has chosen_mate_in = Some(1) (3e2d#).
    // - Alternative defence P*1c is a geometric interposition whose checking
    //   capture 1d1c+ mates immediately (1 ply total), so the fast strict
    //   prover returns Verdict::Yes without consulting the decider.
    // Even with decider_multiplier = 0 (proving the fast prover produced Yes),
    // P*1c must be recognized as a futile interposition and excluded from
    // equal_length_variations / defender_uniqueness.
    let board = Board::from_sfen("7sl/6lpk/6n2/6lR1/6GN1/9/9/9/4K4 b p 1").unwrap();
    let line = usi_line("2d1d 1b2c 3e2d");

    let full_plan = AltBudgetPlan::uniform(100_000);
    let sakui = verify_sakui_budgeted(&board, &line, &full_plan);
    assert!(
        sakui.holds(),
        "precondition: composed line must be Complete, got {:?} (ce={:?})",
        sakui.outcome,
        sakui.counterexample
    );

    let fast_only_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 100_000,
            decider_multiplier: 0,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: None,
    };
    let analysis = analyze_line_budgeted(&board, &line, &fast_only_plan);
    assert!(analysis.line_valid);
    let ply2 = &analysis.plies[1];
    assert!(!ply2.attacker);
    assert_eq!(ply2.chosen_mate_in, Some(1));
    let inter = ply2
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "P*1c")
        .expect("P*1c must be a defender alternative at ply 2");
    assert_eq!(inter.verdict, Verdict::Yes);
    assert!(
        inter.futile_interposition,
        "fast-proved futile interposition P*1c must be flagged futile_interposition=true"
    );
    assert_eq!(inter.mate_in, Some(0));
    assert!(
        equal_length_variations(&analysis).is_empty(),
        "fast-proved futile interposition must not be classified as equal-length variation"
    );
    assert_eq!(defender_uniqueness(&analysis), DefenderUniqueness::Unique);
}

#[test]
fn fast_proved_interposition_with_undecided_collapse_stays_undetermined() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, defender_uniqueness, equal_length_variations, AltBudgetPlan,
        DeciderCascadeConfig, DefenderUniqueness, PlyBudget,
    };
    // 3-ply line: 1. L*1g 2. 1c2d 3. G*2e
    // At defender ply 2 (remaining = 1, nominal_at_parent = 2):
    // - Chosen defence 1c2d mates in 1 ply (G*2e#, protected by 3f Gold).
    // - Alternative defence P*1e is a geometric interposition:
    //   * Fast prover proves Verdict::Yes in 1 ply via the non-capture G*1d#
    //     (protected by 2f Knight).
    //   * Checking capture 1g1e (unpromoted Lance on rank 5) leaves defender
    //     with real evasion 1c2d (mates in 1) and interposition P*1d (no 1-ply
    //     mate strictly because 1e1d Lance does not attack 2d and G*2d is
    //     unprotected -> StrictOnlyNo).
    // With decider_multiplier = 0, collapse of P*1e via 1g1e cannot be decided:
    // P*1e must preserve Verdict::Yes, leave mate_in = None, and prevent
    // defender_uniqueness from claiming Unique or NotUnique (Undetermined).
    let board = Board::from_sfen("9/7sl/6lpk/6n2/6l2/6GN1/6s2/9/4K4 b GL2p 1").unwrap();
    let line = usi_line("L*1g 1c2d G*2e");

    let starved_collapse_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 100_000,
            decider_multiplier: 0,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: None,
    };
    let starved = analyze_line_budgeted(&board, &line, &starved_collapse_plan);
    assert!(starved.line_valid);
    let ply2 = &starved.plies[1];
    assert!(!ply2.attacker);
    assert_eq!(ply2.chosen_mate_in, Some(1));
    let inter = ply2
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "P*1e")
        .expect("P*1e must be a defender alternative at ply 2");
    assert_eq!(
        inter.verdict,
        Verdict::Yes,
        "fast-proved Verdict::Yes must be preserved even when collapse is undecided"
    );
    assert!(!inter.futile_interposition);
    assert_eq!(
        inter.mate_in, None,
        "undecided interposition collapse must leave mate_in=None"
    );
    assert!(
        !equal_length_variations(&starved)
            .iter()
            .any(|&(p, m)| p == 2 && m == inter.mv),
        "undecided interposition collapse must not be listed as equal-length variation"
    );
    assert_eq!(
        defender_uniqueness(&starved),
        DefenderUniqueness::Undetermined,
        "undecided interposition collapse must keep defender_uniqueness Undetermined"
    );

    // With decider budget available, collapse of P*1e is decided (not futile:
    // 1g1e P*1d does not mate within 2 nominal plies) and mate_in is measured.
    let decided = analyze_line_budgeted(&board, &line, &AltBudgetPlan::uniform(100_000));
    assert!(decided.line_valid);
    let decided_inter = decided.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "P*1e")
        .expect("P*1e alternative");
    assert_eq!(decided_inter.verdict, Verdict::Yes);
    assert!(decided_inter.mate_in.is_some());
}

#[test]
fn fast_prover_and_decider_both_unknown_preserves_unknown_verdict() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, verify_sakui_budgeted_with_candidates, AltBudgetPlan,
        DeciderCascadeConfig, PlyBudget, SakuiOutcome,
    };
    use std::collections::BTreeMap;

    // z123 ply 1 (9-ply line): fast_nodes=1 forces fast prover to Unknown,
    // and decider_multiplier=1 (pool=1) also starves the decider so specific
    // non-immediate-mate candidates remain undecided.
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
        total_node_budget: None,
    };
    let (sakui, sakui_candidates) =
        verify_sakui_budgeted_with_candidates(&board, &line, &starved_plan);
    assert_eq!(sakui.outcome, SakuiOutcome::Unknown);

    let analysis = analyze_line_budgeted(&board, &line, &starved_plan);
    assert!(analysis.line_valid);

    let expected_map: BTreeMap<(usize, String), Verdict> = sakui_candidates
        .into_iter()
        .map(|(ply, mv, v)| ((ply, mv.to_usi()), v))
        .collect();
    let actual_map: BTreeMap<(usize, String), Verdict> = analysis
        .plies
        .iter()
        .flat_map(|p| {
            p.alternatives
                .iter()
                .map(move |a| ((p.ply, a.mv.to_usi()), a.verdict))
        })
        .collect();
    assert_eq!(
        actual_map, expected_map,
        "per-(ply, move) verdicts under starved budget must match verify_sakui"
    );

    // Pin specific ply-1 candidates that are independently verified as
    // non-immediate checks and must stay Unknown (mate_in=None) when both fast
    // prover and decider are starved.
    let pinned_unknown_ply1 = ["G*5h", "B*5f", "8c6c+"];
    for mv_usi in pinned_unknown_ply1 {
        let alt = analysis.plies[0]
            .alternatives
            .iter()
            .find(|a| a.mv.to_usi() == mv_usi)
            .unwrap_or_else(|| panic!("expected ply-1 candidate {mv_usi}"));
        assert_eq!(
            alt.verdict,
            Verdict::Unknown,
            "pinned candidate {mv_usi} must be Unknown when both fast prover and decider starve"
        );
        assert_eq!(
            alt.mate_in, None,
            "pinned Unknown candidate {mv_usi} must have mate_in=None"
        );
        assert_eq!(
            expected_map.get(&(1, mv_usi.to_string())),
            Some(&Verdict::Unknown),
            "verify_sakui must also classify pinned candidate {mv_usi} as Unknown"
        );
    }
}

#[test]
fn analyze_line_matches_verify_sakui_verdicts_on_representative_works() {
    use rust_tsume::sakui::{
        analyze_line_budgeted, verify_sakui_budgeted_with_candidates, AltBudgetPlan,
        DeciderCascadeConfig, PlyBudget, SakuiOutcome,
    };
    use std::collections::BTreeMap;

    fn candidate_map_from_analysis(
        analysis: &rust_tsume::sakui::LineAnalysis,
    ) -> BTreeMap<(usize, String), Verdict> {
        let mut out = BTreeMap::new();
        for p in &analysis.plies {
            for a in &p.alternatives {
                let key = (p.ply, a.mv.to_usi());
                assert!(
                    out.insert(key.clone(), a.verdict).is_none(),
                    "duplicate alternative {key:?} in analyze_line"
                );
            }
        }
        out
    }

    fn candidate_map_from_sakui(
        candidates: Vec<(usize, Move, Verdict)>,
    ) -> BTreeMap<(usize, String), Verdict> {
        let mut out = BTreeMap::new();
        for (ply, mv, v) in candidates {
            let key = (ply, mv.to_usi());
            assert!(
                out.insert(key.clone(), v).is_none(),
                "duplicate alternative {key:?} in verify_sakui"
            );
        }
        out
    }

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
        let (sakui, sakui_candidates) = verify_sakui_budgeted_with_candidates(&board, &line, &plan);
        let analysis = analyze_line_budgeted(&board, &line, &plan);
        assert_eq!(sakui.line_valid, analysis.line_valid, "{name} line_valid");
        assert!(sakui.holds(), "{name} expected Complete sakui");
        assert_eq!(sakui.plies.len(), analysis.plies.len(), "{name} ply count");

        let expected = candidate_map_from_sakui(sakui_candidates);
        let actual = candidate_map_from_analysis(&analysis);
        assert_eq!(
            actual, expected,
            "{name}: per-(ply, move) verdicts must match verify_sakui"
        );
    }

    // Multi-Yes + multi-No mixed attacker-ply case: G*1b is chosen; G*2b, R*1b,
    // S*1b, S*2b, and B*2b all mate in 1 ply (Yes), while non-mating checks
    // (B*3c, B*4d, B*5e) are No. Comparing full per-(ply, move) maps against
    // both verify_sakui and explicit named expectations catches candidate swaps.
    let multi_mixed_board = Board::from_sfen("7nk/9/7PP/9/9/9/9/9/4K4 b GRSB 1").unwrap();
    let multi_mixed_line = usi_line("G*1b");
    let (multi_sakui, multi_sakui_candidates) =
        verify_sakui_budgeted_with_candidates(&multi_mixed_board, &multi_mixed_line, &plan);
    let multi_analysis = analyze_line_budgeted(&multi_mixed_board, &multi_mixed_line, &plan);
    assert_eq!(multi_sakui.outcome, SakuiOutcome::Incomplete);
    let multi_expected = candidate_map_from_sakui(multi_sakui_candidates);
    let multi_actual = candidate_map_from_analysis(&multi_analysis);
    assert_eq!(
        multi_actual, multi_expected,
        "multi-Yes/multi-No case must match verify_sakui per (ply, move)"
    );
    let expected_yes = ["G*2b", "R*1b", "S*1b", "S*2b", "B*2b"];
    let expected_no = ["B*3c", "B*4d", "B*5e"];
    for mv in expected_yes {
        assert_eq!(
            multi_actual.get(&(1, mv.to_string())),
            Some(&Verdict::Yes),
            "multi-mixed ply 1 alt {mv} must be Yes"
        );
    }
    for mv in expected_no {
        assert_eq!(
            multi_actual.get(&(1, mv.to_string())),
            Some(&Verdict::No),
            "multi-mixed ply 1 alt {mv} must be No"
        );
    }
    assert!(
        multi_actual
            .values()
            .filter(|&&v| v == Verdict::Yes)
            .count()
            >= 3
            && multi_actual.values().filter(|&&v| v == Verdict::No).count() >= 3,
        "multi-mixed case must contain multiple Yes and multiple No verdicts"
    );

    // Three-way mixed (Yes + No + Unknown) case:
    // Board: 3-ply line `R*5c 5a6a 6c6b` with fast_nodes=0, decider_multiplier=0
    // at ply 1 (so immediate mates 6c5b, 4c5b are Yes at 0 nodes, while
    // non-immediate checks R*5b, R*6a, R*4a stay Unknown) and full budget at
    // ply 2/3. All three verdicts (Yes, No, Unknown) coexist and must match
    // verify_sakui key-for-key.
    let tri_board = Board::from_sfen("4k4/2P3P2/3G1G3/3L1L3/9/9/9/9/4K4 b R 1").unwrap();
    let tri_line = usi_line("R*5c 5a6a 6c6b");
    let tri_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 100_000,
            decider_multiplier: 64,
        },
        per_ply: vec![(
            1,
            PlyBudget {
                fast_nodes: 0,
                decider_multiplier: 0,
            },
        )],
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: None,
    };
    let (tri_sakui, tri_sakui_candidates) =
        verify_sakui_budgeted_with_candidates(&tri_board, &tri_line, &tri_plan);
    let tri_analysis = analyze_line_budgeted(&tri_board, &tri_line, &tri_plan);
    assert_eq!(tri_sakui.outcome, SakuiOutcome::Incomplete);
    let tri_expected = candidate_map_from_sakui(tri_sakui_candidates);
    let tri_actual = candidate_map_from_analysis(&tri_analysis);
    assert_eq!(
        tri_actual, tri_expected,
        "three-way mixed case must match verify_sakui per (ply, move)"
    );
    // Pin explicit named candidates across Yes, Unknown, and No:
    assert_eq!(
        tri_actual.get(&(1, "6c5b".to_string())),
        Some(&Verdict::Yes)
    );
    assert_eq!(
        tri_actual.get(&(1, "4c5b".to_string())),
        Some(&Verdict::Yes)
    );
    assert_eq!(
        tri_actual.get(&(1, "R*5b".to_string())),
        Some(&Verdict::Unknown)
    );
    assert_eq!(
        tri_actual.get(&(1, "R*6a".to_string())),
        Some(&Verdict::Unknown)
    );
    assert_eq!(
        tri_actual.get(&(1, "R*4a".to_string())),
        Some(&Verdict::Unknown)
    );
    assert_eq!(
        tri_actual.get(&(2, "5a4a".to_string())),
        Some(&Verdict::Yes)
    );
    assert_eq!(
        tri_actual.get(&(3, "5c5a+".to_string())),
        Some(&Verdict::No)
    );
    assert_eq!(tri_actual.get(&(3, "5c5a".to_string())), Some(&Verdict::No));
}
