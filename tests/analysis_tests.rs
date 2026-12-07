//! REQ-008 stage 0: per-ply budgeted alternative checks (0-1),
//! the tool-version stamp (0-2), and the structured analysis
//! record schema (0-3).

use rust_tsume::analysis::{
    tool_commit, AltDiscrepancySummary, AnalysisRecord, BackingKind, CausalClaim, Interpretation,
    UndecidedItem, VariationLine,
};
use rust_tsume::board::{Board, Move};
use rust_tsume::sakui::{
    verify_sakui, verify_sakui_budgeted, AltBudgetPlan, BudgetedSakuiReport, PlyAltRecord,
    PlyBudget, SakuiOutcome,
};

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

/// z076 fixture (same position/line as tests/sakui_tests.rs): the
/// composed line verifies Complete at the default budget.
fn z076() -> (Board, Vec<Move>) {
    let b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    (b, usi_line("7e7b+ 9d9g 7f7c"))
}

#[test]
fn budgeted_uniform_plan_matches_verify_sakui() {
    let (b, line) = z076();
    let plain = verify_sakui(&b, &line);
    assert_eq!(plain.outcome, SakuiOutcome::Complete);
    let report = verify_sakui_budgeted(&b, &line, &AltBudgetPlan::uniform(2_000_000));
    assert!(report.line_valid);
    assert_eq!(report.outcome, SakuiOutcome::Complete);
    assert!(report.holds());
    assert!(report.undecided_plies.is_empty());
    assert_eq!(report.plies.len(), line.len());
    // Per-ply summaries agree with the plain report's AltChecks.
    for rec in &report.plies {
        let plain_check = if rec.defender {
            plain.defences.iter().find(|c| c.ply == rec.ply).unwrap()
        } else {
            plain.attackers.iter().find(|c| c.ply == rec.ply).unwrap()
        };
        assert_eq!(
            rec.alternatives, plain_check.alternatives,
            "ply {}",
            rec.ply
        );
        assert_eq!(
            rec.mating_alternatives, plain_check.mating_alternatives,
            "ply {}",
            rec.ply
        );
        assert_eq!(
            rec.unknown_alternatives, plain_check.unknown_alternatives,
            "ply {}",
            rec.ply
        );
        assert_eq!(rec.ok, plain_check.ok, "ply {}", rec.ply);
        assert!(rec.decided(), "ply {}", rec.ply);
        assert_eq!(rec.fast_budget, 2_000_000);
        assert_eq!(rec.decider_pool, 2_000_000 * 64);
    }
}

#[test]
fn budgeted_zero_budget_records_undecided_plies() {
    let (b, line) = z076();
    let report = verify_sakui_budgeted(&b, &line, &AltBudgetPlan::uniform(0));
    assert!(report.line_valid);
    // Budget exhaustion is Unknown, never a verdict, and the
    // undecided plies are recorded explicitly.
    assert_eq!(report.outcome, SakuiOutcome::Unknown);
    assert!(!report.holds());
    assert!(report.counterexample.is_none());
    assert!(!report.undecided_plies.is_empty());
    for rec in &report.plies {
        assert_eq!(rec.fast_budget, 0);
        assert_eq!(rec.decider_pool, 0);
        if rec.unknown_alternatives > 0 {
            assert!(!rec.decided());
            assert!(!rec.ok, "a ply with unknowns must not be ok");
            assert!(report.undecided_plies.contains(&rec.ply));
        }
    }
}

#[test]
fn budgeted_per_ply_override_applies_budget_per_ply() {
    let (b, line) = z076();
    let mut plan = AltBudgetPlan::uniform(0);
    plan.per_ply.push((
        1,
        PlyBudget {
            fast_nodes: 2_000_000,
            decider_multiplier: 64,
        },
    ));
    let report = verify_sakui_budgeted(&b, &line, &plan);
    let ply1 = &report.plies[0];
    assert_eq!(ply1.fast_budget, 2_000_000);
    assert_eq!(ply1.decider_pool, 2_000_000 * 64);
    // With the full budget, ply 1's alternatives are all decided
    // (the plain verifier completes this line at 2M).
    assert!(ply1.decided(), "ply 1 record: {ply1:?}");
    for rec in &report.plies[1..] {
        assert_eq!(rec.fast_budget, 0, "ply {}", rec.ply);
    }
    // The starved plies keep the outcome Unknown.
    assert_eq!(report.outcome, SakuiOutcome::Unknown);
}

#[test]
fn tool_commit_is_stamped() {
    // build.rs guarantees the stamp exists (a commit, or the
    // literal "unknown" when no source is available); it must
    // never be empty.
    assert!(!tool_commit().is_empty());
}

#[test]
fn record_from_budgeted_validates_and_serializes() {
    let (b, line) = z076();
    let report = verify_sakui_budgeted(&b, &line, &AltBudgetPlan::uniform(2_000_000));
    let record = AnalysisRecord::from_budgeted("z076", &line, &report);
    assert_eq!(record.outcome, SakuiOutcome::Complete);
    assert!(record.undecided.is_empty());
    record.validate().expect("record must validate");
    let json = record.to_json();
    assert!(json.contains("\"schema_version\": 1"), "{json}");
    assert!(json.contains("\"work_id\": \"z076\""), "{json}");
    assert!(
        json.contains(&format!("\"tool_commit\": \"{}\"", tool_commit())),
        "{json}"
    );
    assert!(json.contains("\"outcome\": \"complete\""), "{json}");
    assert!(json.contains("\"undecided\": []"), "{json}");
}

#[test]
fn record_from_starved_run_lists_undecided() {
    let (b, line) = z076();
    let report = verify_sakui_budgeted(&b, &line, &AltBudgetPlan::uniform(0));
    let record = AnalysisRecord::from_budgeted("z076", &line, &report);
    assert_eq!(record.outcome, SakuiOutcome::Unknown);
    assert!(!record.undecided.is_empty());
    record.validate().expect("record must validate");
    let json = record.to_json();
    assert!(json.contains("\"outcome\": \"unknown\""), "{json}");
    assert!(json.contains("\"scope\": \"alternative_checks\""), "{json}");
}

#[test]
fn record_validation_rejects_schema_violations() {
    let (b, line) = z076();
    let report = verify_sakui_budgeted(&b, &line, &AltBudgetPlan::uniform(2_000_000));
    let base = AnalysisRecord::from_budgeted("z076", &line, &report);
    base.validate().unwrap();

    // R-D1 without the equal-length variation count is invalid
    // (the composed defence need not be the unique longest).
    let mut r = base.clone();
    r.plies[1].facts.codes = vec!["R-D1".to_string()];
    assert!(r.validate().is_err());
    r.plies[1].facts.equal_length_variations = Some(6);
    r.validate().unwrap();

    // An interpretation entry without its observation is invalid.
    let mut r = base.clone();
    r.plies[0].interpretation = vec![Interpretation {
        name: "開き王手".to_string(),
        observation: String::new(),
    }];
    assert!(r.validate().is_err());

    // A causal claim must name its plies (its backing kind is
    // mandatory by construction).
    let mut r = base.clone();
    r.causal_claims = vec![CausalClaim {
        claim: "x".to_string(),
        plies: Vec::new(),
        backing: BackingKind::DeciderComplete,
    }];
    assert!(r.validate().is_err());
    r.causal_claims[0].plies = vec![1];
    r.validate().unwrap();

    // A Complete outcome must not hide undecided items.
    let mut r = base.clone();
    r.undecided = vec![UndecidedItem {
        ply: Some(2),
        scope: "alternative_checks".to_string(),
        detail: "not decided".to_string(),
    }];
    assert!(r.validate().is_err());
}

// ---- Stage 1: early-termination record form (stage-0 review
// carry-over) and the variations extension ----

#[test]
fn record_from_early_terminated_report_validates() {
    // The line verification itself ended before any per-ply check
    // ran (refuted -> Incomplete, budget -> Unknown): the report
    // carries no per-ply records, and the skeleton must still
    // cover the whole line and validate, with the early
    // termination stated once at line level.
    let (_b, line) = z076();
    for outcome in [SakuiOutcome::Unknown, SakuiOutcome::Incomplete] {
        let report = BudgetedSakuiReport {
            line_valid: false,
            outcome,
            counterexample: None,
            plies: Vec::new(),
            undecided_plies: Vec::new(),
            cache_stats: Default::default(),
            cascade_stats: Default::default(),
        };
        let record = AnalysisRecord::from_budgeted("z076", &line, &report);
        assert_eq!(record.plies.len(), line.len());
        assert!(record.plies.iter().all(|p| p.facts.alt.is_none()));
        assert!(record.plies.iter().all(|p| p.facts.codes.is_empty()));
        record
            .validate()
            .expect("early-terminated record must validate");
        assert_eq!(record.undecided.len(), 1);
        assert_eq!(record.undecided[0].ply, None);
        assert_eq!(record.undecided[0].scope, "line_verification");
        let json = record.to_json();
        assert!(json.contains("\"scope\": \"line_verification\""), "{json}");
    }
}

#[test]
fn record_from_partial_report_validates() {
    // Defensive form: a report whose per-ply records cover only
    // part of the line still yields a full, valid skeleton; the
    // missing plies are listed as undecided individually.
    let (_b, line) = z076();
    let rec1 = PlyAltRecord {
        ply: 1,
        defender: false,
        alternatives: 3,
        mating_alternatives: 0,
        unknown_alternatives: 0,
        ok: true,
        fast_budget: 10,
        decider_pool: 640,
        fast_nodes_used: 5,
        decider_nodes_used: 7,
        discrepancies: Vec::new(),
    };
    let report = BudgetedSakuiReport {
        line_valid: true,
        outcome: SakuiOutcome::Unknown,
        counterexample: None,
        plies: vec![rec1],
        undecided_plies: Vec::new(),
        cache_stats: Default::default(),
        cascade_stats: Default::default(),
    };
    let record = AnalysisRecord::from_budgeted("z076", &line, &report);
    record.validate().expect("partial record must validate");
    assert!(record.plies[0].facts.alt.is_some());
    assert!(record.plies[1].facts.alt.is_none());
    assert!(record.undecided.iter().any(|u| u.ply == Some(2)));
    assert!(record.undecided.iter().any(|u| u.ply == Some(3)));
}

#[test]
fn record_validation_rejects_unknown_without_undecided() {
    // Stage-1 rule (schema sec. 4.7): an Unknown outcome must
    // name what is undecided.
    let (b, line) = z076();
    let report = verify_sakui_budgeted(&b, &line, &AltBudgetPlan::uniform(2_000_000));
    let mut r = AnalysisRecord::from_budgeted("z076", &line, &report);
    r.outcome = SakuiOutcome::Unknown;
    assert!(r.undecided.is_empty());
    assert!(r.validate().is_err());
}

#[test]
fn record_variations_validate_and_serialize() {
    let (b, line) = z076();
    let report = verify_sakui_budgeted(&b, &line, &AltBudgetPlan::uniform(2_000_000));
    let mut r = AnalysisRecord::from_budgeted("z076", &line, &report);
    // The key is omitted while no variation is stored (records
    // without the stage-1 extension stay byte-identical in shape).
    assert!(!r.to_json().contains("\"variations\""));
    r.plies[1].facts.variations = vec![VariationLine {
        alternative: "9d8g".to_string(),
        line: vec!["9d8g".to_string(), "7f7c".to_string()],
        nominal_plies: 2,
    }];
    r.validate().unwrap();
    assert!(r.to_json().contains("\"variations\""));
    // The stored line must start with its alternative.
    let mut bad = r.clone();
    bad.plies[1].facts.variations[0].line[0] = "9d9g".to_string();
    assert!(bad.validate().is_err());
    // The alternative must not be the line move itself.
    let mut bad = r.clone();
    bad.plies[1].facts.variations[0].alternative = "9d9g".to_string();
    bad.plies[1].facts.variations[0].line[0] = "9d9g".to_string();
    assert!(bad.validate().is_err());
    // nominal_plies must lie within the stored line.
    let mut bad = r.clone();
    bad.plies[1].facts.variations[0].nominal_plies = 3;
    assert!(bad.validate().is_err());
}

#[test]
fn record_discrepancies_validate_and_serialize() {
    let (b, line) = z076();
    let report = verify_sakui_budgeted(&b, &line, &AltBudgetPlan::uniform(2_000_000));
    let mut r = AnalysisRecord::from_budgeted("z076", &line, &report);
    // z076 has no fast/decider disagreement: the key is omitted
    // (records without the stage-2 extension keep their shape).
    assert!(!r.to_json().contains("\"discrepancies\""));
    let idx = r
        .plies
        .iter()
        .position(|p| p.facts.alt.is_some())
        .expect("z076 has alternative summaries");
    let line_mv = r.plies[idx].facts.mv.clone();
    r.plies[idx].facts.alt.as_mut().unwrap().discrepancies = vec![AltDiscrepancySummary {
        alternative: "P*5e".to_string(),
        fast: "no".to_string(),
        decider: "yes".to_string(),
        kind: Some("futile_interposition_fold".to_string()),
    }];
    r.validate().expect("a well-formed discrepancy validates");
    assert!(r.to_json().contains("\"discrepancies\""));
    // A "discrepancy" whose two verdicts agree is not one.
    let mut bad = r.clone();
    bad.plies[idx].facts.alt.as_mut().unwrap().discrepancies[0].decider = "no".to_string();
    assert!(bad.validate().is_err());
    // Verdicts come from the yes / no / unknown vocabulary.
    let mut bad = r.clone();
    bad.plies[idx].facts.alt.as_mut().unwrap().discrepancies[0].fast = "maybe".to_string();
    assert!(bad.validate().is_err());
    // The alternative must not be the line move itself.
    let mut bad = r.clone();
    bad.plies[idx].facts.alt.as_mut().unwrap().discrepancies[0].alternative = line_mv;
    assert!(bad.validate().is_err());
}
