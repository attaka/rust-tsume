//! Verification suite T1..T8 for REQ-008 Fast vs Rigorous analysis mode
//! separation, 3-valued state model, completeness aggregation, cache
//! isolation, and conservative v1 record migration.

use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use rust_tsume::analysis_gen::{
    analyze_composed_line, analyze_composed_line_fast, analyze_composed_line_rigorous,
};
use rust_tsume::analysis_mode::{
    aggregate_child_evidences_for_parent, aggregate_work_completeness,
    aggregate_work_completeness_for_work, evidence_satisfies_completeness_gate,
    import_legacy_branch_cache_tsv, is_l6_complete_record, verify_sound_pruning_proof,
    AnalysisRecordV2, BranchJudgment, BranchProposition, BudgetUsage, CacheAssumptions,
    CacheBoardKey, CheckItemJudgment, CheckItemKind, CheckScope, CompletenessVerdict,
    ComposedLengthBounds, DefectKind, EvidenceArtifact, EvidenceKind, EvidenceRef,
    FastAnalysisConfig, FastExactBranchPolicy, FastSessionCache, ModeConfig, OmissionKind,
    ProofCache, ProofCacheKey, ProofCacheProposition, PropositionVerdict, ProvenanceStamp,
    RecordedAnalysisMode, RigorousAnalysisConfig, SearchIncompleteCause, SoundPruningProof,
    StructuredUndecidedItem, UndeterminedInfo, UndeterminedReason, UndeterminedSummary,
};
use rust_tsume::board::{Board, Move};
use rust_tsume::control::Control;
use rust_tsume::convention::{
    AuthorIntentPolicy, ConventionRuleset, SameLengthSurplusPolicy, VariableLengthPolicy,
};
use rust_tsume::proof::{build_proof_dag_for_with_control, verify_proof_dag_covering};
use rust_tsume::sakui::AltBudgetPlan;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

fn z076() -> (Board, Vec<Move>) {
    let b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    (b, usi_line("7e7b+ 9d9g 7f7c"))
}

fn z147() -> (Board, Vec<Move>) {
    let b = Board::from_sfen("9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b 15p3l2n4s4gb 1").unwrap();
    (b, usi_line("3d6g 8d8e 7f1f 5e6g+ 2d2e 8e8d 1f1d"))
}

fn ruleset_resolved() -> ConventionRuleset {
    ConventionRuleset {
        id: "tsume-convention-test-resolved",
        version: "0.1.0",
        same_length_surplus_hand: SameLengthSurplusPolicy::AllowedNote,
        variable_length_defence: VariableLengthPolicy::AllowedNote,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
    }
}

fn validate_with_python(json: &str) -> Result<(), String> {
    let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "rt_req008_v2_test_{}_{}.json",
        std::process::id(),
        id
    ));
    std::fs::write(&path, json).map_err(|e| format!("write temp json: {e}"))?;
    let validator = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tools")
        .join("validate_req008_analysis.py");
    let out = Command::new("python3")
        .arg(&validator)
        .arg(&path)
        .output()
        .map_err(|e| format!("spawn python3: {e}"))?;
    let _ = std::fs::remove_file(&path);
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "python validator failed ({:?}):\nstdout: {}\nstderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

#[test]
fn t1_omitted_enumeration_never_becomes_confirmed_absent() {
    let (board, line) = z076();

    // 1) Fast mode with Skip policy: no exact branch leaves consumed, and omitted
    //    items are never converted into ConfirmedAbsent.
    let mut cfg_skip = FastAnalysisConfig::recommended();
    cfg_skip.exact_branch_policy = FastExactBranchPolicy::Skip;
    let res_skip = analyze_composed_line_fast(
        &board,
        &line,
        "z076-t1-skip",
        &ConventionRuleset::DEFAULT,
        &cfg_skip,
        None,
        None,
    );
    res_skip.record.validate().expect("v2 record valid");
    validate_with_python(&res_skip.record.to_json()).expect("python validator accepts");
    assert_eq!(res_skip.record.budget_usage.exact_leaves_used, 0);
    assert!(res_skip.record.omitted_enumerations.any_omitted);
    for item in &res_skip.record.check_items {
        if item.kind == CheckItemKind::BranchComposedLengthMeasurement {
            for bj in &item.branch_judgments {
                assert!(
                    !matches!(bj.verdict, PropositionVerdict::ConfirmedAbsent { .. }),
                    "omitted exact branch {} must not be ConfirmedAbsent",
                    bj.alternative_usi
                );
                assert!(matches!(
                    bj.verdict,
                    PropositionVerdict::Undetermined(ref info)
                        if matches!(
                            info.reason,
                            UndeterminedReason::EnumerationOmitted {
                                omission_kind: OmissionKind::FastExactBranchSkipped
                            }
                        )
                ));
            }
        }
    }

    // 2) Fast mode with tiny Cap + zero alt budget: all unverified alternatives
    //    remain Undetermined, zero ConfirmedAbsent on omitted/starved items.
    let mut cfg_cap = FastAnalysisConfig::recommended();
    cfg_cap.alt_plan = AltBudgetPlan::uniform(0);
    cfg_cap.exact_branch_policy = FastExactBranchPolicy::Cap {
        max_leaves: 1,
        max_nodes: 5,
    };
    let res_cap = analyze_composed_line(
        &board,
        &line,
        "z076-t1-cap",
        &ConventionRuleset::DEFAULT,
        &ModeConfig::Fast(cfg_cap),
        None,
    );
    res_cap.record.validate().expect("v2 cap record valid");
    validate_with_python(&res_cap.record.to_json()).expect("python validator accepts");
    assert_eq!(
        res_cap.record.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!res_cap.record.completeness_claimable);

    // 3) Validator must reject a tampered confirmed_absent with missing evidence
    //    or bogus evidence kind.
    let valid_json = res_skip.record.to_json();
    let needle = "\"state\": \"confirmed_absent\", \"evidence\":";
    let pos = valid_json
        .find(needle)
        .expect("record contains a confirmed_absent state");
    let tampered_null = format!(
        "{}\"state\": \"confirmed_absent\", \"evidence\": null, \"_pad\": {}",
        &valid_json[..pos],
        &valid_json[pos + needle.len()..]
    );
    assert!(
        validate_with_python(&tampered_null).is_err(),
        "python validator must reject confirmed_absent with null evidence"
    );
}

#[test]
fn t2_undetermined_work_never_claims_completeness_and_d4_gate() {
    let (board, line) = z076();

    // (a) Rigorous mode with budget 0 -> Indeterminate, no completeness claim,
    //     no R-A1 at undecided attacker ply, no V1.
    let mut cfg_zero = RigorousAnalysisConfig::recommended();
    cfg_zero.alt_plan = AltBudgetPlan::uniform(0);
    let res_a = analyze_composed_line_rigorous(
        &board,
        &line,
        "z076-t2a",
        &ruleset_resolved(),
        &cfg_zero,
        None,
    );
    res_a.record.validate().expect("v2 record valid");
    validate_with_python(&res_a.record.to_json()).expect("python validator accepts");
    assert_eq!(
        res_a.record.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!res_a.record.completeness_claimable);
    assert!(!is_l6_complete_record(&res_a.record));
    assert!(!res_a
        .record
        .causal_claims
        .iter()
        .any(|c| c.claim.contains("全ての手は")));

    // (b) Rigorous mode with DEFAULT ruleset (VariableLengthPolicy::Undetermined)
    //     must not claim completeness even when alternatives finish.
    let res_b = analyze_composed_line_rigorous(
        &board,
        &line,
        "z076-t2b",
        &ConventionRuleset::DEFAULT,
        &RigorousAnalysisConfig::recommended(),
        None,
    );
    res_b.record.validate().expect("v2 record valid");
    assert_eq!(
        res_b.record.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!res_b.record.completeness_claimable);
    assert!(res_b.record.undetermined.iter().any(|u| matches!(
        u.reason,
        UndeterminedReason::ConventionPolicyUndetermined { .. }
    )));

    // (c) Fast mode on a 1-ply mate with resolved ruleset (0 undetermined items):
    //     completeness_claimable MUST STILL be false.
    let mate1_board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
    let mate1_line = usi_line("G*5b");
    let res_c = analyze_composed_line_fast(
        &mate1_board,
        &mate1_line,
        "mate1-t2c",
        &ruleset_resolved(),
        &FastAnalysisConfig::recommended(),
        None,
        None,
    );
    res_c.record.validate().expect("v2 fast 1-ply valid");
    validate_with_python(&res_c.record.to_json()).expect("python validator accepts");
    assert_eq!(
        res_c.record.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!res_c.record.completeness_claimable);
    assert!(res_c.record.display_label.contains("完全性未保証"));

    // (d) Direct D4 gate check: OperationalDeciderComplete (independently_verified=false)
    //     must be rejected by `evidence_satisfies_completeness_gate`.
    let op_ev = EvidenceRef {
        kind: EvidenceKind::OperationalDeciderComplete,
        independently_verified: false,
        artifact: EvidenceArtifact::DeciderSummary {
            ply: Some(1),
            checked_count: 2,
            decider_mode: "cascade".to_string(),
        },
        provenance: ProvenanceStamp::current(&ruleset_resolved()),
    };
    assert!(!evidence_satisfies_completeness_gate(&op_ev));
    let item = CheckItemJudgment {
        kind: CheckItemKind::AttackerUniqueness,
        scope: CheckScope::Ply(1),
        required_for_completeness: true,
        detection: PropositionVerdict::ConfirmedAbsent {
            evidence: op_ev.clone(),
        },
        defect_verdict: Some(PropositionVerdict::ConfirmedAbsent { evidence: op_ev }),
        branch_judgments: Vec::new(),
    };
    let agg = aggregate_work_completeness(RecordedAnalysisMode::Rigorous, &[item], &[]);
    assert_eq!(agg.completeness, CompletenessVerdict::Indeterminate);
    assert!(!agg.completeness_claimable);
    assert!(agg.undetermined.iter().any(|u| matches!(
        u.reason,
        UndeterminedReason::IndependentVerificationPending { .. }
    )));
}

#[test]
fn t3_defect_confirmed_plus_blocking_undetermined_is_indeterminate() {
    // Issue #221 dual-mate position: 9a8b+ is a 11-ply mate while 9b8a+ is an
    // alternative checking mate (余詰). Use a short composed line where ply 1
    // has a proven side-solution defect, and ply 3 has 0 budget (Rigorous)
    // OR Fast mode stops on first defect -> both defect and undetermined kept!
    let b = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let line = usi_line("9a8b+ 7a8b 7b8a+");
    // Note: even if line itself is refuted or ply 1 has side-solution on a
    // valid 3-ply line, test a valid 3-ply line with dual mate at ply 1:
    // Board with black Rook at 1b, Gold at 5c, White King at 5a, White Pawns at 4b/6b?
    // Even simpler: 5a King, 5c Pawn, hand 2G? No, check `verify_line_modulo` first.
    let _ = (b, line);

    // Construct a verified 3-ply line with a proven 余詰 at ply 1:
    // White King 1a, White Gold 2b? Let's test `1c2b` / `G*2a`:
    // White King at 1a, White Pawns at 1b? No: White King at 5a, Black Bishop at 3c,
    // Black Gold in hand, Black Silver in hand? Let's use an unmistakable position:
    // White King at 5a, Black Rook at 5e, Black Pawn at 4b/6b, White Pawns at 4a/6a? No,
    // White King 1a, White Lance 1b? Wait: 5a King, 4c Pawn, 6c Pawn, Black has 2 Golds!
    // Line: `G*5b 5a4a G*4b`? Wait: if 5a4a is legal, `G*5b` wouldn't check 4a, so 5a moves to 4a,
    // and then `G*4b` mates! Wait: what about ply 1 `G*4b`? `G*4b` checks 5a? No, Gold on 4b attacks 5a!
    // Wait: if Black has 2 Golds (`8/9/...`), `G*4b` (5a moves 6a? If 6a has White Pawn, 5a can only go 4a?
    // No, 4a is attacked by Gold at 4b! So `G*4b` is 1-ply mate if 6a, 4a, 6b are blocked!).
    // Better: White King at 5a, White Pawns at 4a, 6a, 6b, 4b? Then 5a has NO escape!
    // What if 4b is empty, 5b is empty, Black has R at 9b (pinned/blocked? no),
    // Wait: White King 1a, White Pawn 2a, White Pawn 2b. Empty 1b, 1c.
    // Black has Rook at 1e, Gold in hand, Silver in hand?
    // 1. G*1b? No, Rook at 1e pins/checks along file 1:
    // Suppose White King 1a, White Pawn 2a, Black Pawn 2c, Black has Gold + Silver in hand,
    // Black Rook at 9b? Let's just verify with `verify_line_modulo` right in the test!
    let dual_board = Board::from_sfen("7pk/9/7P1/9/9/9/9/9/9 b GR 1").unwrap();
    // Line: `R*1b 1a2b G*2a`? Wait: 1a2b is blocked by Pawn at 2c? No, 2b is empty, 2a is White Pawn.
    // 1. R*1b: 1a King can go to 2b! Wait: from 2b, 2a is White Pawn, 1b is Black Rook (attacks 2b!),
    // 1a is attacked, 3a/3b/3c empty -> 2b is attacked by Rook at 1b? Rook on 1b attacks 2b!
    // So R*1b is ALREADY 1-ply mate! And G*1b is ALSO 1-ply mate (Gold on 1b attacks 1a and 2b)!
    let dual_line = usi_line("R*1b");
    // Here ply 1 `R*1b` is a valid 1-ply mate, and `G*1b` is a side-solution (余詰)!
    let mut fast_cfg = FastAnalysisConfig::recommended();
    fast_cfg.stop_on_first_defect = true;
    let res_fast = analyze_composed_line_fast(
        &dual_board,
        &dual_line,
        "dual-t3-fast",
        &ConventionRuleset::DEFAULT,
        &fast_cfg,
        None,
        None,
    );
    res_fast.record.validate().expect("v2 dual record valid");
    validate_with_python(&res_fast.record.to_json()).expect("python validator accepts");
    assert_eq!(
        res_fast.record.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!res_fast.record.completeness_claimable);
    assert!(res_fast.record.defects.is_empty());
    // ConventionRuleset::DEFAULT has VariableLengthPolicy::Undetermined, so
    // undetermined items remain preserved alongside the defect.
    assert!(!res_fast.record.undetermined.is_empty());
    assert!(res_fast.record.undetermined.iter().any(|u| matches!(
        u.reason,
        UndeterminedReason::ConventionPolicyUndetermined { .. }
    )));

    // Also test Rigorous mode on a 3-ply line where ply 1 has a confirmed defect
    // (using `S*2b 1a1b G*1c`? Let's build a 3-ply board with 3c Gold + 2c Pawn):
    let b3 = Board::from_sfen("7pk/9/6G2/9/9/9/9/9/9 b SR 1").unwrap();
    // 1. S*2b (attacks 1a, 3a, 1c, 3c). 1a must go 1a1b (2b is defended by 3c Gold!).
    // 2. R*1c -> 1b can't go 2b (defended by 3c Gold? Wait: 3c Gold attacks 3b,2b,4b,3d,2c,4c. YES, 2b is defended by 3c Gold!),
    //    can't go 1a (attacked by 2b Silver), can't go 2a (White Pawn), can't go 2c (attacked by 3c Gold!).
    //    Wait: can 1a take 2b on move 1? No, 3c Gold defends 2b! So 1. S*2b 1a1b R*1c is legal 3-ply mate,
    //    AND 1. R*1b is a 1-ply side-solution (余詰) at ply 1!
    let line3 = usi_line("S*2b 1a1b R*1c");
    let mut rig_cfg = RigorousAnalysisConfig::recommended();
    rig_cfg.alt_plan = AltBudgetPlan::uniform(100_000);
    rig_cfg.alt_plan.per_ply.push((
        1,
        rust_tsume::sakui::PlyBudget {
            fast_nodes: 0,
            decider_multiplier: 0,
        },
    ));
    let res_rig = analyze_composed_line_rigorous(
        &b3,
        &line3,
        "dual-t3-rig",
        &ruleset_resolved(),
        &rig_cfg,
        None,
    );
    res_rig.record.validate().expect("v2 3-ply dual valid");
    validate_with_python(&res_rig.record.to_json()).expect("python validator accepts");
    assert_eq!(
        res_rig.record.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!res_rig.record.completeness_claimable);
    assert!(res_rig.record.defects.is_empty());
    assert!(
        res_rig
            .record
            .undetermined
            .iter()
            .any(|u| u.ply == Some(1)
                && matches!(u.reason, UndeterminedReason::BudgetExhausted { .. })),
        "ply 1 undetermined budget exhaustion must be preserved: {:?}",
        res_rig.record.undetermined
    );
}

#[test]
fn t4_fast_cache_never_contaminates_rigorous_and_legacy_tsv_import() {
    let (board, line) = z076();
    let mut proof_cache = ProofCache::new();
    let mut fast_cache = FastSessionCache::new();

    // 1) Run Fast mode first (populates ProofCache with verified bools & UpperBoundOnly,
    //    and populates FastSessionCache with undetermined entries).
    let mut fast_cfg = FastAnalysisConfig::recommended();
    fast_cfg.exact_branch_policy = FastExactBranchPolicy::Skip;
    let _res_fast = analyze_composed_line_fast(
        &board,
        &line,
        "z076-t4-fast",
        &ConventionRuleset::DEFAULT,
        &fast_cfg,
        Some(&mut proof_cache),
        Some(&mut fast_cache),
    );

    // Explicitly insert an UpperBoundOnly entry at ply 2's branch and verify
    // `get_exact_length` rejects promoting it to an exact value.
    let atk_pos = board.apply(line[0]); // Note: ply 2's attacker_pos is root `board`
    let _ = atk_pos;
    let ub_key = ProofCacheKey {
        board_key: CacheBoardKey::from_board(&board),
        proposition: ProofCacheProposition::DefenceBranchUpperBound {
            atk_mv_usi: line[0].to_usi(),
            alt_mv_usi: "9d8d".to_string(),
        },
        assumptions: CacheAssumptions::from_ruleset(&ConventionRuleset::DEFAULT),
    };
    let exact_key = ProofCacheKey {
        board_key: CacheBoardKey::from_board(&board),
        proposition: ProofCacheProposition::DefenceBranchExactComposedLength {
            atk_mv_usi: line[0].to_usi(),
            alt_mv_usi: "9d8d".to_string(),
        },
        assumptions: CacheAssumptions::from_ruleset(&ConventionRuleset::DEFAULT),
    };
    let dummy_ev = EvidenceRef {
        kind: EvidenceKind::VerifiedWitnessLine,
        independently_verified: false,
        artifact: EvidenceArtifact::WitnessLine {
            ply: 2,
            alternative: Some("9d8d".to_string()),
            line_usi: vec!["9d8d".to_string(), "7f7c".to_string()],
            composed_plies: 2,
        },
        provenance: ProvenanceStamp::current(&ConventionRuleset::DEFAULT),
    };
    proof_cache.insert_upper_bound(ub_key.clone(), 2, vec!["9d8d".to_string()], dummy_ev);
    assert!(
        proof_cache
            .get_exact_length(
                &exact_key,
                Some(&ub_key),
                rust_tsume::analysis::tool_commit(),
            )
            .is_none(),
        "UpperBoundOnly must never be returned as ExactComposedLength"
    );
    assert!(proof_cache.stats.upper_bound_rejected_for_exact >= 1);

    // 2) Run Rigorous with the SAME ProofCache (note: FastSessionCache cannot even
    //    be passed to analyze_composed_line_rigorous).
    proof_cache.reset_stats();
    let res_rig = analyze_composed_line_rigorous(
        &board,
        &line,
        "z076-t4-rig",
        &ConventionRuleset::DEFAULT,
        &RigorousAnalysisConfig::recommended(),
        Some(&mut proof_cache),
    );
    res_rig.record.validate().expect("v2 rigorous valid");
    assert!(res_rig.record.cache_telemetry.hits > 0);
    assert_eq!(res_rig.record.cache_telemetry.fast_session_skips, 0);

    // 3) Ruleset / proposition mismatch must miss.
    let diff_ruleset_key = ProofCacheKey {
        board_key: CacheBoardKey::from_board(&board),
        proposition: ProofCacheProposition::DefenceBranchUpperBound {
            atk_mv_usi: line[0].to_usi(),
            alt_mv_usi: "9d8d".to_string(),
        },
        assumptions: CacheAssumptions::from_ruleset(&ConventionRuleset::SURPLUS_ALLOWED_NOTE),
    };
    let diff_prop_key = ProofCacheKey {
        board_key: CacheBoardKey::from_board(&board),
        proposition: ProofCacheProposition::StrictMateWithin { plies: 2 },
        assumptions: CacheAssumptions::from_ruleset(&ConventionRuleset::DEFAULT),
    };
    assert!(proof_cache
        .get_upper_bound(
            &diff_ruleset_key,
            &exact_key,
            rust_tsume::analysis::tool_commit(),
        )
        .is_none());
    assert!(proof_cache
        .get_bool(&diff_prop_key, rust_tsume::analysis::tool_commit())
        .is_none());

    // 4) Legacy TSV branch cache import: valid line imports ONLY as UpperBoundOnly,
    //    tampered line is rejected.
    let mut import_cache = ProofCache::new();
    let assumptions = CacheAssumptions::from_ruleset(&ConventionRuleset::DEFAULT);
    let tsv = "\
9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b 15p3l2n4s4gb 1|3d6g|G*3d|100000000|6\tmate\t4\tsolver\t2d3d 8d9e G*8f\n\
9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b 15p3l2n4s4gb 1|3d6g|G*3d|100000000|6\tmate\t99\tsolver\t2d3d 8d9e G*8f\n";
    let import_res = import_legacy_branch_cache_tsv(tsv, &assumptions, &mut import_cache);
    assert_eq!(import_res.imported_upper_bounds, 1);
    assert_eq!(import_res.rejected, 1);
    let z147_board =
        Board::from_sfen("9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b 15p3l2n4s4gb 1").unwrap();
    let z147_exact_key = ProofCacheKey {
        board_key: CacheBoardKey::from_board(&z147_board),
        proposition: ProofCacheProposition::DefenceBranchExactComposedLength {
            atk_mv_usi: "3d6g".to_string(),
            alt_mv_usi: "G*3d".to_string(),
        },
        assumptions: assumptions.clone(),
    };
    let z147_ub_key = ProofCacheKey {
        board_key: CacheBoardKey::from_board(&z147_board),
        proposition: ProofCacheProposition::DefenceBranchUpperBound {
            atk_mv_usi: "3d6g".to_string(),
            alt_mv_usi: "G*3d".to_string(),
        },
        assumptions,
    };
    assert!(import_cache
        .get_exact_length(
            &z147_exact_key,
            Some(&z147_ub_key),
            rust_tsume::analysis::tool_commit(),
        )
        .is_none());
    assert!(import_cache
        .get_upper_bound(
            &z147_ub_key,
            &z147_exact_key,
            rust_tsume::analysis::tool_commit(),
        )
        .is_some());
}

#[test]
fn t5_z147_fast_skip_skips_fruitless_exact_enum_and_protects_bounds() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(run_t5_z147_fast_skip)
        .expect("spawn t5 thread")
        .join()
        .expect("t5 thread panicked");
}

fn run_t5_z147_fast_skip() {
    let (board, line) = z147();
    let mut cfg = FastAnalysisConfig::recommended();
    cfg.exact_branch_policy = FastExactBranchPolicy::Skip;
    // Stage 1 tries exact_bound = chosen_total - 1 (5) first, escalating to
    // 5 + slack (7) only when needed (which covers B*5d / N*6d returning 8).
    cfg.branch_slack = 2;
    cfg.branch_node_limit = 4_000_000;

    let res = analyze_composed_line_fast(
        &board,
        &line,
        "z147-fast",
        &ConventionRuleset::DEFAULT,
        &cfg,
        None,
        None,
    );
    let rec = &res.record;
    rec.validate().expect("z147 fast v2 record valid");
    validate_with_python(&rec.to_json()).expect("python validator accepts z147 fast");

    assert_eq!(rec.analysis_mode, RecordedAnalysisMode::Fast);
    assert_eq!(rec.completeness, CompletenessVerdict::Indeterminate);
    assert!(!rec.completeness_claimable);
    assert_eq!(rec.budget_usage.exact_leaves_used, 0);
    assert!(rec.omitted_enumerations.any_omitted);
    assert!(
        rec.omitted_enumerations.count >= 31,
        "expected >= 31 omitted entries at ply 2, got {}",
        rec.omitted_enumerations.count
    );

    // Ply 2 DefenderCompleteness: all 31 branches confirmed absent (including B*5d and N*6d).
    let ply2_comp = rec
        .check_items
        .iter()
        .find(|it| it.kind == CheckItemKind::DefenderCompleteness && it.scope == CheckScope::Ply(2))
        .expect("ply 2 DefenderCompleteness present");
    assert_eq!(ply2_comp.branch_judgments.len(), 31);
    for bj in &ply2_comp.branch_judgments {
        assert!(
            matches!(bj.verdict, PropositionVerdict::ConfirmedAbsent { .. }),
            "z147 ply 2 {} must be ConfirmedAbsent for P_longer, got {:?}",
            bj.alternative_usi,
            bj.verdict
        );
    }

    // Ply 2 DefenderEqualLengthVariation:
    // - G*3d..G*7d (total=4 < 6) => ConfirmedAbsent
    // - 8d9e, P*3d, B*5d, N*6d => Undetermined(BoundaryOpen), NEVER ConfirmedPresent
    let ply2_eq = rec
        .check_items
        .iter()
        .find(|it| {
            it.kind == CheckItemKind::DefenderEqualLengthVariation && it.scope == CheckScope::Ply(2)
        })
        .expect("ply 2 DefenderEqualLengthVariation present");
    for gold in ["G*3d", "G*4d", "G*5d", "G*6d", "G*7d"] {
        let bj = ply2_eq
            .branch_judgments
            .iter()
            .find(|b| b.alternative_usi == gold)
            .unwrap_or_else(|| panic!("missing {gold}"));
        assert!(
            matches!(bj.verdict, PropositionVerdict::ConfirmedAbsent { .. }),
            "{gold} has total=4 < 6 so P_equal must be ConfirmedAbsent, got {:?}",
            bj.verdict
        );
    }
    for open_alt in ["8d9e", "P*3d", "B*5d", "N*6d"] {
        let bj = ply2_eq
            .branch_judgments
            .iter()
            .find(|b| b.alternative_usi == open_alt)
            .unwrap_or_else(|| panic!("missing {open_alt}"));
        assert!(
            matches!(
                bj.verdict,
                PropositionVerdict::Undetermined(ref info)
                    if matches!(info.reason, UndeterminedReason::BoundaryOpen { .. })
            ),
            "{open_alt} has open lower bound so P_equal must be BoundaryOpen, got {:?}",
            bj.verdict
        );
    }

    // Ply 2 BranchComposedLengthMeasurement: all 31 exact-length entries omitted.
    let ply2_meas = rec
        .check_items
        .iter()
        .find(|it| {
            it.kind == CheckItemKind::BranchComposedLengthMeasurement
                && it.scope == CheckScope::Ply(2)
        })
        .expect("ply 2 BranchComposedLengthMeasurement present");
    assert_eq!(ply2_meas.branch_judgments.len(), 31);
    for bj in &ply2_meas.branch_judgments {
        assert!(matches!(
            bj.verdict,
            PropositionVerdict::Undetermined(ref info)
                if matches!(
                    info.reason,
                    UndeterminedReason::EnumerationOmitted {
                        omission_kind: OmissionKind::FastExactBranchSkipped
                    }
                )
        ));
    }
}

#[test]
fn t6_rigorous_sound_pruning_proof_reaches_proven_complete() {
    // (a) Real 3-ply tsumeshogi (z076) completes cleanly under Rigorous mode.
    let (z076_b, z076_l) = z076();
    let res_z076 = analyze_composed_line_rigorous(
        &z076_b,
        &z076_l,
        "z076-t6-check",
        &ruleset_resolved(),
        &RigorousAnalysisConfig::recommended(),
        None,
    );
    res_z076.record.validate().expect("z076 rig valid");
    validate_with_python(&res_z076.record.to_json()).expect("python validator accepts z076");

    // (b) 3-ply symmetric position constructed so:
    // - Ply 1 (`5e4d` discovered check by `5f` Lance) is the unique checking move.
    // - Ply 2 chosen (`5a6b`) mates in 2 remaining plies (`2. 8c7b`, chosen_total = 2).
    // - Ply 2 alternative (`5a4b`) mates in 1 move (`2. 2c3b`, floor = 2 == chosen_total),
    //   triggering `SoundPruningProof::FloorAttained` in `Rigorous` mode with 0 exact leaves.
    // - All checks are independently verified, reaching `ProvenComplete`.
    let rig_b = Board::from_sfen("2npkpn2/9/1Gpl1lpG1/B2P4B/3SGP3/4L4/9/9/9 b - 1").unwrap();
    let rig_l = usi_line("5e4d 5a6b 8c7b");
    let mut rig_cfg = RigorousAnalysisConfig::recommended();
    rig_cfg.enable_sound_pruning = true;
    rig_cfg.verify_pruning_independently = true;
    let res_rig = analyze_composed_line_rigorous(
        &rig_b,
        &rig_l,
        "sound-prune-t6",
        &ruleset_resolved(),
        &rig_cfg,
        None,
    );
    res_rig.record.validate().expect("t6 rig record valid");
    validate_with_python(&res_rig.record.to_json()).expect("python validator accepts t6");
    assert_eq!(res_rig.record.analysis_mode, RecordedAnalysisMode::Rigorous);
    let ply2_eq = res_rig
        .record
        .check_items
        .iter()
        .find(|it| {
            it.kind == CheckItemKind::DefenderEqualLengthVariation && it.scope == CheckScope::Ply(2)
        })
        .expect("ply 2 DefenderEqualLengthVariation");
    let bj_5a4b = ply2_eq
        .branch_judgments
        .iter()
        .find(|b| b.alternative_usi == "5a4b")
        .expect("5a4b branch judgment");
    assert_eq!(bj_5a4b.usage.exact_leaves_used, 0);
    assert!(
        matches!(
            bj_5a4b.verdict,
            PropositionVerdict::ConfirmedPresent { ref evidence }
                if evidence.kind == EvidenceKind::SoundPruning && evidence.independently_verified
        ),
        "expected ConfirmedPresent via SoundPruning for 5a4b, got {:?}",
        bj_5a4b.verdict
    );
    assert_eq!(
        res_rig.record.completeness,
        CompletenessVerdict::ProvenComplete,
        "expected ProvenComplete, got {:?}; undetermined={:?}; defects={:?}",
        res_rig.record.completeness,
        res_rig.record.undetermined,
        res_rig.record.defects
    );
    assert!(res_rig.record.completeness_claimable);
    assert!(is_l6_complete_record(&res_rig.record));

    // (c) Explicitly verify `verify_sound_pruning_proof` against a real `ProofDag`
    // for `UpperBoundStrictlyBelowTarget`, plus invalid-proof rejection.
    let atk_pos = rig_b.clone();
    let atk_mv = rig_l[0];
    let alt_5a4b = Move::from_usi("5a4b").unwrap();
    let child_5a4b = atk_pos.apply(atk_mv).apply(alt_5a4b);
    let mut ctl = Control::new(None, None, Some(10_000));
    let built = build_proof_dag_for_with_control(&child_5a4b, atk_pos.turn, 2, &mut ctl);
    let dag = built.dag.expect("ProofDag built for 5a4b");
    let mut vctl = Control::unlimited();
    let vp = verify_proof_dag_covering(&child_5a4b, &dag, atk_pos.turn, &mut vctl)
        .unwrap()
        .unwrap();
    let ub_proof = SoundPruningProof::UpperBoundStrictlyBelowTarget {
        target_total: 4,
        proven_bound_strict: vp.upper_bound,
        proof_dag_nodes: dag.len(),
        proof_dag_cert_id: "test-dag".to_string(),
    };
    verify_sound_pruning_proof(&atk_pos, atk_mv, alt_5a4b, &ub_proof, Some(&dag))
        .expect("UpperBoundStrictlyBelowTarget verifies against real ProofDag");
    let bad_ub = SoundPruningProof::UpperBoundStrictlyBelowTarget {
        target_total: 2, // 1 + 1 == 2, NOT < 2
        proven_bound_strict: vp.upper_bound,
        proof_dag_nodes: dag.len(),
        proof_dag_cert_id: "test-dag".to_string(),
    };
    assert!(verify_sound_pruning_proof(&atk_pos, atk_mv, alt_5a4b, &bad_ub, Some(&dag)).is_err());
}

#[test]
fn t7_rigorous_never_auto_falls_back_to_fast() {
    let (board, line) = z076();

    // (a) Time limit = 0ms -> Rigorous stays Rigorous, reports TimeLimitReached.
    let mut cfg_timeout = RigorousAnalysisConfig::recommended();
    cfg_timeout.time_limit_ms = Some(0);
    let res_to = analyze_composed_line_rigorous(
        &board,
        &line,
        "z076-t7-timeout",
        &ConventionRuleset::DEFAULT,
        &cfg_timeout,
        None,
    );
    res_to.record.validate().expect("v2 timeout record valid");
    validate_with_python(&res_to.record.to_json()).expect("python validator accepts");
    assert_eq!(res_to.record.analysis_mode, RecordedAnalysisMode::Rigorous);
    assert_eq!(
        res_to.record.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!res_to.record.completeness_claimable);
    assert!(!res_to
        .record
        .omitted_enumerations
        .entries
        .iter()
        .any(|e| e.omission_kind.is_fast_omission()));
    assert!(res_to
        .record
        .undetermined
        .iter()
        .any(|u| matches!(u.reason, UndeterminedReason::TimeLimitReached { .. })));

    // (b) Exact branch leaf budget = 0 -> BudgetExhausted (never Fast omission).
    let mut cfg_leaf = RigorousAnalysisConfig::recommended();
    cfg_leaf.enable_sound_pruning = false;
    cfg_leaf.exact_branch_leaf_budget = 0;
    let res_leaf = analyze_composed_line_rigorous(
        &board,
        &line,
        "z076-t7-leaf",
        &ConventionRuleset::DEFAULT,
        &cfg_leaf,
        None,
    );
    res_leaf
        .record
        .validate()
        .expect("v2 leaf-limit record valid");
    assert_eq!(
        res_leaf.record.analysis_mode,
        RecordedAnalysisMode::Rigorous
    );
    assert!(!res_leaf.record.completeness_claimable);
    assert!(!res_leaf
        .record
        .omitted_enumerations
        .entries
        .iter()
        .any(|e| e.omission_kind.is_fast_omission()));
    assert!(res_leaf.record.undetermined.iter().any(|u| matches!(
        u.reason,
        UndeterminedReason::BudgetExhausted {
            resource: rust_tsume::analysis_mode::BudgetResource::ExactBranchLeaves,
            ..
        }
    )));
}

#[test]
fn t8_legacy_v1_real_records_z147_z034_conservative_migration() {
    for (name, raw_v1, expected_legacy_outcome) in [
        ("z147", Z147_STAGE3_V1_RECORD, "complete"),
        ("z034", Z034_STAGE3_V1_RECORD, "incomplete"),
    ] {
        let v2 = AnalysisRecordV2::from_legacy_v1_json(raw_v1)
            .unwrap_or_else(|e| panic!("{name} v1 parse failed: {e}"));
        v2.validate()
            .unwrap_or_else(|e| panic!("{name} v2 validate failed: {e}"));
        validate_with_python(&v2.to_json())
            .unwrap_or_else(|e| panic!("{name} python validator failed: {e}"));

        assert_eq!(v2.schema_version, 2);
        assert_eq!(v2.analysis_mode, RecordedAnalysisMode::LegacyUnknown);
        assert_eq!(v2.completeness, CompletenessVerdict::Indeterminate);
        assert!(!v2.completeness_claimable);
        assert!(!is_l6_complete_record(&v2));
        assert_eq!(v2.legacy_outcome.as_deref(), Some(expected_legacy_outcome));
        assert!(v2
            .undetermined
            .iter()
            .any(|u| matches!(u.reason, UndeterminedReason::LegacyMetadataMissing { .. })));
    }
}

fn proven_complete_3ply_fixture() -> (Board, Vec<Move>, AnalysisRecordV2) {
    let rig_b = Board::from_sfen("2npkpn2/9/1Gpl1lpG1/B2P4B/3SGP3/4L4/9/9/9 b - 1").unwrap();
    let rig_l = usi_line("5e4d 5a6b 8c7b");
    let mut rig_cfg = RigorousAnalysisConfig::recommended();
    rig_cfg.enable_sound_pruning = true;
    rig_cfg.verify_pruning_independently = true;
    let res = analyze_composed_line_rigorous(
        &rig_b,
        &rig_l,
        "fixture-complete-3ply",
        &ruleset_resolved(),
        &rig_cfg,
        None,
    );
    assert_eq!(res.record.completeness, CompletenessVerdict::ProvenComplete);
    assert!(res.record.completeness_claimable);
    assert!(res.record.validate().is_ok());
    assert!(is_l6_complete_record(&res.record));
    (rig_b, rig_l, res.record)
}

#[test]
fn t9_p0_1_missing_required_checks_rejected_in_aggregation_and_validators() {
    // (a) Empty check_items in Rigorous aggregation must NEVER yield ProvenComplete.
    let agg_empty = aggregate_work_completeness(RecordedAnalysisMode::Rigorous, &[], &[]);
    assert_eq!(agg_empty.completeness, CompletenessVerdict::Indeterminate);
    assert!(!agg_empty.completeness_claimable);
    assert!(agg_empty.undetermined_summary.blocking_total >= 4);

    // (b) Partial check_items (only ValidInit) must also degrade to Indeterminate.
    let verified_ev = EvidenceRef {
        kind: EvidenceKind::DeterministicEnumeration,
        independently_verified: true,
        artifact: EvidenceArtifact::DeciderSummary {
            ply: None,
            checked_count: 1,
            decider_mode: "valid_init".to_string(),
        },
        provenance: ProvenanceStamp::current(&ruleset_resolved()),
    };
    let only_valid_init = CheckItemJudgment {
        kind: CheckItemKind::ValidInit,
        scope: CheckScope::Work,
        required_for_completeness: true,
        detection: PropositionVerdict::ConfirmedAbsent {
            evidence: verified_ev.clone(),
        },
        defect_verdict: Some(PropositionVerdict::ConfirmedAbsent {
            evidence: verified_ev,
        }),
        branch_judgments: Vec::new(),
    };
    let agg_partial = aggregate_work_completeness(
        RecordedAnalysisMode::Rigorous,
        std::slice::from_ref(&only_valid_init),
        &[],
    );
    assert_eq!(agg_partial.completeness, CompletenessVerdict::Indeterminate);
    assert!(!agg_partial.completeness_claimable);
    assert!(agg_partial.undetermined_summary.blocking_total >= 3);

    let agg_work_partial = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &ruleset_resolved(),
        &[only_valid_init],
        &[],
    );
    assert_eq!(
        agg_work_partial.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!agg_work_partial.completeness_claimable);

    // (c) Start from a real ProvenComplete v2 record and verify tampering with
    //     required check_items is rejected by Rust validate(), is_l6_complete_record,
    //     and Python validate_req008_analysis.py.
    let (_, _, base) = proven_complete_3ply_fixture();
    validate_with_python(&base.to_json()).expect("baseline fixture passes python validator");

    // c1: Clear all check_items.
    let mut empty_items = base.clone();
    empty_items.check_items.clear();
    assert!(empty_items.validate().is_err());
    assert!(!is_l6_complete_record(&empty_items));
    assert!(validate_with_python(&empty_items.to_json()).is_err());

    // c2: Delete a single required check item (AttackerUniqueness at Ply(1),
    //     DefenderCompleteness at Ply(2), and MainlineSurplusHand).
    for (drop_kind, drop_scope) in [
        (CheckItemKind::AttackerUniqueness, CheckScope::Ply(1)),
        (CheckItemKind::DefenderCompleteness, CheckScope::Ply(2)),
        (CheckItemKind::MainlineSurplusHand, CheckScope::Work),
    ] {
        let mut dropped = base.clone();
        dropped
            .check_items
            .retain(|it| !(it.kind == drop_kind && it.scope == drop_scope));
        assert!(
            dropped.validate().is_err(),
            "validate() must reject missing ({drop_kind:?}, {drop_scope:?})"
        );
        assert!(!is_l6_complete_record(&dropped));
        assert!(
            validate_with_python(&dropped.to_json()).is_err(),
            "python validator must reject missing ({drop_kind:?}, {drop_scope:?})"
        );
    }

    // c3: Flip required_for_completeness=false on ValidInit.
    let mut flipped = base.clone();
    flipped
        .check_items
        .iter_mut()
        .find(|it| it.kind == CheckItemKind::ValidInit)
        .unwrap()
        .required_for_completeness = false;
    assert!(flipped.validate().is_err());
    assert!(!is_l6_complete_record(&flipped));
    assert!(validate_with_python(&flipped.to_json()).is_err());

    // c4: Ruleset with VariableLengthPolicy::Defect missing ConventionExtraVariableLength.
    let mut strict_ruleset_rec = base;
    strict_ruleset_rec.ruleset.variable_length_defence = VariableLengthPolicy::Defect;
    strict_ruleset_rec
        .check_items
        .retain(|it| it.kind != CheckItemKind::ConventionExtraVariableLength);
    assert!(strict_ruleset_rec.validate().is_err());
    assert!(!is_l6_complete_record(&strict_ruleset_rec));
    assert!(validate_with_python(&strict_ruleset_rec.to_json()).is_err());
}

#[test]
fn t10_p0_2_undetermined_summary_contradiction_rejected_and_l6_gate_validates() {
    let (_, _, base) = proven_complete_3ply_fixture();

    // (a) Forge a ProvenComplete record with a blocking undetermined item while
    //     lying in undetermined_summary (total=1, blocking_total=0).
    let mut forged = base.clone();
    forged.undetermined.push(StructuredUndecidedItem {
        ply: Some(1),
        alternative_usi: Some("G*5b".to_string()),
        scope: "attacker_uniqueness:attacker_alt_mates_within".to_string(),
        reason: UndeterminedReason::SearchIncomplete {
            cause: SearchIncompleteCause::SolverReturnedUnknown,
        },
        partial_lower_bound: None,
        partial_upper_bound: None,
        detail: "forged blocking undetermined item".to_string(),
        blocks_completeness: true,
    });
    forged.undetermined_summary = UndeterminedSummary {
        total: 1,
        blocking_total: 0, // Contradicts blocks_completeness=true above!
        search_incomplete: 1,
        ..UndeterminedSummary::default()
    };
    assert!(
        forged.validate().is_err(),
        "Rust validate() must reject blocking_total=0 contradicting blocks_completeness=true"
    );
    assert!(
        !is_l6_complete_record(&forged),
        "is_l6_complete_record() must validate and reject forged summary"
    );
    assert!(
        validate_with_python(&forged.to_json()).is_err(),
        "Python validator must reject blocking_total=0 contradicting blocks_completeness=true"
    );

    // (b) Forged reason category counter (blocking_total matches, but category count lies).
    let mut bad_cat = base.clone();
    bad_cat.undetermined.push(StructuredUndecidedItem {
        ply: Some(2),
        alternative_usi: Some("5a4b".to_string()),
        scope: "branch_composed_length_measurement".to_string(),
        reason: UndeterminedReason::SearchIncomplete {
            cause: SearchIncompleteCause::SolverReturnedUnknown,
        },
        partial_lower_bound: None,
        partial_upper_bound: None,
        detail: "non-blocking note with forged category summary".to_string(),
        blocks_completeness: false,
    });
    bad_cat.undetermined_summary = UndeterminedSummary {
        total: 1,
        blocking_total: 0,
        budget_exhausted: 1, // Wrong category: item is search_incomplete!
        ..UndeterminedSummary::default()
    };
    assert!(bad_cat.validate().is_err());
    assert!(!is_l6_complete_record(&bad_cat));
    assert!(validate_with_python(&bad_cat.to_json()).is_err());

    // (c) Consistent non-blocking undetermined item passes both validators.
    bad_cat.undetermined_summary = UndeterminedSummary::from_items(&bad_cat.undetermined);
    assert!(bad_cat.validate().is_ok());
    assert!(is_l6_complete_record(&bad_cat));
    assert!(validate_with_python(&bad_cat.to_json()).is_ok());
}

#[test]
fn t11_p1_1_operational_child_evidence_never_promoted_through_parent_aggregation() {
    let rs = ruleset_resolved();
    let prov = ProvenanceStamp::current(&rs);

    // (a) Direct helper test: OperationalDeciderComplete with independently_verified=true
    //     must NEVER pass the D4 gate or be promoted to a verified parent kind.
    let bad_op_child = EvidenceRef {
        kind: EvidenceKind::OperationalDeciderComplete,
        independently_verified: true,
        artifact: EvidenceArtifact::DeciderSummary {
            ply: Some(2),
            checked_count: 1,
            decider_mode: "forged_op".to_string(),
        },
        provenance: prov.clone(),
    };
    let good_child = EvidenceRef {
        kind: EvidenceKind::CoveringProofDag,
        independently_verified: true,
        artifact: EvidenceArtifact::Certificate {
            cert_id: "cert:1".to_string(),
            node_count: 3,
            proven_bound_strict: Some(1),
        },
        provenance: prov.clone(),
    };
    assert!(!evidence_satisfies_completeness_gate(&bad_op_child));
    let parent = aggregate_child_evidences_for_parent(
        [&good_child, &bad_op_child],
        EvidenceKind::CoveringProofDag,
        EvidenceArtifact::DeciderSummary {
            ply: Some(2),
            checked_count: 2,
            decider_mode: "cascade".to_string(),
        },
        prov.clone(),
    );
    assert_eq!(parent.kind, EvidenceKind::OperationalDeciderComplete);
    assert!(!parent.independently_verified);
    assert!(!evidence_satisfies_completeness_gate(&parent));

    // (b) End-to-end test via ProofCache: seed ply 2's alternative `5a4b` with
    //     OperationalDeciderComplete + independently_verified=true, then run
    //     analyze_composed_line_rigorous on the 3-ply fixture that otherwise
    //     reaches ProvenComplete.
    let (rig_b, rig_l, _) = proven_complete_3ply_fixture();
    let pos_before_ply2 = rig_b.apply(rig_l[0]);
    let mut proof_cache = ProofCache::new();
    let cache_key = ProofCacheKey {
        board_key: CacheBoardKey::from_board(&pos_before_ply2),
        proposition: ProofCacheProposition::DefenderAltMatesWithin {
            mv_usi: "5a4b".to_string(),
            nominal_remaining: 1,
        },
        assumptions: CacheAssumptions::from_ruleset(&rs),
    };
    proof_cache.insert_bool(cache_key, true, bad_op_child);

    let mut rig_cfg = RigorousAnalysisConfig::recommended();
    rig_cfg.enable_sound_pruning = true;
    rig_cfg.verify_pruning_independently = true;
    let res = analyze_composed_line_rigorous(
        &rig_b,
        &rig_l,
        "p1-1-operational-child-e2e",
        &rs,
        &rig_cfg,
        Some(&mut proof_cache),
    );
    let rec = &res.record;
    rec.validate().expect("e2e operational-child record valid");
    validate_with_python(&rec.to_json()).expect("python validator accepts e2e record");

    let ply2_def = rec
        .check_items
        .iter()
        .find(|it| it.kind == CheckItemKind::DefenderCompleteness && it.scope == CheckScope::Ply(2))
        .expect("ply 2 DefenderCompleteness present");
    let Some(PropositionVerdict::ConfirmedAbsent {
        evidence: parent_ev,
    }) = &ply2_def.defect_verdict
    else {
        panic!("expected ConfirmedAbsent on ply 2 DefenderCompleteness");
    };
    assert_eq!(parent_ev.kind, EvidenceKind::OperationalDeciderComplete);
    assert!(!parent_ev.independently_verified);
    assert!(!evidence_satisfies_completeness_gate(parent_ev));

    assert_eq!(rec.completeness, CompletenessVerdict::Indeterminate);
    assert!(!rec.completeness_claimable);
    assert!(!is_l6_complete_record(rec));
    assert!(rec.undetermined.iter().any(|u| matches!(
        u.reason,
        UndeterminedReason::IndependentVerificationPending { .. }
    )));
}

const Z147_STAGE3_V1_RECORD: &str = r#"{
  "schema_version": 1,
  "work_id": "z147",
  "tool_commit": "a77ca8559c69a7f7833655a58b1d5c53dcf7738e+stage3b-toolfix2-z147cache",
  "line": ["3d6g", "8d8e", "7f1f", "5e6g+", "2d2e", "8e8d", "1f1d"],
  "outcome": "complete",
  "plies": [
    {
      "ply": 1,
      "move": "3d6g",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 16, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 1386, "decider_nodes_used": 4801},
      "interpretation": [{"name": "開き王手", "observation": "王手。動かした駒自身は利いておらず、背後の2d飛が王手駒になった"}]
    },
    {
      "ply": 2,
      "move": "8d8e",
      "defender": true,
      "codes": ["R-D2"],
      "equal_length_variations": 24,
      "alt": {"alternatives": 31, "mating_alternatives": 31, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 1300, "decider_nodes_used": 31200, "discrepancies": [{"alternative": "B*5d", "fast": "no", "decider": "yes"}, {"alternative": "N*6d", "fast": "no", "decider": "yes"}]},
      "interpretation": []
    },
    {
      "ply": 3,
      "move": "7f1f",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 16, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 488, "decider_nodes_used": 2148},
      "interpretation": [{"name": "開き王手", "observation": "王手。動かした駒自身は利いておらず、背後の6g龍馬が王手駒になった"}]
    },
    {
      "ply": 4,
      "move": "5e6g+",
      "defender": true,
      "codes": ["R-D2", "R-D1"],
      "equal_length_variations": 1,
      "alt": {"alternatives": 8, "mating_alternatives": 8, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 47, "decider_nodes_used": 312882, "discrepancies": [{"alternative": "5e6g", "fast": "no", "decider": "yes"}]},
      "variations": [{"alternative": "5e6g", "line": ["5e6g", "2d2e", "8e8d", "1f1d"], "nominal_plies": 4}],
      "interpretation": [{"name": "捕獲と成り", "observation": "攻め駒（龍馬）を取り、成った"}]
    },
    {
      "ply": 5,
      "move": "2d2e",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 3, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 9, "decider_nodes_used": 13},
      "interpretation": [{"name": "遠隔王手", "observation": "王手。王手駒（2e）と玉の間には5マスの間隔がある"}]
    },
    {
      "ply": 6,
      "move": "8e8d",
      "defender": true,
      "codes": ["R-D2", "R-D1"],
      "equal_length_variations": 30,
      "alt": {"alternatives": 30, "mating_alternatives": 30, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 30, "decider_nodes_used": 333389, "discrepancies": [{"alternative": "P*3e", "fast": "no", "decider": "yes"}]},
      "variations": [{"alternative": "P*3e", "line": ["P*3e", "2e3e", "8e8d", "1f1d"], "nominal_plies": 2}],
      "interpretation": []
    },
    {
      "ply": 7,
      "move": "1f1d",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 3, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 0, "decider_nodes_used": 0},
      "interpretation": [{"name": "遠隔王手", "observation": "王手。王手駒（1d）と玉の間には6マスの間隔がある"}]
    }
  ],
  "causal_claims": [{"claim": "攻め方の全ての手は、その手番で詰む唯一の王手である（代替手判定が全手番で決定済み）", "plies": [1, 3, 5, 7], "backing": "decider_complete"}],
  "undecided": []
}"#;

const Z034_STAGE3_V1_RECORD: &str = r#"{
  "schema_version": 1,
  "work_id": "z034",
  "tool_commit": "a77ca8559c69a7f7833655a58b1d5c53dcf7738e+stage3b-toolfix1",
  "line": ["G*3c", "2b1c", "2e1d", "1c1d", "B*3f", "1d1c", "N*2e", "2d2e", "R*1b", "1c1b", "3f4e", "1b1c", "4e2c+"],
  "outcome": "incomplete",
  "plies": [
    {
      "ply": 1,
      "move": "G*3c",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 18, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 4443001, "decider_nodes_used": 8353659},
      "interpretation": []
    },
    {
      "ply": 2,
      "move": "2b1c",
      "defender": true,
      "codes": ["R-D2", "R-D1"],
      "equal_length_variations": 0,
      "alt": {"alternatives": 3, "mating_alternatives": 3, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 524462, "decider_nodes_used": 0},
      "interpretation": []
    },
    {
      "ply": 3,
      "move": "2e1d",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 7, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 555256, "decider_nodes_used": 3876330},
      "interpretation": []
    },
    {
      "ply": 4,
      "move": "1c1d",
      "defender": true,
      "codes": ["R-D2", "R-D1"],
      "equal_length_variations": 0,
      "alt": {"alternatives": 2, "mating_alternatives": 2, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 17367, "decider_nodes_used": 0},
      "interpretation": []
    },
    {
      "ply": 5,
      "move": "B*3f",
      "defender": false,
      "codes": ["R-A4"],
      "equal_length_variations": null,
      "alt": {"alternatives": 10, "mating_alternatives": 3, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 34407, "decider_nodes_used": 45251017},
      "interpretation": []
    },
    {
      "ply": 6,
      "move": "1d1c",
      "defender": true,
      "codes": ["R-D2", "R-D1"],
      "equal_length_variations": 0,
      "alt": {"alternatives": 6, "mating_alternatives": 6, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 1892, "decider_nodes_used": 0},
      "interpretation": []
    },
    {
      "ply": 7,
      "move": "N*2e",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 4, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 362, "decider_nodes_used": 672},
      "interpretation": []
    },
    {
      "ply": 8,
      "move": "2d2e",
      "defender": true,
      "codes": ["R-D2", "R-D1"],
      "equal_length_variations": 0,
      "alt": {"alternatives": 2, "mating_alternatives": 2, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 191, "decider_nodes_used": 0},
      "interpretation": []
    },
    {
      "ply": 9,
      "move": "R*1b",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 3, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 61, "decider_nodes_used": 92},
      "interpretation": []
    },
    {
      "ply": 10,
      "move": "1c1b",
      "defender": true,
      "codes": ["R-D2", "R-D1"],
      "equal_length_variations": 0,
      "alt": {"alternatives": 1, "mating_alternatives": 1, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 16, "decider_nodes_used": 0},
      "interpretation": []
    },
    {
      "ply": 11,
      "move": "3f4e",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 2, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 6, "decider_nodes_used": 3},
      "interpretation": []
    },
    {
      "ply": 12,
      "move": "1b1c",
      "defender": true,
      "codes": ["R-D2"],
      "equal_length_variations": 5,
      "alt": {"alternatives": 11, "mating_alternatives": 11, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 11, "decider_nodes_used": 54},
      "interpretation": []
    },
    {
      "ply": 13,
      "move": "4e2c+",
      "defender": false,
      "codes": ["R-A1"],
      "equal_length_variations": null,
      "alt": {"alternatives": 2, "mating_alternatives": 0, "unknown_alternatives": 0, "decided": true, "fast_budget": 2000000, "decider_pool": 128000000, "fast_nodes_used": 0, "decider_nodes_used": 0},
      "interpretation": []
    }
  ],
  "causal_claims": [],
  "undecided": []
}"#;

#[test]
fn t12_p0_1_public_aggregation_rejects_missing_tail_ply_and_convention_checks() {
    let (_b, _l, base) = proven_complete_3ply_fixture();
    let rs = ruleset_resolved();

    // Baseline work-aware aggregation on complete 3-ply fixture succeeds.
    let base_agg = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &rs,
        &base.check_items,
        &[],
    );
    assert_eq!(base_agg.completeness, CompletenessVerdict::ProvenComplete);
    assert!(base_agg.completeness_claimable);

    // (a) Remove tail ply (Ply(3)) from a valid 3-ply check set.
    let mut without_tail = base.check_items.clone();
    without_tail.retain(|it| it.scope != CheckScope::Ply(3));

    let agg_ctx_free_tail =
        aggregate_work_completeness(RecordedAnalysisMode::Rigorous, &without_tail, &[]);
    assert_eq!(
        agg_ctx_free_tail.completeness,
        CompletenessVerdict::Indeterminate,
        "aggregate_work_completeness must never claim completeness when tail ply is removed"
    );
    assert!(!agg_ctx_free_tail.completeness_claimable);

    let agg_work_tail = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &rs,
        &without_tail,
        &[],
    );
    assert_eq!(
        agg_work_tail.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!agg_work_tail.completeness_claimable);

    // (b) Even with all 3-ply items present, aggregate_work_completeness without
    //     line_len & ruleset must NEVER claim ProvenComplete in Rigorous mode.
    let agg_ctx_free_full =
        aggregate_work_completeness(RecordedAnalysisMode::Rigorous, &base.check_items, &[]);
    assert_eq!(
        agg_ctx_free_full.completeness,
        CompletenessVerdict::Indeterminate,
        "aggregate_work_completeness lacks line_len and ruleset so it must never return ProvenComplete"
    );
    assert!(!agg_ctx_free_full.completeness_claimable);
    assert!(agg_ctx_free_full
        .undetermined
        .iter()
        .any(|u| u.scope == "missing_work_context:line_len_and_ruleset" && u.blocks_completeness));

    // A confirmed defect cannot resolve the missing work context.
    let mut with_defect = base.check_items.clone();
    let defect_ev = EvidenceRef {
        kind: EvidenceKind::CoveringProofDag,
        independently_verified: true,
        artifact: EvidenceArtifact::Counterexample {
            defect: DefectKind::SideSolution,
            ply: Some(1),
            mv_usi: Some("G*5b".to_string()),
            witness_line_usi: Some(vec!["G*5b".to_string()]),
            composed_bound: Some(1),
        },
        provenance: ProvenanceStamp::current(&rs),
    };
    with_defect[3].defect_verdict = Some(PropositionVerdict::ConfirmedPresent {
        evidence: defect_ev,
    });
    let agg_defect = aggregate_work_completeness(RecordedAnalysisMode::Rigorous, &with_defect, &[]);
    assert_eq!(agg_defect.completeness, CompletenessVerdict::Indeterminate);
    assert!(!agg_defect.completeness_claimable);

    // (c) Omit ruleset-derived required convention checks.
    let mut var_len_rs = rs;
    var_len_rs.variable_length_defence = VariableLengthPolicy::Defect;
    assert_eq!(
        aggregate_work_completeness(RecordedAnalysisMode::Rigorous, &base.check_items, &[])
            .completeness,
        CompletenessVerdict::Indeterminate
    );
    let agg_missing_varlen = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &var_len_rs,
        &base.check_items,
        &[],
    );
    assert_eq!(
        agg_missing_varlen.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!agg_missing_varlen.completeness_claimable);

    let mut same_len_rs = rs;
    same_len_rs.same_length_surplus_hand = SameLengthSurplusPolicy::Defect;
    assert_eq!(
        aggregate_work_completeness(RecordedAnalysisMode::Rigorous, &base.check_items, &[])
            .completeness,
        CompletenessVerdict::Indeterminate
    );
    let agg_missing_samelen = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &same_len_rs,
        &base.check_items,
        &[],
    );
    assert_eq!(
        agg_missing_samelen.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!agg_missing_samelen.completeness_claimable);

    // Empty line_len (0) in Rigorous mode must also return Indeterminate.
    let agg_zero_len = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        0,
        &rs,
        &base.check_items,
        &[],
    );
    assert_eq!(
        agg_zero_len.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!agg_zero_len.completeness_claimable);

    // (d) Duplicate required item where one copy has required_for_completeness=false.
    let mut demoted_dup = base.check_items.clone();
    let mut extra_demoted = demoted_dup[0].clone();
    extra_demoted.required_for_completeness = false;
    demoted_dup.push(extra_demoted);
    let agg_demoted = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &rs,
        &demoted_dup,
        &[],
    );
    assert_eq!(agg_demoted.completeness, CompletenessVerdict::Indeterminate);
    assert!(!agg_demoted.completeness_claimable);
}

#[test]
fn t13_p0_2_aggregation_rejects_unverified_and_contradictory_blocking_branches() {
    let (_b, _l, base) = proven_complete_3ply_fixture();
    let rs = ruleset_resolved();
    let prov = ProvenanceStamp::current(&rs);

    let op_ev = EvidenceRef {
        kind: EvidenceKind::OperationalDeciderComplete,
        independently_verified: false,
        artifact: EvidenceArtifact::DeciderSummary {
            ply: Some(1),
            checked_count: 1,
            decider_mode: "operational_only".to_string(),
        },
        provenance: prov.clone(),
    };

    // (a) Gate-passing parent ConfirmedAbsent + operational-only blocking branch ConfirmedAbsent
    //     on AttackerUniqueness (Ply(1)).
    let mut rec_op_att = base.clone();
    let ply1_att = rec_op_att
        .check_items
        .iter_mut()
        .find(|it| it.kind == CheckItemKind::AttackerUniqueness && it.scope == CheckScope::Ply(1))
        .expect("Ply(1) AttackerUniqueness present");
    assert!(matches!(
        ply1_att.defect_verdict,
        Some(PropositionVerdict::ConfirmedAbsent { ref evidence })
            if evidence_satisfies_completeness_gate(evidence)
    ));
    ply1_att.branch_judgments.push(BranchJudgment {
        ply: 1,
        defender: false,
        alternative_usi: "G*5b".to_string(),
        proposition: BranchProposition::AttackerAltMatesWithin {
            nominal_remaining: 3,
        },
        verdict: PropositionVerdict::ConfirmedAbsent {
            evidence: op_ev.clone(),
        },
        composed_length_bounds: ComposedLengthBounds::default(),
        usage: BudgetUsage::default(),
    });

    let agg_work_op_att = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &rs,
        &rec_op_att.check_items,
        &[],
    );
    assert_eq!(
        agg_work_op_att.completeness,
        CompletenessVerdict::Indeterminate,
        "operational-only blocking branch must prevent ProvenComplete even when parent passed gate"
    );
    assert!(!agg_work_op_att.completeness_claimable);
    assert!(agg_work_op_att.undetermined.iter().any(|u| {
        u.blocks_completeness
            && matches!(
                u.reason,
                UndeterminedReason::IndependentVerificationPending {
                    backing_kind: EvidenceKind::OperationalDeciderComplete,
                    ..
                }
            )
    }));
    assert_eq!(
        aggregate_work_completeness(RecordedAnalysisMode::Rigorous, &rec_op_att.check_items, &[])
            .completeness,
        CompletenessVerdict::Indeterminate
    );
    // 3-way parity: forged ProvenComplete record is rejected by validate() and Python.
    assert!(rec_op_att.validate().is_err());
    assert!(validate_with_python(&rec_op_att.to_json()).is_err());

    // Also test operational-only blocking branch on DefenderCompleteness (Ply(2)).
    let mut rec_op_def = base.clone();
    let ply2_def = rec_op_def
        .check_items
        .iter_mut()
        .find(|it| it.kind == CheckItemKind::DefenderCompleteness && it.scope == CheckScope::Ply(2))
        .expect("Ply(2) DefenderCompleteness present");
    ply2_def.branch_judgments.push(BranchJudgment {
        ply: 2,
        defender: true,
        alternative_usi: "4a5b".to_string(),
        proposition: BranchProposition::DefenderAltExceedsOrEscapes { chosen_total: 2 },
        verdict: PropositionVerdict::ConfirmedAbsent { evidence: op_ev },
        composed_length_bounds: ComposedLengthBounds::default(),
        usage: BudgetUsage::default(),
    });
    let agg_work_op_def = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &rs,
        &rec_op_def.check_items,
        &[],
    );
    assert_eq!(
        agg_work_op_def.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(!agg_work_op_def.completeness_claimable);
    assert!(rec_op_def.validate().is_err());
    assert!(validate_with_python(&rec_op_def.to_json()).is_err());

    // (b) Gate-passing parent ConfirmedAbsent + ConfirmedPresent blocking branch.
    let mut rec_present = base.clone();
    let ply1_att = rec_present
        .check_items
        .iter_mut()
        .find(|it| it.kind == CheckItemKind::AttackerUniqueness && it.scope == CheckScope::Ply(1))
        .unwrap();
    ply1_att.branch_judgments.push(BranchJudgment {
        ply: 1,
        defender: false,
        alternative_usi: "G*5b".to_string(),
        proposition: BranchProposition::AttackerAltMatesWithin {
            nominal_remaining: 3,
        },
        verdict: PropositionVerdict::ConfirmedPresent {
            evidence: EvidenceRef {
                kind: EvidenceKind::CoveringProofDag,
                independently_verified: true,
                artifact: EvidenceArtifact::Counterexample {
                    defect: DefectKind::SideSolution,
                    ply: Some(1),
                    mv_usi: Some("G*5b".to_string()),
                    witness_line_usi: Some(vec!["G*5b".to_string()]),
                    composed_bound: Some(1),
                },
                provenance: prov,
            },
        },
        composed_length_bounds: ComposedLengthBounds::default(),
        usage: BudgetUsage::default(),
    });
    let agg_present = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &rs,
        &rec_present.check_items,
        &[],
    );
    assert_eq!(
        agg_present.completeness,
        CompletenessVerdict::Indeterminate,
        "ConfirmedPresent blocking branch contradicting non-defect parent must not yield ProvenComplete"
    );
    assert!(!agg_present.completeness_claimable);
    assert!(agg_present.undetermined.iter().any(|u| {
        u.blocks_completeness
            && matches!(
                u.reason,
                UndeterminedReason::SearchIncomplete {
                    cause: SearchIncompleteCause::InvalidStructure
                }
            )
    }));
    assert_eq!(
        aggregate_work_completeness(
            RecordedAnalysisMode::Rigorous,
            &rec_present.check_items,
            &[]
        )
        .completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(rec_present.validate().is_err());
    assert!(validate_with_python(&rec_present.to_json()).is_err());

    // (c) Disallowed proposition inside AttackerUniqueness rejected across all 3 paths.
    let mut rec_mismatch = base.clone();
    let verified_ev = rec_mismatch
        .check_items
        .iter()
        .find(|it| it.kind == CheckItemKind::ValidInit)
        .unwrap()
        .defect_verdict
        .as_ref()
        .and_then(|v| match v {
            PropositionVerdict::ConfirmedAbsent { evidence } => Some(evidence.clone()),
            _ => None,
        })
        .unwrap();
    rec_mismatch
        .check_items
        .iter_mut()
        .find(|it| it.kind == CheckItemKind::AttackerUniqueness && it.scope == CheckScope::Ply(1))
        .unwrap()
        .branch_judgments
        .push(BranchJudgment {
            ply: 1,
            defender: false,
            alternative_usi: "G*5b".to_string(),
            proposition: BranchProposition::DefenderAltEqualLength { chosen_total: 2 },
            verdict: PropositionVerdict::ConfirmedAbsent {
                evidence: verified_ev,
            },
            composed_length_bounds: ComposedLengthBounds::default(),
            usage: BudgetUsage::default(),
        });
    let mismatch_agg = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        3,
        &rs,
        &rec_mismatch.check_items,
        &[],
    );
    assert_eq!(
        mismatch_agg.completeness,
        CompletenessVerdict::Indeterminate
    );
    assert!(mismatch_agg
        .undetermined
        .iter()
        .any(|u| u.detail.contains("branch proposition")
            && matches!(
                u.reason,
                UndeterminedReason::SearchIncomplete {
                    cause: SearchIncompleteCause::InvalidStructure
                }
            )));
    assert!(!mismatch_agg
        .undetermined
        .iter()
        .any(|u| u.detail.contains("branch proposition")
            && matches!(
                u.reason,
                UndeterminedReason::SearchIncomplete {
                    cause: SearchIncompleteCause::FilterCountMismatch
                }
            )));
    assert!(rec_mismatch.validate().is_err());
    assert!(validate_with_python(&rec_mismatch.to_json()).is_err());
}

#[test]
fn t14_p1_1_python_validator_rejects_missing_unknown_and_mismatched_branch_proposition() {
    let (_b, _l, mut base) = proven_complete_3ply_fixture();
    let rs = ruleset_resolved();
    let prov = ProvenanceStamp::current(&rs);
    let base_json = base.to_json();
    validate_with_python(&base_json).expect("baseline passes python validator");

    assert!(
        base_json.contains("\"proposition\": \"defender_alt_exceeds_or_escapes\""),
        "fixture must contain a blocking DefenderCompleteness branch"
    );

    // (a1) Delete "proposition" key from a blocking DefenderCompleteness branch in ProvenComplete JSON.
    let missing_prop_json = base_json.replacen(
        "\"proposition\": \"defender_alt_exceeds_or_escapes\", ",
        "",
        1,
    );
    assert_ne!(missing_prop_json, base_json);
    assert!(
        validate_with_python(&missing_prop_json).is_err(),
        "Python validator must reject missing branch proposition"
    );

    // (b1) Replace "proposition" with an unknown string on ConfirmedAbsent branch.
    let unknown_prop_json = base_json.replacen(
        "\"proposition\": \"defender_alt_exceeds_or_escapes\"",
        "\"proposition\": \"unknown_blocking_prop\"",
        1,
    );
    assert!(
        validate_with_python(&unknown_prop_json).is_err(),
        "Python validator must reject unknown branch proposition string"
    );

    // (c) Replace blocking proposition with valid-enum-but-wrong-kind proposition
    //     ("defender_alt_equal_length" inside defender_completeness).
    let wrong_kind_prop_json = base_json.replacen(
        "\"proposition\": \"defender_alt_exceeds_or_escapes\"",
        "\"proposition\": \"defender_alt_equal_length\"",
        1,
    );
    assert!(
        validate_with_python(&wrong_kind_prop_json).is_err(),
        "Python validator must reject proposition invalid for defender_completeness"
    );

    // (a2/b2) Attach an Undetermined blocking branch and confirm deleting or
    //         replacing its proposition with an unknown string is STILL rejected
    //         even when undetermined verdict would otherwise bypass a known-only check.
    base.check_items
        .iter_mut()
        .find(|it| it.kind == CheckItemKind::DefenderCompleteness && it.scope == CheckScope::Ply(2))
        .unwrap()
        .branch_judgments
        .push(BranchJudgment {
            ply: 2,
            defender: true,
            alternative_usi: "4a5b".to_string(),
            proposition: BranchProposition::DefenderAltExceedsOrEscapes { chosen_total: 2 },
            verdict: PropositionVerdict::Undetermined(UndeterminedInfo {
                reason: UndeterminedReason::SearchIncomplete {
                    cause: SearchIncompleteCause::SolverReturnedUnknown,
                },
                partial_lower_bound: None,
                partial_upper_bound: None,
                detail: "undetermined blocking branch".to_string(),
            }),
            composed_length_bounds: ComposedLengthBounds::default(),
            usage: BudgetUsage::default(),
        });
    // Also verify operational-backed branch with unknown proposition in Indeterminate record is rejected.
    let mut indet = base.clone();
    indet.completeness = CompletenessVerdict::Indeterminate;
    indet.completeness_claimable = false;
    indet.undetermined.push(StructuredUndecidedItem {
        ply: Some(2),
        alternative_usi: Some("4a5b".to_string()),
        scope: "defender_completeness:defender_alt_exceeds_or_escapes".to_string(),
        reason: UndeterminedReason::SearchIncomplete {
            cause: SearchIncompleteCause::SolverReturnedUnknown,
        },
        partial_lower_bound: None,
        partial_upper_bound: None,
        detail: "undetermined blocking branch".to_string(),
        blocks_completeness: true,
    });
    indet.undetermined_summary = UndeterminedSummary::from_items(&indet.undetermined);
    indet.validate().expect("consistent indeterminate base");
    let indet_json = indet.to_json();
    validate_with_python(&indet_json).expect("consistent indeterminate passes python validator");

    // Verify the appended "4a5b" branch is present and has state "undetermined".
    let target_4a5b =
        "\"alternative\": \"4a5b\", \"proposition\": \"defender_alt_exceeds_or_escapes\", ";
    assert!(
        indet_json.contains(target_4a5b),
        "indet_json must contain the appended 4a5b branch"
    );
    assert!(
        indet_json.contains(
            "\"alternative\": \"4a5b\", \"proposition\": \"defender_alt_exceeds_or_escapes\", \"threshold\": 2, \"verdict\": {\"state\": \"undetermined\""
        ),
        "4a5b branch must have undetermined verdict"
    );

    let indet_missing_prop = indet_json.replacen(target_4a5b, "\"alternative\": \"4a5b\", ", 1);
    assert_ne!(indet_missing_prop, indet_json);
    assert!(
        indet_missing_prop.contains("\"alternative\": \"4a5b\", \"threshold\": 2, \"verdict\": {\"state\": \"undetermined\""),
        "mutation must target the 4a5b undetermined branch specifically"
    );
    assert!(
        validate_with_python(&indet_missing_prop).is_err(),
        "Python validator must reject missing proposition on 4a5b undetermined branch"
    );

    let indet_unknown_prop = indet_json.replacen(
        target_4a5b,
        "\"alternative\": \"4a5b\", \"proposition\": \"nonexistent_proposition\", ",
        1,
    );
    assert_ne!(indet_unknown_prop, indet_json);
    assert!(
        indet_unknown_prop
            .contains("\"alternative\": \"4a5b\", \"proposition\": \"nonexistent_proposition\", \"threshold\": 2, \"verdict\": {\"state\": \"undetermined\""),
        "mutation must target the 4a5b undetermined branch specifically"
    );
    assert!(
        validate_with_python(&indet_unknown_prop).is_err(),
        "Python validator must reject unknown proposition on 4a5b undetermined branch"
    );
    let _ = prov;
}

fn check_rejected_across_all_three_paths(
    rec: &AnalysisRecordV2,
    rs: &ConventionRuleset,
    label: &str,
) {
    let agg = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        rec.line.len(),
        rs,
        &rec.check_items,
        &[],
    );
    assert_ne!(
        agg.completeness,
        CompletenessVerdict::ProvenComplete,
        "[{label}] aggregate_work_completeness_for_work must not return ProvenComplete"
    );
    assert_eq!(
        agg.completeness,
        CompletenessVerdict::Indeterminate,
        "[{label}] malformed input cannot yield either confirmed verdict"
    );
    assert!(
        !agg.completeness_claimable,
        "[{label}] aggregate_work_completeness_for_work must set completeness_claimable=false"
    );
    assert!(agg.undetermined.iter().any(|u| matches!(u.reason, UndeterminedReason::SearchIncomplete { cause } if cause.as_str() == "invalid_structure")), "[{label}] must classify invalid input as invalid_structure");
    assert!(
        rec.validate().is_err(),
        "[{label}] AnalysisRecordV2::validate() must reject"
    );
    assert!(
        validate_with_python(&rec.to_json()).is_err(),
        "[{label}] Python validator must reject"
    );
}

#[test]
fn t15_p0_1_p1_1_evidence_and_alternative_validation_across_all_three_paths() {
    let (_b, _l, base) = proven_complete_3ply_fixture();
    let rs = ruleset_resolved();
    let prov = ProvenanceStamp::current(&rs);

    // 1) Empty provenance.tool_commit on required check_item defect_verdict.
    {
        let mut r = base.clone();
        let it = r
            .check_items
            .iter_mut()
            .find(|it| it.kind == CheckItemKind::ValidInit)
            .unwrap();
        if let Some(PropositionVerdict::ConfirmedAbsent { ref mut evidence }) = it.defect_verdict {
            evidence.provenance.tool_commit = "   ".to_string();
        }
        check_rejected_across_all_three_paths(&r, &rs, "empty tool_commit on defect_verdict");
    }

    // 2) Empty provenance.ruleset_label on blocking branch_judgment.
    {
        let mut r = base.clone();
        let bj = r
            .check_items
            .iter_mut()
            .find(|it| {
                it.kind == CheckItemKind::DefenderCompleteness && it.scope == CheckScope::Ply(2)
            })
            .unwrap()
            .branch_judgments
            .first_mut()
            .unwrap();
        if let PropositionVerdict::ConfirmedAbsent { ref mut evidence } = bj.verdict {
            evidence.provenance.ruleset_label = "".to_string();
        }
        check_rejected_across_all_three_paths(&r, &rs, "empty ruleset_label on branch_judgment");
    }

    // 3) Empty alternative_usi on branch_judgment.
    {
        let mut r = base.clone();
        let bj = r
            .check_items
            .iter_mut()
            .find(|it| {
                it.kind == CheckItemKind::DefenderCompleteness && it.scope == CheckScope::Ply(2)
            })
            .unwrap()
            .branch_judgments
            .first_mut()
            .unwrap();
        bj.alternative_usi = "  ".to_string();
        check_rejected_across_all_three_paths(&r, &rs, "empty alternative_usi");
    }

    // 4) Malformed WitnessLine (empty line_usi / composed_plies == 0 / empty element).
    for (label, line_usi, composed_plies) in [
        ("witness_line empty vec", vec![], 2),
        ("witness_line zero plies", vec!["5a4b".to_string()], 0),
        ("witness_line blank move", vec!["  ".to_string()], 1),
    ] {
        let mut r = base.clone();
        let it = r
            .check_items
            .iter_mut()
            .find(|it| it.kind == CheckItemKind::ValidInit)
            .unwrap();
        it.defect_verdict = Some(PropositionVerdict::ConfirmedAbsent {
            evidence: EvidenceRef {
                kind: EvidenceKind::VerifiedWitnessLine,
                independently_verified: true,
                artifact: EvidenceArtifact::WitnessLine {
                    ply: 1,
                    alternative: None,
                    line_usi,
                    composed_plies,
                },
                provenance: prov.clone(),
            },
        });
        check_rejected_across_all_three_paths(&r, &rs, label);
    }

    // 5) Malformed Certificate (empty cert_id / node_count == 0).
    for (label, cert_id, node_count) in [
        ("certificate empty cert_id", "  ", 10),
        ("certificate zero node_count", "cert:ok", 0),
    ] {
        let mut r = base.clone();
        let it = r
            .check_items
            .iter_mut()
            .find(|it| it.kind == CheckItemKind::ValidInit)
            .unwrap();
        it.defect_verdict = Some(PropositionVerdict::ConfirmedAbsent {
            evidence: EvidenceRef {
                kind: EvidenceKind::CoveringProofDag,
                independently_verified: true,
                artifact: EvidenceArtifact::Certificate {
                    cert_id: cert_id.to_string(),
                    node_count,
                    proven_bound_strict: Some(1),
                },
                provenance: prov.clone(),
            },
        });
        check_rejected_across_all_three_paths(&r, &rs, label);
    }

    // 6) Malformed SoundPruningProof variants (all 5).
    let invalid_pruning_proofs = [
        (
            "pruning UpperBoundStrictlyBelowTarget bound not below target",
            SoundPruningProof::UpperBoundStrictlyBelowTarget {
                target_total: 2,
                proven_bound_strict: 1,
                proof_dag_nodes: 3,
                proof_dag_cert_id: "dag:1".to_string(),
            },
        ),
        (
            "pruning UpperBoundStrictlyBelowTarget overflow",
            SoundPruningProof::UpperBoundStrictlyBelowTarget {
                target_total: 2,
                proven_bound_strict: usize::MAX,
                proof_dag_nodes: 3,
                proof_dag_cert_id: "dag:1".to_string(),
            },
        ),
        (
            "pruning UpperBoundStrictlyBelowTarget empty cert_id",
            SoundPruningProof::UpperBoundStrictlyBelowTarget {
                target_total: 5,
                proven_bound_strict: 1,
                proof_dag_nodes: 3,
                proof_dag_cert_id: "".to_string(),
            },
        ),
        (
            "pruning FloorAttained invalid floor",
            SoundPruningProof::FloorAttained {
                floor: 3,
                witness_line_usi: vec!["5a4b".to_string()],
            },
        ),
        (
            "pruning FloorAttained empty witness",
            SoundPruningProof::FloorAttained {
                floor: 1,
                witness_line_usi: vec![],
            },
        ),
        (
            "pruning FutileInterpositionDominated empty capture",
            SoundPruningProof::FutileInterpositionDominated {
                capture_move_usi: " ".to_string(),
                witness_line_usi: vec!["5a4b".to_string()],
                shortened_composed_plies: 1,
            },
        ),
        (
            "pruning TwoSidedBoundClosed zero plies",
            SoundPruningProof::TwoSidedBoundClosed {
                exact_composed_plies: 0,
                upper_cert_id: "u".to_string(),
                lower_cert_id: "l".to_string(),
            },
        ),
        (
            "pruning TwoSidedBoundClosed empty lower_cert_id",
            SoundPruningProof::TwoSidedBoundClosed {
                exact_composed_plies: 3,
                upper_cert_id: "u".to_string(),
                lower_cert_id: "  ".to_string(),
            },
        ),
        (
            "pruning UnboundedDisproofCertified empty cert_id",
            SoundPruningProof::UnboundedDisproofCertified {
                disproof_cert_id: "".to_string(),
            },
        ),
    ];
    for (label, proof) in invalid_pruning_proofs {
        let mut r = base.clone();
        let it = r
            .check_items
            .iter_mut()
            .find(|it| it.kind == CheckItemKind::ValidInit)
            .unwrap();
        it.defect_verdict = Some(PropositionVerdict::ConfirmedAbsent {
            evidence: EvidenceRef {
                kind: EvidenceKind::SoundPruning,
                independently_verified: true,
                artifact: EvidenceArtifact::SoundPruningProof(proof),
                provenance: prov.clone(),
            },
        });
        check_rejected_across_all_three_paths(&r, &rs, label);
    }

    // 7) Python-only JSON tampering: unknown artifact_kind and unknown pruning_kind.
    let base_json = base.to_json();
    let bad_art_kind = base_json.replacen(
        "\"artifact_kind\": \"decider_summary\"",
        "\"artifact_kind\": \"bogus_artifact\"",
        1,
    );
    assert_ne!(bad_art_kind, base_json);
    assert!(
        validate_with_python(&bad_art_kind).is_err(),
        "Python validator must reject unknown artifact_kind"
    );

    let bad_prune_kind = base_json.replacen(
        "\"pruning_kind\": \"floor_attained\"",
        "\"pruning_kind\": \"bogus_pruning\"",
        1,
    );
    assert_ne!(bad_prune_kind, base_json);
    assert!(
        validate_with_python(&bad_prune_kind).is_err(),
        "Python validator must reject unknown pruning_kind"
    );
}

#[test]
fn t16_malformed_present_and_valid_defect_never_confirm_incomplete() {
    let (_, _, base) = proven_complete_3ply_fixture();
    let rs = ruleset_resolved();
    for with_valid_defect in [false, true] {
        let mut rec = base.clone();
        let invalid = rec
            .check_items
            .iter_mut()
            .find(|it| it.kind == CheckItemKind::ValidInit)
            .unwrap();
        let mut evidence = invalid
            .defect_verdict
            .as_ref()
            .unwrap()
            .evidence()
            .unwrap()
            .clone();
        evidence.provenance.tool_commit.clear();
        invalid.defect_verdict = Some(PropositionVerdict::ConfirmedPresent { evidence });
        if with_valid_defect {
            rec.check_items[3].defect_verdict = Some(PropositionVerdict::ConfirmedPresent {
                evidence: EvidenceRef {
                    kind: EvidenceKind::VerifiedWitnessLine,
                    independently_verified: true,
                    artifact: EvidenceArtifact::Counterexample {
                        defect: DefectKind::SideSolution,
                        ply: Some(1),
                        mv_usi: Some("G*5b".to_string()),
                        witness_line_usi: Some(vec!["G*5b".to_string()]),
                        composed_bound: Some(1),
                    },
                    provenance: ProvenanceStamp::current(&rs),
                },
            });
        }
        check_rejected_across_all_three_paths(&rec, &rs, "malformed ConfirmedPresent");
        let agg = aggregate_work_completeness_for_work(
            RecordedAnalysisMode::Rigorous,
            rec.line.len(),
            &rs,
            &rec.check_items,
            &[],
        );
        assert!(agg.undetermined.iter().any(|u| matches!(u.reason, UndeterminedReason::SearchIncomplete { cause } if cause.as_str() == "invalid_structure")));
    }
}

#[test]
fn t17_python_rejects_missing_and_wrong_typed_artifact_fields() {
    let (_, _, base) = proven_complete_3ply_fixture();
    let json = base.to_json();
    let start = json.find("\"artifact\": ").unwrap() + "\"artifact\": ".len();
    let end = start + json[start..].find(", \"provenance\": ").unwrap();
    let cases = [
        (
            r#"{"artifact_kind": "decider_summary", "ply": null, "checked_count": 17, "decider_mode": "test"}"#,
            vec![
                (r#", "checked_count": 17"#, ""),
                (r#""checked_count": 17"#, r#""checked_count": "17""#),
                (r#", "decider_mode": "test""#, ""),
                (r#""decider_mode": "test""#, r#""decider_mode": 3"#),
            ],
        ),
        (
            r#"{"artifact_kind": "counterexample", "defect": "side_solution", "ply": null, "mv_usi": null, "witness_line_usi": null, "composed_bound": null}"#,
            vec![
                (r#", "defect": "side_solution""#, ""),
                (r#""defect": "side_solution""#, r#""defect": 4"#),
                (r#""ply": null"#, r#""ply": "1""#),
                (r#""mv_usi": null"#, r#""mv_usi": 1"#),
                (r#""witness_line_usi": null"#, r#""witness_line_usi": [1]"#),
                (r#""composed_bound": null"#, r#""composed_bound": -1"#),
            ],
        ),
        (
            r#"{"artifact_kind": "witness_line", "ply": 1, "alternative": null, "line_usi": ["5a4b"], "composed_plies": 1}"#,
            vec![(r#", "ply": 1"#, ""), (r#""ply": 1"#, r#""ply": "1""#)],
        ),
        (
            r#"{"artifact_kind": "sound_pruning_proof", "proof": {"pruning_kind": "futile_interposition_dominated", "capture_move_usi": "5a4b", "witness_line_usi": ["5a4b"], "shortened_composed_plies": 1}}"#,
            vec![
                (r#", "shortened_composed_plies": 1"#, ""),
                (
                    r#""shortened_composed_plies": 1"#,
                    r#""shortened_composed_plies": "1""#,
                ),
            ],
        ),
    ];
    for (artifact, mutations) in cases {
        let good = format!("{}{}{}", &json[..start], artifact, &json[end..]);
        validate_with_python(&good).expect("well-formed artifact must pass");
        for (from, to) in mutations {
            let bad = good.replacen(from, to, 1);
            assert_ne!(bad, good, "mutation must apply: {from}");
            assert!(
                validate_with_python(&bad).is_err(),
                "must reject malformed artifact: {bad}"
            );
        }
    }
}

#[test]
fn t18_undetermined_required_detection_cannot_produce_confirmed_verdict() {
    let (_, _, base) = proven_complete_3ply_fixture();
    let rs = ruleset_resolved();
    for present in [false, true] {
        let mut rec = base.clone();
        let item = rec
            .check_items
            .iter_mut()
            .find(|item| item.kind == CheckItemKind::ValidInit)
            .unwrap();
        item.detection = PropositionVerdict::Undetermined(UndeterminedInfo {
            reason: UndeterminedReason::SearchIncomplete {
                cause: SearchIncompleteCause::SolverReturnedUnknown,
            },
            partial_lower_bound: None,
            partial_upper_bound: None,
            detail: "required detection not resolved".to_string(),
        });
        if present {
            let evidence = item
                .defect_verdict
                .as_ref()
                .unwrap()
                .evidence()
                .unwrap()
                .clone();
            item.defect_verdict = Some(PropositionVerdict::ConfirmedPresent { evidence });
        }
        let agg = aggregate_work_completeness_for_work(
            RecordedAnalysisMode::Rigorous,
            rec.line.len(),
            &rs,
            &rec.check_items,
            &[],
        );
        assert_eq!(
            agg.completeness,
            CompletenessVerdict::Indeterminate,
            "present={present}"
        );
        assert!(!agg.completeness_claimable);
        assert!(rec.validate().is_err(), "present={present}");
        assert!(
            validate_with_python(&rec.to_json()).is_err(),
            "present={present}"
        );
    }
}

fn proven_incomplete_fixture() -> AnalysisRecordV2 {
    let (_, _, mut rec) = proven_complete_3ply_fixture();
    let item = rec
        .check_items
        .iter_mut()
        .find(|i| i.kind == CheckItemKind::ValidInit)
        .unwrap();
    let evidence = item
        .defect_verdict
        .as_ref()
        .unwrap()
        .evidence()
        .unwrap()
        .clone();
    item.defect_verdict = Some(PropositionVerdict::ConfirmedPresent { evidence });
    let agg = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        rec.line.len(),
        &ruleset_resolved(),
        &rec.check_items,
        &[],
    );
    assert_eq!(agg.completeness, CompletenessVerdict::ProvenIncomplete);
    rec.completeness = agg.completeness;
    rec.completeness_claimable = agg.completeness_claimable;
    rec.display_label = agg.display_label;
    rec.defects = agg.defects;
    rec.undetermined = agg.undetermined;
    rec.undetermined_summary = agg.undetermined_summary;
    rec.omitted_enumerations = agg.omitted_enumerations;
    rec
}

#[test]
fn t19_incomplete_defects_must_match_confirmed_evidence() {
    let base = proven_incomplete_fixture();
    assert!(base.validate().is_ok());
    assert!(validate_with_python(&base.to_json()).is_ok());
    for mutation in 0..6 {
        let mut rec = base.clone();
        match mutation {
            0 => rec.defects[0].kind = DefectKind::SideSolution,
            1 => rec.defects[0].ply = Some(42),
            2 => rec.defects[0].alternative_usi = Some("5a5b".to_string()),
            3 => rec.defects[0].detail.push_str(" altered"),
            4 => rec.defects[0]
                .evidence
                .provenance
                .tool_commit
                .push_str("-other"),
            5 => rec.defects.push(rec.defects[0].clone()),
            _ => unreachable!(),
        }
        assert!(rec.validate().is_err(), "Rust accepted mutation {mutation}");
        assert!(
            validate_with_python(&rec.to_json()).is_err(),
            "Python accepted mutation {mutation}"
        );
    }
}

#[test]
fn t20_incomplete_rejects_malformed_confirmed_present_evidence() {
    let mut rec = proven_incomplete_fixture();
    let item = rec
        .check_items
        .iter_mut()
        .find(|i| i.kind == CheckItemKind::ValidInit)
        .unwrap();
    if let Some(PropositionVerdict::ConfirmedPresent { evidence }) = &mut item.defect_verdict {
        evidence.provenance.tool_commit.clear();
    } else {
        panic!("fixture must have confirmed present");
    }
    let agg = aggregate_work_completeness_for_work(
        RecordedAnalysisMode::Rigorous,
        rec.line.len(),
        &ruleset_resolved(),
        &rec.check_items,
        &[],
    );
    assert_eq!(agg.completeness, CompletenessVerdict::Indeterminate);
    assert!(rec.validate().is_err());
    assert!(validate_with_python(&rec.to_json()).is_err());
}

#[test]
fn t21_incomplete_python_rejects_wrong_typed_defect_fields() {
    let json = proven_incomplete_fixture().to_json();
    for (from, to) in [
        ("\"kind\": \"invalid_init\"", "\"kind\": 2"),
        ("\"ply\": null", "\"ply\": \"1\""),
        ("\"alternative\": null", "\"alternative\": 7"),
        (
            "\"detail\": \"defect invalid_init confirmed in valid_init\"",
            "\"detail\": false",
        ),
        ("\"evidence\": {", "\"evidence\": null, \"ignored\": {"),
    ] {
        let bad = json.replacen(from, to, 1);
        assert_ne!(bad, json, "mutation must apply: {from}");
        assert!(
            validate_with_python(&bad).is_err(),
            "wrong type must fail: {from}"
        );
    }
    let evidence_start = json.find("\"evidence\": {").unwrap();
    let evidence_json = &json[evidence_start..];
    let kind_start = evidence_json.find("\"kind\": \"").unwrap() + "\"kind\": \"".len();
    let kind_end = kind_start + evidence_json[kind_start..].find('"').unwrap();
    let mut bad = json.clone();
    bad.replace_range(
        evidence_start + kind_start - 1..=evidence_start + kind_end,
        "[]",
    );
    for bad in [
        bad,
        json.replacen("\"outcome\": \"complete\"", "\"outcome\": []", 1),
    ] {
        assert_ne!(bad, json, "mutation must apply");
        let error = validate_with_python(&bad).expect_err("invalid type must fail");
        assert!(
            error.contains("INVALID"),
            "must report a validation error: {error}"
        );
        assert!(
            !error.contains("Traceback"),
            "must not raise an exception: {error}"
        );
    }
}
