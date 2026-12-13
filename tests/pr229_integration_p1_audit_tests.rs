//! Regression and cross-cutting boundary audit tests for Issue #254 (PR #229
//! integration P1 fixes).
//!
//! Every test here targets a defect found in `integration/pr229-main-merge`
//! (`b1c1c26a`):
//! - P1-1: `StrictOnlyNo` / `analyze_line_controlled` falsely certifying
//!   `Verdict::No` on futile interpositions, failing to match `analyze_line`,
//!   and suppressing `AltDiscrepancy` telemetry in `verify_sakui`.
//! - P1-2: `analyze_line_controlled` hardcoding `futile_interposition: false`
//!   and leaving `futile_undetermined: true` even with full budget, plus
//!   uncontrolled cancellation/budget handling inside collapse/min-mate helpers.
//! - P1-3: `classify_variations_controlled_with_usage` ignoring `stop`/
//!   `deadline`/`total_budget` on non-basic `CountingModel`, running `dfpn::solve`
//!   outside `Control`, missing cancellation checks in `evaluate_defender_nr`,
//!   and marking `inspection_completed = true` after partial/unknown paths.
//! - Cross-cutting: `Solver::solve_defender_persistent` PV-retry double-budget
//!   and dropped first-pass node accounting, and borrowed `&AtomicBool` stop
//!   propagation through `analyze_line_controlled` / `DeciderCascade`.

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{classify_check_outcome, Completeness, Defect, MateStatus};
use rust_tsume::convention::ConventionRuleset;
use rust_tsume::derive::{derive_sakui, derive_sakui_controlled, SakuiOutcome as DeriveOutcome};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::sakui::{
    analyze_line, analyze_line_budgeted, analyze_line_budgeted_controlled_with_usage,
    analyze_line_controlled, analyze_line_controlled_with_usage, classify_variations,
    classify_variations_controlled_with_usage, defender_uniqueness, verify_sakui_budgeted,
    AltBudgetPlan, CountingModel, DeciderCascadeConfig, DefenderBranchKind, DefenderUniqueness,
    DiscrepancyKind, FutileStatus, PlyBudget, SakuiOutcome, Verdict,
};
use rust_tsume::solver::{SolveResult, Solver};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

type LineVerdictMap = BTreeMap<(usize, String), (Verdict, Option<usize>, bool, bool)>;

fn verdict_map(analysis: &rust_tsume::sakui::LineAnalysis) -> LineVerdictMap {
    let mut map = BTreeMap::new();
    for p in &analysis.plies {
        for a in &p.alternatives {
            map.insert(
                (p.ply, a.mv.to_usi()),
                (
                    a.verdict,
                    a.mate_in,
                    a.futile_interposition,
                    a.futile_undetermined,
                ),
            );
        }
    }
    map
}

/// P1-1 & P1-2: In `b1c1c26a`, `analyze_line_controlled` lacked `DeciderCascade`
/// and hardcoded `futile_interposition: false`. On an interposition whose
/// child position fails strictly (`FastVerdict::NominalNo`), it falsely
/// certified `Verdict::No` (escape) instead of overturning it as a futile
/// interposition (`Verdict::Yes, futile_interposition: true`). On `z086` tail,
/// it also failed to match `analyze_line` and broke `DefenderUniqueness::Unique`.
#[test]
fn p1_1_and_p1_2_controlled_futile_interposition_not_falsely_no_and_matches_conventional() {
    // 1) Root interposition `P*1c` collapses to 0 plies via `1i1c`, while
    // `Solver::new(100_000).solve(&after_inter, 1)` returns `NoMateWithinDepth`
    // (the child-only strict check sees no further interpositions -> NominalNo).
    let board = Board::from_sfen("8k/9/9/6B2/6L2/9/9/9/7R1 b p 1").unwrap();
    let line = usi_line("2i1i 1a2a 3d1b+");

    let conv = analyze_line(&board, &line, 200_000);
    let (ctrl, usage) =
        analyze_line_controlled_with_usage(&board, &line, 200_000, Some(2_000_000), None, None);

    assert!(conv.line_valid && ctrl.line_valid);
    assert!(usage.total() <= 2_000_000);
    assert_eq!(
        verdict_map(&ctrl),
        verdict_map(&conv),
        "controlled and conventional analyze_line must match with sufficient budget"
    );
    let p_1c = ctrl.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "P*1c")
        .expect("P*1c must be listed at ply 2");
    assert_eq!(p_1c.verdict, Verdict::Yes);
    assert!(p_1c.futile_interposition);
    assert!(!p_1c.futile_undetermined);

    // 2) `z086` tail: all 18 file-2 interpositions are futile (`Verdict::Yes`,
    // `futile_interposition: true`, `mate_in: Some(2)`), leaving `Unique`.
    let z086_root =
        Board::from_sfen("8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1").unwrap();
    let full_line =
        usi_line("3f2f N*3g 3h3g 3d2d N*1f 2d1d 3g3d 3b3d 1f2d 1d2d N*3f 3d3f 2f3f 2d3d L*3e");
    let mut tail_board = z086_root;
    for &mv in &full_line[..12] {
        tail_board = tail_board.apply(mv);
    }
    let tail_line = &full_line[12..];

    let conv_z086 = analyze_line(&tail_board, tail_line, 20_000);
    let ctrl_z086 =
        analyze_line_controlled(&tail_board, tail_line, 200_000, Some(2_000_000), None, None);
    assert_eq!(defender_uniqueness(&conv_z086), DefenderUniqueness::Unique);
    assert_eq!(defender_uniqueness(&ctrl_z086), DefenderUniqueness::Unique);
    assert_eq!(verdict_map(&ctrl_z086), verdict_map(&conv_z086));

    // End-to-end `derive_sakui` + `check` under `STRICT_DEFENDER` on `z086` tail:
    // before the fix, `futile_interposition: false` / `Verdict::No` broke
    // `DefenderUniqueness::Unique` (leaving `Undetermined` / `Unknown`).
    let derived = derive_sakui(&tail_board, 200_000, 2_000_000);
    let checked = classify_check_outcome(&tail_board, derived, &ConventionRuleset::STRICT_DEFENDER);
    assert_eq!(checked.mate_status, MateStatus::ProvenMate);
    assert!(!checked.non_limited_defence);
    assert!(!checked.unverified.defender_uniqueness_undetermined);
    assert!(!checked.defects.contains(&Defect::NonLimitedDefence));
}

/// P1-1 & P1-2: Controlled `analyze_line` on a non-futile interposition
/// (`L*1g 1c2d G*2e`, alt `P*1e`, where collapse capture hits `StrictOnlyNo`)
/// must resolve `futile_undetermined` to `false` and `defender_uniqueness` to
/// `Unique` with full budget (matching `analyze_line`), while staying
/// `Undetermined` / `Completeness::Unknown` when starved. Also verifies an
/// equal-length `NotUnique` case certifies `Defect::NonLimitedDefence` ->
/// `Completeness::Incomplete` under `STRICT_DEFENDER`.
#[test]
fn p1_1_and_p1_2_controlled_non_futile_interposition_resolves_and_starved_stays_unknown() {
    let board = Board::from_sfen("9/7sl/6lpk/6n2/6l2/6GN1/6s2/9/4K4 b GL2p 1").unwrap();
    let line = usi_line("L*1g 1c2d G*2e");

    let conv = analyze_line(&board, &line, 100_000);
    let ctrl = analyze_line_controlled(&board, &line, 100_000, Some(1_000_000), None, None);
    assert_eq!(defender_uniqueness(&conv), DefenderUniqueness::Unique);
    assert_eq!(
        defender_uniqueness(&ctrl),
        DefenderUniqueness::Unique,
        "controlled analyze_line must resolve P*1e collapse and certify Unique"
    );
    assert_eq!(verdict_map(&ctrl), verdict_map(&conv));

    let p_1e = ctrl.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "P*1e")
        .unwrap();
    assert_eq!(p_1e.verdict, Verdict::Yes);
    assert!(p_1e.futile_interposition);
    assert!(!p_1e.futile_undetermined);
    assert!(p_1e.mate_in.is_some());

    // Interior futile interposition (5a4a has strict=5, nominal=3):
    // `analyze_line_controlled` must measure nominal 3 (matching `analyze_line`)
    // instead of mixing strict/nominal scales.
    let int_board = Board::from_sfen("p3k2p1/n1nl2p1G/4K2P1/GS6R/NN7/9/9/9/9 b Pp 1").unwrap();
    let int_line = usi_line("P*5b 5a6a 8e7c 6a7a 9e8c 7a8b 9d9c");
    let int_conv = analyze_line(&int_board, &int_line, 100_000);
    let int_ctrl =
        analyze_line_controlled(&int_board, &int_line, 100_000, Some(2_000_000), None, None);
    assert_eq!(defender_uniqueness(&int_conv), DefenderUniqueness::Unique);
    assert_eq!(defender_uniqueness(&int_ctrl), DefenderUniqueness::Unique);
    assert_eq!(verdict_map(&int_ctrl), verdict_map(&int_conv));
    let alt_4a = int_ctrl.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "5a4a")
        .unwrap();
    assert_eq!(alt_4a.mate_in, Some(3));

    // Budget-starved `analyze_line_controlled`: collapse stays undetermined -> `Undetermined`.
    let starved = analyze_line_controlled(&board, &line, 1, Some(40), None, None);
    assert_eq!(
        defender_uniqueness(&starved),
        DefenderUniqueness::Undetermined
    );
    for a in &starved.plies[1].alternatives {
        assert!(
            !a.futile_interposition,
            "starved analysis must never fabricate futile_interposition"
        );
    }

    // Budget-starved `derive_sakui` + `STRICT_DEFENDER` on `int_board` (7-ply
    // unique mate with defender plies) stays `Completeness::Unknown`.
    let derived_starved = derive_sakui(&int_board, 200_000, 10);
    let checked_starved = classify_check_outcome(
        &int_board,
        derived_starved,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert_eq!(checked_starved.mate_status, MateStatus::ProvenMate);
    assert!(
        checked_starved.unverified.defender_uniqueness_undetermined,
        "expected defender_uniqueness_undetermined=true, got completeness={:?} defects={:?} non_limited={} unverified={:?} sol={:?}",
        checked_starved.completeness,
        checked_starved.defects,
        checked_starved.non_limited_defence,
        checked_starved.unverified,
        checked_starved.solution
    );
    assert_eq!(checked_starved.completeness, Completeness::Unknown);

    // Full-budget `derive_sakui` + `STRICT_DEFENDER` on equal-length
    // defender-variation position certifies `NonLimitedDefence` -> `Incomplete`.
    let hendo_board = Board::from_sfen("8k/9/9/9/9/9/9/9/4R1L2 b G 1").unwrap();
    let derived_hendo = derive_sakui(&hendo_board, 200_000, 3_000_000);
    let checked_hendo = classify_check_outcome(
        &hendo_board,
        derived_hendo,
        &ConventionRuleset::STRICT_DEFENDER,
    );
    assert!(checked_hendo.non_limited_defence);
    assert!(checked_hendo.defects.contains(&Defect::NonLimitedDefence));
    assert_eq!(checked_hendo.completeness, Completeness::Incomplete);
}

/// P1-1: `StrictOnlyNo` must never be converted to nominal `Verdict::No` without
/// nominal verification, AND `verify_sakui` must preserve `AltDiscrepancy`
/// telemetry when `StrictOnlyNo` is overturned by the nominal decider.
#[test]
fn p1_1_strict_only_no_never_certifies_nominal_no_and_preserves_discrepancies() {
    // On `z123` ply 4 (slice starting at ply 3 `G*5h`), defender move `6g5h`
    // is refuted strictly via an interposition evasion (`StrictOnlyNo`) and
    // overturned to `Yes` by the nominal decider.
    // On `b1c1c26a`, `verify_sakui_impl` converted `StrictOnlyNo` to `Unknown`
    // before checking `fast_verdict == Verdict::No`, silently dropping the
    // discrepancy!
    let z123_root =
        Board::from_sfen("9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1").unwrap();
    let full_line = usi_line("B*9d G*8e G*5h 6g7g 7e7f 8e7f 8c8f+ 7f8f 5h6g");
    let mut tail_board = z123_root;
    for &mv in &full_line[..2] {
        tail_board = tail_board.apply(mv);
    }
    let tail_line = &full_line[2..];

    let report = verify_sakui_budgeted(&tail_board, tail_line, &AltBudgetPlan::uniform(2_000_000));
    assert_eq!(report.outcome, SakuiOutcome::Complete);
    let ply2 = &report.plies[1]; // original ply 4 (`6g7g` chosen)
    let disc = ply2
        .discrepancies
        .iter()
        .find(|d| d.mv.to_usi() == "6g5h")
        .expect("6g5h StrictOnlyNo -> nominal Yes overturn must be recorded in discrepancies");
    assert_eq!(disc.fast, Verdict::No);
    assert_eq!(disc.decider, Verdict::Yes);
    assert_eq!(disc.kind, DiscrepancyKind::NominalOverturn);

    // Without decider budget (`decider_multiplier = 0`), `StrictOnlyNo` on
    // `6g5h` must remain `Verdict::Unknown` (NEVER `Verdict::No`).
    let no_decider_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 200_000,
            decider_multiplier: 0,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: None,
    };
    let (_, candidates) = rust_tsume::sakui::verify_sakui_budgeted_with_candidates(
        &tail_board,
        tail_line,
        &no_decider_plan,
    );
    let (_, _, v_6g5h) = candidates
        .iter()
        .find(|(ply, mv, _)| *ply == 2 && mv.to_usi() == "6g5h")
        .expect("6g5h candidate");
    assert_eq!(
        *v_6g5h,
        Verdict::Unknown,
        "without nominal decider, StrictOnlyNo must stay Unknown and never become Verdict::No"
    );

    let no_decider_analysis = analyze_line_budgeted(&tail_board, tail_line, &no_decider_plan);
    let alt_6g5h = no_decider_analysis.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "6g5h")
        .unwrap();
    assert_eq!(alt_6g5h.verdict, Verdict::Unknown);
}

/// P1-3: `classify_variations_controlled_with_usage` must honour `stop`,
/// `deadline`, and `total_budget` across ALL counting models (including
/// `MudaaiBranchExclusion` / `MudaaiZeroCost`), charge `DfpnSolver` via
/// `solve_controlled`, never mark `inspection_completed = true` after partial
/// or unknown chosen-eval runs, and match `classify_variations` under
/// sufficient budget.
#[test]
fn p1_3_classify_variations_controlled_honors_budget_stop_deadline_across_all_models() {
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(200_000);
    let line = match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => pv,
        other => panic!("expected corridor mate, got {other:?}"),
    };

    // 1. Non-basic `CountingModel::MudaaiBranchExclusion` previously used
    // `Control::unlimited()` inside `classify_variations_inner`, ignoring
    // `stop`, `deadline`, and `total_budget = Some(0)`.
    let stop_true = Arc::new(AtomicBool::new(true));
    let (r_mudaai_stop, u_mudaai_stop) = classify_variations_controlled_with_usage(
        &board,
        &line,
        50_000,
        50_000,
        CountingModel::MudaaiBranchExclusion,
        &ConventionRuleset::DEFAULT,
        Some(100_000),
        Some(stop_true.clone()),
        None,
    );
    assert!(!r_mudaai_stop.line_valid);
    assert!(!r_mudaai_stop.inspection_completed);
    assert_eq!(u_mudaai_stop, 0);

    let past = Instant::now() - Duration::from_millis(1);
    let (r_mudaai_past, u_mudaai_past) = classify_variations_controlled_with_usage(
        &board,
        &line,
        50_000,
        50_000,
        CountingModel::MudaaiZeroCost,
        &ConventionRuleset::DEFAULT,
        Some(100_000),
        None,
        Some(past),
    );
    assert!(!r_mudaai_past.line_valid);
    assert!(!r_mudaai_past.inspection_completed);
    assert_eq!(u_mudaai_past, 0);

    let (r_mudaai_zero, u_mudaai_zero) = classify_variations_controlled_with_usage(
        &board,
        &line,
        50_000,
        50_000,
        CountingModel::MudaaiBranchExclusion,
        &ConventionRuleset::DEFAULT,
        Some(0),
        None,
        None,
    );
    assert!(!r_mudaai_zero.line_valid);
    assert!(!r_mudaai_zero.inspection_completed);
    assert_eq!(u_mudaai_zero, 0);

    // 2. BasicAllLegal with pre-set stop, expired deadline, `Some(0)` budget,
    // and tight positive budget.
    let (r_basic_stop, u_basic_stop) = classify_variations_controlled_with_usage(
        &board,
        &line,
        50_000,
        50_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(100_000),
        Some(stop_true),
        None,
    );
    assert!(!r_basic_stop.inspection_completed);
    assert_eq!(u_basic_stop, 0);

    let (r_basic_past, u_basic_past) = classify_variations_controlled_with_usage(
        &board,
        &line,
        50_000,
        50_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(100_000),
        None,
        Some(past),
    );
    assert!(!r_basic_past.inspection_completed);
    assert_eq!(u_basic_past, 0);

    let (r_basic_zero, u_basic_zero) = classify_variations_controlled_with_usage(
        &board,
        &line,
        50_000,
        50_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(0),
        None,
        None,
    );
    assert!(!r_basic_zero.inspection_completed);
    assert_eq!(u_basic_zero, 0);

    // 3. `derive_sakui_controlled` cumulative budget invariant across Stages 4-7
    // + `classify_variations` under `alt_budget`.
    let small_alt = 500u64;
    match derive_sakui_controlled(&board, 200_000, small_alt, None, None) {
        DeriveOutcome::Derived(d) => {
            assert!(
                d.stage4_to_7_usage.total() <= small_alt,
                "Stages 4-7 + classify_variations total ({}) must be <= alt_budget ({small_alt})",
                d.stage4_to_7_usage.total()
            );
        }
        other => panic!("expected Derived on corridor board, got {other:?}"),
    }

    // 4. Controlled vs conventional equivalence with sufficient budget.
    let hendo_board = Board::from_sfen("2n1k1n2/9/2PpPpP2/4P4/9/9/9/9/9 b SG 1").unwrap();
    let hendo_line = usi_line("S*5b 5a4b G*3b");
    let conv_vc = classify_variations(&hendo_board, &hendo_line, 50_000, 50_000);
    let (ctrl_vc, ctrl_used) = classify_variations_controlled_with_usage(
        &hendo_board,
        &hendo_line,
        50_000,
        50_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(1_000_000),
        None,
        None,
    );
    assert!(ctrl_used <= 1_000_000);
    assert_eq!(ctrl_vc, conv_vc);
    assert!(ctrl_vc
        .defender_branches
        .iter()
        .any(|b| matches!(b.kind, DefenderBranchKind::Hendo { .. })));

    // 5. Tiny `total_budget = Some(5)` on a multi-step position where
    // `chosen_eval` and/or branches run out of budget: `inspection_completed`
    // must remain `false` and unexamined branches must be `Undetermined`.
    let (r_tiny, u_tiny) = classify_variations_controlled_with_usage(
        &board,
        &line,
        50_000,
        50_000,
        CountingModel::BasicAllLegal,
        &ConventionRuleset::DEFAULT,
        Some(5),
        None,
        None,
    );
    assert!(u_tiny <= 5, "used {u_tiny} must be <= 5");
    assert!(!r_tiny.inspection_completed);
}

/// Cross-cutting audit: `Solver::solve_defender_persistent` must cap its PV
/// verification safety-net re-search to `node_limit - first_nodes` and return
/// `first_nodes + retry_nodes` (mirroring PR #229 fix9 on `solve_persistent`).
#[test]
fn cross_audit_solver_defender_pv_retry_caps_budget_and_sums_nodes() {
    // 1. Completed retry sums first_nodes + retry_pass_nodes.
    let corr_root = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mut dfpn = DfpnSolver::new(200_000);
    let corr_pv = match dfpn.solve(&corr_root) {
        DfpnResult::Mate { pv, .. } => pv,
        other => panic!("corridor solve must mate, got {other:?}"),
    };
    let after_first = corr_root.apply(corr_pv[0]);
    let rem_plies = corr_pv.len() - 1;

    let mut reference = Solver::new(500_000);
    reference.set_exclude_mudaai(false);
    let first_nodes = match reference.solve_defender_persistent(&after_first, rem_plies, 500_000) {
        SolveResult::Mate { nodes, .. } => nodes,
        other => panic!("corridor after first move must mate in {rem_plies} plies, got {other:?}"),
    };
    assert_eq!(reference.retry_telemetry().retries, 0);

    let mut forced = Solver::new(500_000);
    forced.set_exclude_mudaai(false);
    forced.set_force_safety_net_retry(true);
    let res = forced.solve_defender_persistent(&after_first, rem_plies, 500_000);
    let tel = forced.retry_telemetry();
    assert_eq!(tel.retries, 1);
    assert_eq!(tel.first_pass_nodes, first_nodes);
    assert!(tel.retry_pass_nodes > 0);
    match res {
        SolveResult::Mate { nodes, .. } => {
            assert_eq!(
                nodes,
                tel.first_pass_nodes + tel.retry_pass_nodes,
                "solve_defender_persistent must report sum of first pass and retry pass"
            );
        }
        other => panic!("expected Mate after completed defender retry, got {other:?}"),
    }

    // 2. Capped retry on z010 after `3h4g` (18-ply defender mate): table-on
    // needs far fewer nodes than table-off, so `delta = 500` caps the retry.
    let z010 =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let z010_def = z010.apply(Move::from_usi("3h4g").unwrap());
    let mut base = Solver::new(5_000_000);
    base.set_exclude_mudaai(false);
    let z010_first = match base.solve_defender_persistent(&z010_def, 18, 5_000_000) {
        SolveResult::Mate { nodes, .. } => nodes,
        other => panic!("z010 after 3h4g must mate in 18 plies, got {other:?}"),
    };

    let delta = 500u64;
    let limit = z010_first + delta;
    let mut capped = Solver::new(limit);
    capped.set_exclude_mudaai(false);
    capped.set_force_safety_net_retry(true);
    let capped_res = capped.solve_defender_persistent(&z010_def, 18, limit);
    let capped_tel = capped.retry_telemetry();
    assert_eq!(capped_tel.retries, 1);
    assert_eq!(capped_tel.first_pass_nodes, z010_first);
    assert_eq!(
        capped_tel.retry_pass_nodes,
        delta + 1,
        "defender retry must be capped to remaining {delta} nodes"
    );
    match capped_res {
        SolveResult::Unknown { nodes } => {
            assert_eq!(
                nodes,
                capped_tel.first_pass_nodes + capped_tel.retry_pass_nodes
            );
            assert_eq!(nodes, limit + 1);
        }
        other => panic!("capped defender retry must return Unknown, got {other:?}"),
    }
}

/// Cross-cutting audit: a pre-set borrowed `&AtomicBool` stop flag passed into
/// `analyze_line_controlled_with_usage` must cancel cleanly without executing
/// any solver work.
#[test]
fn cross_audit_borrowed_stop_propagates_to_analyze_line_controlled() {
    let board = Board::from_sfen("8k/9/9/6B2/6L2/9/9/9/7R1 b p 1").unwrap();
    let line = usi_line("2i1i 1a2a 3d1b+");
    let stop = AtomicBool::new(true);
    let (analysis, usage) = analyze_line_controlled_with_usage(
        &board,
        &line,
        200_000,
        Some(2_000_000),
        Some(&stop),
        None,
    );
    assert!(!analysis.line_valid);
    assert_eq!(usage.total(), 0);
    assert_eq!(
        defender_uniqueness(&analysis),
        DefenderUniqueness::Undetermined
    );
}

/// P1-2 / Issue #258 (B改): a moving interposition (移動合, `mv.from.is_some()`)
/// that already mates directly within the nominal remaining length (`2a2b` on
/// `6Spk`) AND admits a checking capture (`6f2b+`) must NOT collapse into a
/// futile drop (`Verdict::Yes`, `futile_interposition == false`), while its
/// `U(x)` classification stays `FutileStatus::Undetermined` (`mate_in == None`,
/// `defender_uniqueness == DefenderUniqueness::Undetermined`) across normal,
/// controlled, and budget-split decider paths — and genuine drop futile
/// interpositions (`P*1c`) still collapse as `Futile`.
#[test]
fn p1_2_moving_interposition_not_collapsed_when_mating_directly_and_budget_independent() {
    let board = Board::from_sfen("6Spk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let line = usi_line("5e5d 1a1b 2d1c");

    // 1. Conventional vs controlled analyze_line agree: direct mate (`Verdict::Yes`),
    //    not collapsed (`!futile_interposition`), and `U(x)` stays `Undetermined`
    //    propagating to `DefenderUniqueness::Undetermined`.
    let conv = analyze_line(&board, &line, 200_000);
    let ctrl = analyze_line_controlled(&board, &line, 200_000, Some(2_000_000), None, None);
    assert!(conv.line_valid && ctrl.line_valid);
    assert_eq!(verdict_map(&ctrl), verdict_map(&conv));
    for (label, analysis) in [("conv", &conv), ("ctrl", &ctrl)] {
        let alt_2a2b = analysis.plies[1]
            .alternatives
            .iter()
            .find(|a| a.mv.to_usi() == "2a2b")
            .expect("2a2b must be a defender alternative at ply 2");
        assert_eq!(alt_2a2b.verdict, Verdict::Yes, "{label}");
        assert!(
            !alt_2a2b.futile_interposition,
            "{label}: moving interposition 2a2b must not collapse as futile"
        );
        assert!(alt_2a2b.futile_undetermined, "{label}");
        assert_eq!(
            alt_2a2b.futile_status(),
            FutileStatus::Undetermined,
            "{label}"
        );
        assert_eq!(alt_2a2b.mate_in, None, "{label}");
        assert_eq!(
            defender_uniqueness(analysis),
            DefenderUniqueness::Undetermined,
            "{label}"
        );
    }

    // 2. Budget-split independence: starving `fast_nodes: 1` so `2a2b` falls
    // through to `decide_defence_alternative` must produce the exact same
    // result via both `analyze_line_budgeted` and
    // `analyze_line_budgeted_controlled_with_usage` (and match `conv`/`ctrl`).
    let decider_plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 1,
            decider_multiplier: 100_000,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: Some(2_000_000),
    };
    let budgeted = analyze_line_budgeted(&board, &line, &decider_plan);
    let (budgeted_ctrl, usage) =
        analyze_line_budgeted_controlled_with_usage(&board, &line, &decider_plan, None, None);
    assert!(budgeted.line_valid && budgeted_ctrl.line_valid);
    assert!(usage.total() <= 2_000_000);
    assert_eq!(verdict_map(&budgeted_ctrl), verdict_map(&budgeted));
    assert_eq!(verdict_map(&budgeted), verdict_map(&conv));
    for (label, analysis) in [("budgeted", &budgeted), ("budgeted_ctrl", &budgeted_ctrl)] {
        let alt_2a2b = analysis.plies[1]
            .alternatives
            .iter()
            .find(|a| a.mv.to_usi() == "2a2b")
            .expect("2a2b must be a defender alternative at ply 2");
        assert_eq!(alt_2a2b.verdict, Verdict::Yes, "{label}");
        assert!(!alt_2a2b.futile_interposition, "{label}");
        assert!(alt_2a2b.futile_undetermined, "{label}");
        assert_eq!(
            alt_2a2b.futile_status(),
            FutileStatus::Undetermined,
            "{label}"
        );
        assert_eq!(alt_2a2b.mate_in, None, "{label}");
        assert_eq!(
            defender_uniqueness(analysis),
            DefenderUniqueness::Undetermined,
            "{label}"
        );
    }

    // 3. Starvation soundness: 0 budget leaves `2a2b` Unknown and `Undetermined`.
    let starved_total = analyze_line_controlled(&board, &line, 0, Some(0), None, None);
    assert!(!starved_total.line_valid);
    assert_eq!(
        defender_uniqueness(&starved_total),
        DefenderUniqueness::Undetermined
    );

    let starved = analyze_line_controlled(&board, &line, 0, None, None, None);
    assert!(starved.line_valid);
    let starved_2a2b = starved.plies[1]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "2a2b")
        .expect("2a2b must be listed under zero per-query budget");
    assert_eq!(starved_2a2b.verdict, Verdict::Unknown);
    assert_eq!(starved_2a2b.mate_in, None);
    assert_eq!(
        defender_uniqueness(&starved),
        DefenderUniqueness::Undetermined
    );

    // 4. Drop interposition `P*1c` still collapses as `Futile` under both paths.
    let drop_board = Board::from_sfen("7sl/6lpk/6n2/6lR1/6GN1/9/9/9/4K4 b p 1").unwrap();
    let drop_line = usi_line("2d1d 1b2c 3e2d");
    let drop_conv = analyze_line(&drop_board, &drop_line, 100_000);
    let drop_ctrl = analyze_line_controlled(
        &drop_board,
        &drop_line,
        100_000,
        Some(1_000_000),
        None,
        None,
    );
    assert_eq!(verdict_map(&drop_ctrl), verdict_map(&drop_conv));
    for (label, analysis) in [("drop_conv", &drop_conv), ("drop_ctrl", &drop_ctrl)] {
        let p_1c = analysis.plies[1]
            .alternatives
            .iter()
            .find(|a| a.mv.to_usi() == "P*1c")
            .expect("P*1c must be a defender alternative at ply 2");
        assert_eq!(p_1c.verdict, Verdict::Yes, "{label}");
        assert!(p_1c.futile_interposition, "{label}");
        assert!(!p_1c.futile_undetermined, "{label}");
        assert_eq!(p_1c.mate_in, Some(0), "{label}");
        assert_eq!(
            defender_uniqueness(analysis),
            DefenderUniqueness::Unique,
            "{label}"
        );
    }
}
