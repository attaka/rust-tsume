//! Regression tests for budget, total-cap, deadline, and cancellation
//! propagation across `check_composition` / `derive_sakui` sub-stages
//! (PR #229 z140 `--check` timeout fix and Codex re-review fixes).

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{
    check_composition_with_control, check_composition_with_control_and_usage, Completeness,
    MateStatus,
};
use rust_tsume::control::{Control, StopReason};
use rust_tsume::convention::{CertificationStatus, ClaimKind, ConventionRuleset, UniquenessPolicy};
use rust_tsume::derive::{
    check_yozume_on_line_controlled_with_usage, derive_sakui_controlled,
    SakuiOutcome as DeriveOutcome,
};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, RootRebuildBudget, SolveMode};
use rust_tsume::movegen::{checking_moves, evasion_moves, is_mated};
use rust_tsume::mudaai::{filter_pv_controlled, select_nominal_pv_with_limit};
use rust_tsume::proof::verify_proof_dag_covering;
use rust_tsume::sakui::{
    analyze_line_controlled, analyze_line_controlled_with_usage, defender_uniqueness,
    evaluate_unbounded_check_candidate_controlled, verify_sakui_budgeted_controlled_with_usage,
    verify_sakui_controlled, AltBudgetPlan, DeciderCascadeConfig, DeciderMode, DefenderUniqueness,
    PlyBudget, ProofBound, SakuiOutcome,
};
use rust_tsume::shortest::MinimizationPolicy;
use rust_tsume::solver::{SolveResult, Solver};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn parse_line(moves: &[&str]) -> Vec<Move> {
    moves
        .iter()
        .map(|s| Move::from_usi(s).expect("valid USI move"))
        .collect()
}

/// The 3-ply synthetic mate board (see `three_ply_board_and_line`).
fn three_ply_board() -> Board {
    Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap()
}

/// 3-ply synthetic mate with multiple attacker checks and defender evasions.
fn three_ply_board_and_line() -> (Board, Vec<Move>) {
    // 3-ply synthetic mate from `issue223_stage3_yozume_r0_tests`.
    let board = Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(100_000);
    match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => {
            assert!(pv.len() >= 3, "expected >=3 ply mate, got {}", pv.len());
            (board, pv)
        }
        other => panic!("expected 3-ply mate, got {other:?}"),
    }
}

/// 1-ply mate (`G*5e`) with defender king on `5f` (outside promotion zone,
/// so `4g`/`6g` knights — defended by the `5h` gold — guard `5e` without
/// creating promoted-knight checks) and an alternative distant rook check
/// (`6a5a`) allowing 4-square drop interpositions (`S*5b`..`S*5e`),
/// exercising `is_mate_modulo_controlled` inside `defender_fails` at `plies == 0`.
fn interposition_board_and_line() -> (Board, Vec<Move>) {
    let board = Board::from_sfen("3R5/9/9/9/3p1p3/3pkp3/3NpN3/4G4/4K4 b Gs 1").unwrap();
    let line = parse_line(&["G*5e"]);
    (board, line)
}

/// Replicate the raw solver visits billed by Pass 1 / Pass 2 of
/// `evaluate_unbounded_check_candidate_controlled` using fresh solvers
/// (same config: `new(per_evasion)`, `set_tt_mb(4)`, `set_proof_only(true)`),
/// mirroring the early exits on no-check escape / NoMate / Unknown.
///
/// The shared-Control run must bill strictly more than this raw sum because
/// `DfpnSolver::solve_controlled` also charges its certificate extraction
/// and certificate verification to the Control (PR #229 fix4); the pre-fix
/// code charged only the raw visits and ran the certificate pass unbudgeted.
fn raw_visits_sum(board: &Board, mv: Move, per_evasion: u64) -> u64 {
    let child = board.apply(mv);
    if is_mated(&child) {
        return 0;
    }
    let (mut real, inters) = evasion_moves(&child);
    real.extend(inters);
    let mut sum = 0u64;
    for ev in real {
        let grandchild = child.apply(ev);
        let checks = checking_moves(&grandchild);
        if checks.is_empty() {
            return sum; // proven_no_mate early exit
        }
        if checks.iter().any(|&c| is_mated(&grandchild.apply(c))) {
            continue;
        }
        let mut solver = DfpnSolver::new(per_evasion);
        solver.set_tt_mb(4);
        solver.set_proof_only(true);
        match solver.solve(&grandchild) {
            DfpnResult::NoMate { visits, .. } => {
                sum += visits;
                return sum;
            }
            DfpnResult::Mate { visits, .. } => sum += visits,
            DfpnResult::Unknown { visits, .. } => {
                sum += visits;
                return sum;
            }
        }
    }
    sum
}

#[test]
fn select_nominal_pv_with_limit_respects_zero_limit_stop_and_deadline() {
    let (board, line) = interposition_board_and_line();

    // Zero node limit must bail out immediately without expanding to 500M.
    assert_eq!(
        select_nominal_pv_with_limit(&board, &line, None, None, Some(0)),
        None
    );

    // Pre-set stop flag must bail out immediately.
    let stop = Arc::new(AtomicBool::new(true));
    assert_eq!(
        select_nominal_pv_with_limit(&board, &line, Some(stop), None, Some(100_000)),
        None
    );

    // Expired deadline must bail out immediately.
    let past = Instant::now() - Duration::from_millis(1);
    assert_eq!(
        select_nominal_pv_with_limit(&board, &line, None, Some(past), Some(100_000)),
        None
    );
}

#[test]
fn filter_pv_interruption_never_certifies_surplus_or_completeness() {
    // 3-ply strict mate with a removable futile interposition (`6e5e P*5b 5e5b`)
    // where capturing the futile interposition leaves a surplus pawn in the
    // attacker's hand, while the mudaai-filtered 1-ply nominal line (`6e5e`)
    // has NO surplus hand.
    //
    // Under full budget, `filter_pv_controlled` strips the futile pair and
    // certifies `surplus == false, Completeness::CompleteWithNotes`.
    // When `filter_pv_controlled` is interrupted (budget exhaustion), the
    // interruption MUST NOT be flattened into `(raw_pv, 0)` (which would
    // falsely treat `dropped == 0` as success and certify surplus / completeness
    // on an unfiltered line). The proven mate itself is preserved, while all
    // filtering-dependent classifications become Unknown / Undetermined.
    let board = Board::from_sfen("9/9/9/2R6/3p1p3/3pkp3/3NpN3/4G4/4K4 b s 1").unwrap();

    // Baseline under full budget: filtered to 1 ply, no surplus.
    let full = check_composition_with_control(
        &board,
        100_000,
        200_000,
        &ConventionRuleset::DEFAULT,
        None,
        None,
    );
    assert_eq!(full.mate_status, MateStatus::ProvenMate);
    let full_sol = full.solution.expect("full budget must preserve mate");
    assert_eq!(
        full_sol.nominal_len,
        Some(1),
        "futile interposition pair must be stripped under full budget"
    );
    assert!(full_sol.nominal_filtered);
    assert!(
        full.defects.is_empty(),
        "filtered nominal line has no surplus defect, got {:?}",
        full.defects
    );
    assert!(!full.unverified.nominal_filter_undetermined);
    assert!(!full.unverified.surplus_undetermined);

    // Measure the exact node cost of `filter_pv_controlled` on the raw 3-ply PV
    // so we can verify that a budget below it aborts filtering cleanly.
    let raw_pv = parse_line(&["7d5d", "S*5e", "5d5e"]);
    let mut probe_ctl = Control::new(None, None, Some(100_000));
    let (filtered, dropped) = filter_pv_controlled(&board, &raw_pv, &mut probe_ctl)
        .expect("unbounded filter must succeed");
    assert_eq!(dropped, 1);
    assert_eq!(filtered.len(), 1);
    let filter_cost = probe_ctl.nodes_used();
    assert!(filter_cost >= 2, "expected non-trivial filter cost");

    // Pick a budget strictly smaller than `filter_cost` so Stage 4
    // (`filter_pv_controlled`) is guaranteed to hit `StopReason::NodeBudget`.
    // Note: if `filter_pv_controlled` is aborted while `value_refined == true`,
    // the pre-fix code flattened the error into `(raw_pv, 0)` and treated
    // `dropped == 0` as success, certifying `surplus = true` (SurplusHand) on
    // the unfiltered 3-ply line!
    let starved_alt_budget = filter_cost - 1;
    let d_starved = derive_sakui_controlled(&board, 100_000, starved_alt_budget, None, None);
    match d_starved {
        DeriveOutcome::Derived(d) => {
            assert!(d.filter_aborted, "Stage 4 abort must set filter_aborted");
            assert!(
                d.line.is_empty(),
                "aborted filter must not expose raw 3-ply PV as filtered nominal line"
            );
            assert_eq!(
                d.raw_line.len(),
                3,
                "raw proof line must be preserved separately"
            );
            assert!(
                !d.flags.surplus,
                "interrupted filter must never certify SurplusHand"
            );
            assert!(
                d.flags.surplus_undetermined,
                "interrupted filter must mark surplus_undetermined"
            );
            assert!(
                d.flags.yozume_undetermined,
                "interrupted filter must mark yozume_undetermined"
            );
            assert_eq!(
                d.flags.defender_uniqueness,
                DefenderUniqueness::Undetermined,
                "interrupted filter must leave defender_uniqueness Undetermined"
            );
            assert!(!d.flags.unique);
            assert_eq!(d.report.outcome, SakuiOutcome::Unknown);
        }
        other => panic!("proven mate must be preserved on filter abort, got {other:?}"),
    }

    // Final-API regression check (PR #229 review #3 P0): on the 3-ply/1-ply
    // futile-interposition position, an aborted Stage 4 filter MUST NOT return
    // the unfiltered raw length `3` as `nominal_len` or in `LengthBreakdown`'s
    // mudaai-excluded / composition-evaluated entries.
    let r_starved = check_composition_with_control(
        &board,
        100_000,
        starved_alt_budget,
        &ConventionRuleset::DEFAULT,
        None,
        None,
    );
    assert_eq!(r_starved.mate_status, MateStatus::ProvenMate);
    let starved_sol = r_starved
        .solution
        .as_ref()
        .expect("already-proven mate must be retained");
    assert_eq!(
        starved_sol.nominal_len, None,
        "aborted filter must never report raw 3-ply length as nominal_len"
    );
    assert!(!starved_sol.nominal_filtered);
    assert!(starved_sol.line.is_empty());
    assert_eq!(starved_sol.raw_line.len(), 3);
    assert_eq!(starved_sol.proven_bound_strict, 3);
    assert_eq!(starved_sol.lengths.strict.observed, Some(3));
    assert_eq!(starved_sol.lengths.mudaai_excluded.observed, None);
    assert_eq!(
        starved_sol.lengths.mudaai_excluded.claim_kind,
        ClaimKind::Unknown
    );
    assert_eq!(
        starved_sol.lengths.mudaai_excluded.certification,
        CertificationStatus::Unknown
    );
    assert_eq!(starved_sol.lengths.composition_evaluated.observed, None);
    assert_eq!(
        starved_sol.lengths.composition_evaluated.claim_kind,
        ClaimKind::Unknown
    );
    assert_eq!(
        starved_sol.lengths.composition_evaluated.certification,
        CertificationStatus::Unknown
    );
    assert!(
        r_starved.defects.is_empty(),
        "interrupted filter must not emit defects, got {:?}",
        r_starved.defects
    );
    assert!(r_starved.unverified.nominal_filter_undetermined);
    assert!(r_starved.unverified.surplus_undetermined);
    assert!(r_starved.unverified.yozume_undetermined);
    assert!(r_starved.unverified.defender_uniqueness_undetermined);
    assert_eq!(r_starved.completeness, Completeness::Unknown);
}

#[test]
fn verify_sakui_controlled_enforces_total_budget_and_stays_unknown() {
    // 11-ply corridor position with several checking alternatives so a tight
    // total budget is guaranteed to exhaust mid-run across line verification,
    // nominal-remaining filtering, and alternative searches.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(200_000);
    let line = match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => pv,
        other => panic!("expected mate on 11-ply corridor position, got {other:?}"),
    };

    // 1. `total_node_budget = Some(0)` MUST NOT become unlimited: initial line
    // verification must abort immediately with `Unknown` and 0 executed nodes.
    let plan_zero = AltBudgetPlan::uniform(100_000).with_total_budget(0);
    let (rep_zero, usage_zero) =
        verify_sakui_budgeted_controlled_with_usage(&board, &line, &plan_zero, None, None);
    assert!(!rep_zero.line_valid);
    assert_eq!(rep_zero.outcome, SakuiOutcome::Unknown);
    assert_eq!(
        usage_zero.total(),
        0,
        "Some(0) total budget must execute 0 nodes, got {usage_zero:?}"
    );

    // 2. Positive tiny budget smaller than line verification cost MUST NOT be
    // inflated to MATE_MODULO_NODE_BUDGET (50,000), and executed nodes must
    // satisfy `<= 2` strictly.
    let plan_tiny = AltBudgetPlan::uniform(100_000).with_total_budget(2);
    let (rep_tiny, usage_tiny) =
        verify_sakui_budgeted_controlled_with_usage(&board, &line, &plan_tiny, None, None);
    assert!(!rep_tiny.line_valid);
    assert_eq!(rep_tiny.outcome, SakuiOutcome::Unknown);
    assert!(
        usage_tiny.total() > 0 && usage_tiny.total() <= 2,
        "positive small budget must execute within <= 2 strictly, got {usage_tiny:?}"
    );

    // 3. Mid-run exhaustion: budget large enough to pass line verification and
    // enter per-ply checks, but small enough to exhaust mid-run across
    // `line_verify + nominal_remaining + fast + decider`.
    let total_cap = 200u64;
    let plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 80,
            decider_multiplier: 1,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: Some(total_cap),
    };

    let (rep, usage) =
        verify_sakui_budgeted_controlled_with_usage(&board, &line, &plan, None, None);
    assert!(rep.line_valid, "line itself must still be validated");
    assert_eq!(
        rep.outcome,
        SakuiOutcome::Unknown,
        "mid-run exhaustion must stay Unknown, never Complete"
    );
    assert!(
        !rep.undecided_plies.is_empty(),
        "tight total budget must leave undecided plies"
    );
    assert!(
        usage.line_verify_nodes > 0,
        "line verification consumption must be observed"
    );
    assert!(
        usage.nominal_remaining_nodes > 0,
        "nominal_remaining consumption must be observed"
    );
    // Counting contract (executed nodes only, excluding rejected over-budget
    // probes): total Stage 5 consumption must satisfy `<= total_cap` strictly.
    assert!(
        usage.total() <= total_cap,
        "total Stage 5 executed nodes ({usage:?}, total={}) must be <= total_node_budget={total_cap}",
        usage.total()
    );
}

#[test]
fn verify_sakui_controlled_respects_stop_and_expired_deadline() {
    let (board, line) = interposition_board_and_line();
    let plan = AltBudgetPlan::uniform(100_000).with_total_budget(100_000);

    let stop = Arc::new(AtomicBool::new(true));
    let r_stop = verify_sakui_controlled(&board, &line, &plan, Some(stop), None);
    assert_eq!(r_stop.outcome, SakuiOutcome::Unknown);
    assert!(!r_stop.holds);

    let past = Instant::now() - Duration::from_millis(1);
    let r_deadline = verify_sakui_controlled(&board, &line, &plan, None, Some(past));
    assert_eq!(r_deadline.outcome, SakuiOutcome::Unknown);
    assert!(!r_deadline.holds);
}

#[test]
fn defender_fails_modulo_charging_bounds_interposition_heavy_node() {
    // 1-ply mate (`G*5b`) where alternative rook checks (`5e5d`, `5e5c`, ...)
    // allow defender drop interpositions (`P*5b`, `P*5c`). Because
    // `remaining_after == 0`, `defender_fails(&child, 0, &mut ctx)` returns
    // BEFORE `ctx.step()` — the ONLY way `fast_nodes` can be > 0 is via
    // `ctx.check_mate_modulo` (`is_mate_modulo_controlled`), proving the
    // modulo-charging path was actually executed.
    let (board, line) = interposition_board_and_line();
    let total_cap = 20u64;
    let plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 3,
            decider_multiplier: 0,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: Some(total_cap),
    };
    let (rep, usage) =
        verify_sakui_budgeted_controlled_with_usage(&board, &line, &plan, None, None);
    assert!(rep.line_valid, "1-ply line must validate within cap");
    assert!(
        usage.fast_nodes > 0,
        "plies==0 alternative check must charge nodes through check_mate_modulo, got {usage:?}"
    );
    assert_eq!(
        rep.outcome,
        SakuiOutcome::Unknown,
        "starved modulo check must converge to Unknown, not Complete/Incomplete"
    );
    assert!(
        rep.undecided_plies.contains(&1),
        "ply 1 must be marked undecided when modulo budget exhausts"
    );
    assert!(
        usage.total() <= total_cap,
        "total Stage 5 executed usage including modulo charging must be <= total_cap={total_cap}, got {usage:?}"
    );
}

#[test]
fn analyze_line_controlled_respects_total_budget_stop_and_deadline() {
    // 11-ply corridor position so line verification passes cleanly while a
    // small shared budget exhausts mid-run across nominal_remaining and queries.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(200_000);
    let line = match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => pv,
        other => panic!("expected mate on corridor position, got {other:?}"),
    };

    // 1. `total_budget = Some(0)`: line verification itself must exhaust
    // immediately without becoming unlimited.
    let (a_zero, u_zero) =
        analyze_line_controlled_with_usage(&board, &line, 100_000, Some(0), None, None);
    assert!(!a_zero.line_valid);
    assert_eq!(
        defender_uniqueness(&a_zero),
        DefenderUniqueness::Undetermined
    );
    assert_eq!(
        u_zero.total(),
        0,
        "Some(0) total_budget must execute 0 nodes, got {u_zero:?}"
    );

    // 2. Positive small budget that passes line verification and exhausts
    // mid-run across `line_verify + nominal_remaining + queries`.
    let total_cap = 40u64;
    let (a_mid, u_mid) =
        analyze_line_controlled_with_usage(&board, &line, 10, Some(total_cap), None, None);
    assert!(
        a_mid.line_valid,
        "line verification must pass within {total_cap}"
    );
    assert!(u_mid.line_verify_nodes > 0);
    assert!(u_mid.nominal_remaining_nodes > 0);
    assert_eq!(
        defender_uniqueness(&a_mid),
        DefenderUniqueness::Undetermined,
        "mid-run exhaustion must leave defender_uniqueness Undetermined"
    );
    // Counting contract (executed nodes only): strictly `<= total_cap`.
    assert!(
        u_mid.total() <= total_cap,
        "total Stage 6 executed usage ({u_mid:?}, total={}) must be <= total_budget={total_cap}",
        u_mid.total()
    );

    // 3. Pre-set stop flag: line check itself aborts cleanly.
    let stop = AtomicBool::new(true);
    let a_stop = analyze_line_controlled(&board, &line, 100_000, Some(100_000), Some(&stop), None);
    assert!(!a_stop.line_valid);
    assert_eq!(
        defender_uniqueness(&a_stop),
        DefenderUniqueness::Undetermined
    );

    // 4. Expired deadline: line check aborts cleanly.
    let past = Instant::now() - Duration::from_millis(1);
    let a_past = analyze_line_controlled(&board, &line, 100_000, Some(100_000), None, Some(past));
    assert!(!a_past.line_valid);
    assert_eq!(
        defender_uniqueness(&a_past),
        DefenderUniqueness::Undetermined
    );
}

#[test]
fn min_mate_search_never_skips_smaller_unknown_depth() {
    // Regression for Codex P1 #3:
    // On a 3-ply mate where after the defender's reply (`ply 2`) the attacker
    // has many checking moves (so proving "no 1-ply mate" at `k = 1` needs more
    // nodes than `per_query_budget`), `k = 1` returns `Verdict::Unknown` while
    // `ctx.aborted == false` and `remaining_total > 0`.
    // Before the fix, `min_mate_after_defender_controlled` skipped `k = 1`'s
    // `Unknown` and continued to `k = 2`/`k = 3`, returning a fabricated
    // minimum length `Some(3)` if a mate was found at `k = 3`.
    // After the fix, any `Verdict::Unknown` at a smaller `k` must immediately
    // return `None`, leaving `chosen_mate_in == None` and
    // `defender_uniqueness == DefenderUniqueness::Undetermined`.
    //
    // Position: 5-ply mate (`B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1` sliced to
    // the last 3 plies, or `6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1` which has
    // multiple checks and a 3-ply mate). Let's construct a 5-ply position with
    // abundant attacker checks at ply 3 so `k = 1` exhausts `per_query_budget`
    // while `k = 3` (or `k = 1` on a 3-ply line) is tested directly.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(200_000);
    let line = match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => pv,
        other => panic!("expected mate on corridor position, got {other:?}"),
    };

    // With `per_query_budget = 3` and generous `total_budget = Some(100_000)`,
    // `k = 1` (and `k = 0`) queries hit `per_query_budget` (`Verdict::Unknown`)
    // without exhausting `total_budget` or setting `ctx.aborted`.
    // Under the old code, `min_mate_after_*_controlled` kept incrementing `k`
    // past `Unknown` and could still return `Some(k)` for a larger `k` whenever
    // a shallow mating branch fit in 3 nodes. With the fix, every ply whose
    // smaller `k` is `Unknown` MUST report `chosen_mate_in == None`.
    let analysis = analyze_line_controlled(&board, &line, 3, Some(100_000), None, None);
    assert!(analysis.line_valid);
    assert_eq!(
        defender_uniqueness(&analysis),
        DefenderUniqueness::Undetermined
    );
    // At the early plies (where true mate length >= 5, so `k = 0..=3` cannot
    // mate and `k = 1`/`k = 2` exhausts `per_query_budget = 3`),
    // `chosen_mate_in` MUST be `None` (never a fabricated larger depth).
    assert!(
        analysis.plies[0].chosen_mate_in.is_none(),
        "ply 1 must not fabricate a minimum mate length past Unknown, got {:?}",
        analysis.plies[0].chosen_mate_in
    );
    assert!(
        analysis.plies[1].chosen_mate_in.is_none(),
        "ply 2 must not fabricate a minimum mate length past Unknown, got {:?}",
        analysis.plies[1].chosen_mate_in
    );
}

#[test]
fn evaluate_unbounded_check_candidate_controlled_exits_early_on_unknown_and_respects_control() {
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mv = Move::from_usi("9b8a+").unwrap();

    // Pre-expired deadline returns Unknown immediately without running solvers.
    let past = Instant::now() - Duration::from_millis(1);
    let mut ctl_past = Control::new(None, Some(past), Some(200_000));
    let b_past =
        evaluate_unbounded_check_candidate_controlled(&board, mv, 50_000, &mut ctl_past, None);
    assert_eq!(b_past, ProofBound::unknown());
    assert_eq!(ctl_past.nodes_used(), 0);

    // Pre-set stop flag returns Unknown immediately.
    let stop = Arc::new(AtomicBool::new(true));
    let mut ctl_stop = Control::new(Some(stop.as_ref()), None, Some(200_000));
    let b_stop = evaluate_unbounded_check_candidate_controlled(
        &board,
        mv,
        50_000,
        &mut ctl_stop,
        Some(stop.clone()),
    );
    assert_eq!(b_stop, ProofBound::unknown());
    assert_eq!(ctl_stop.nodes_used(), 0);

    // Tiny total budget: stops on the first Unknown evasion and charges
    // executed nodes (clamped to `per_evasion_budget = 10`, excluding the +1
    // rejected over-budget probe) back to the shared Control.
    let mut ctl_tiny = Control::new(None, None, Some(20));
    let b_tiny = evaluate_unbounded_check_candidate_controlled(&board, mv, 10, &mut ctl_tiny, None);
    assert_eq!(b_tiny, ProofBound::unknown());
    assert!(
        ctl_tiny.nodes_used() > 0 && ctl_tiny.nodes_used() <= 10,
        "early exit on Unknown must charge executed nodes in 1..=10, got {}",
        ctl_tiny.nodes_used()
    );
}

#[test]
fn stage7_yozume_enforces_shared_budget_across_states_and_propagates_undetermined() {
    // Multi-state Stage 7 test: run `check_yozume_on_line_controlled_with_usage`
    // across all attacker states along the 11-ply corridor line with
    // `p_star_complete = true` and a tight shared budget `alt_budget = 40`.
    // Verifies:
    // 1. Multiple attacker states are inspected under a single shared budget.
    // 2. Actual search consumption occurs (`nodes_used > 0`) AND total
    //    executed nodes across ALL states and ALL candidates strictly satisfy
    //    `nodes_used <= shared_budget` (zero slack).
    // 3. Exhausted candidates propagate into `unknown_non_final_states > 0`
    //    and `yozume.is_undetermined_under(line.len(), UniquenessPolicy::R0) == true`.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(200_000);
    let line = match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => pv,
        other => panic!("expected mate on corridor position, got {other:?}"),
    };

    let shared_budget = 40u64;
    let (yozume, nodes_used) =
        check_yozume_on_line_controlled_with_usage(&board, &line, true, shared_budget, None, None);
    assert!(
        yozume.checked_attacker_states >= 3,
        "expected multiple attacker states, got {}",
        yozume.checked_attacker_states
    );
    assert!(
        nodes_used > 0,
        "Stage 7 test must prove actual search consumption occurred"
    );
    assert!(
        nodes_used <= shared_budget,
        "shared Stage 7 budget must strictly cap executed nodes across all states/candidates: {nodes_used} > {shared_budget}"
    );
    assert!(
        yozume.unknown_non_final_states > 0 && yozume.unknown_candidates > 0,
        "tight shared budget must leave unresolved non-final yozume candidates: {yozume:?}"
    );
    assert!(
        yozume.is_undetermined_under(line.len(), UniquenessPolicy::R0),
        "unresolved Stage 7 candidates must propagate to yozume_undetermined under R_0"
    );
}

#[test]
fn check_composition_with_control_propagates_stop_deadline_and_midrun_exhaustion() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();

    // 1. Pre-set stop flag.
    let stop = Arc::new(AtomicBool::new(true));
    let r_stop = check_composition_with_control(
        &board,
        100_000,
        100_000,
        &ConventionRuleset::DEFAULT,
        Some(stop),
        None,
    );
    assert_eq!(r_stop.mate_status, MateStatus::Unknown);
    assert_eq!(r_stop.completeness, Completeness::Unknown);
    assert!(r_stop.defects.is_empty());

    // 2. Pre-expired deadline.
    let past = Instant::now() - Duration::from_millis(1);
    let r_past = check_composition_with_control(
        &board,
        100_000,
        100_000,
        &ConventionRuleset::DEFAULT,
        None,
        Some(past),
    );
    assert_eq!(r_past.mate_status, MateStatus::Unknown);
    assert_eq!(r_past.completeness, Completeness::Unknown);
    assert!(r_past.defects.is_empty());

    // 3. Mid-run budget exhaustion on a valid 3-ply problem: Stage 1 proves
    // mate (`ProvenMate`), then a small positive `alt_budget` exhausts mid-run
    // across sub-stages; completeness must stay `Unknown` with zero false
    // defects.
    let (b3, _) = three_ply_board_and_line();
    let r_mid =
        check_composition_with_control(&b3, 100_000, 5, &ConventionRuleset::DEFAULT, None, None);
    assert_eq!(r_mid.mate_status, MateStatus::ProvenMate);
    assert!(r_mid.solution.is_some());
    assert!(
        r_mid.defects.is_empty(),
        "mid-run exhaustion must not fabricate defects: {:?}",
        r_mid.defects
    );
    assert_eq!(r_mid.completeness, Completeness::Unknown);
    assert!(
        r_mid.unverified.yozume_undetermined || r_mid.unverified.surplus_undetermined,
        "mid-run exhaustion must surface unverified flags: {:?}",
        r_mid.unverified
    );

    // 4. Zero alt_budget on a valid 3-ply problem: mate is still proven,
    // filtering and all downstream completeness checks stay Unknown.
    let d3 = derive_sakui_controlled(&b3, 100_000, 0, None, None);
    match d3 {
        DeriveOutcome::Derived(d) => {
            assert!(d.flags.yozume_undetermined);
            assert!(d.flags.surplus_undetermined);
            assert_eq!(
                d.flags.defender_uniqueness,
                DefenderUniqueness::Undetermined
            );
            assert!(!d.flags.unique);
        }
        other => panic!("expected Derived with Unknown completeness, got {other:?}"),
    }
}

#[test]
fn check_composition_shares_alt_budget_cumulatively_across_stages_4_to_7() {
    // Cross-stage final-API regression test (PR #229 review #3 P1-3 Option A,
    // revised in fix4 to assert the actual cumulative sharing order):
    // Verify through `check_composition_with_control_and_usage` on the 11-ply
    // corridor position that:
    // 1. Stages 4–7 share `alt_budget` cumulatively so
    //    `stage4 + stage5 + stage6 + stage7 <= alt_budget` strictly.
    // 2. Stage 4 consumes first; Stage 5's anti-starvation cap is
    //    `remaining_after4 / 4` — the budget REMAINING after Stage 4's actual
    //    consumption, not `alt_budget / 4`.
    // 3. Stage 7 (run before Stage 6) is capped at `remaining_after5 / 3`
    //    directly against the post-Stage-5 remainder.
    // 4. Stage 6 receives the entire post-Stage-7 remainder
    //    (`remaining_after5 - stage7`), and Stages 6 and 7 both actually
    //    consume budget (`> 0`).
    // 5. Mid-run exhaustion across Stages 4–7 preserves `MateStatus::ProvenMate`,
    //    never fabricates defects, and stays `Completeness::Unknown`.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let shared_alt_budget = 200u64;
    let (res, usage) = check_composition_with_control_and_usage(
        &board,
        200_000,
        shared_alt_budget,
        &ConventionRuleset::DEFAULT,
        None,
        None,
    );
    assert_eq!(res.mate_status, MateStatus::ProvenMate);
    assert!(res.solution.is_some());
    assert!(
        usage.stage4_filter_nodes > 0,
        "Stage 4 filter must consume nodes: {usage:?}"
    );
    let remaining_after4 = shared_alt_budget.saturating_sub(usage.stage4_filter_nodes);
    assert!(
        usage.stage5_verify_sakui_nodes > 0,
        "Stage 5 verify_sakui must consume nodes: {usage:?}"
    );
    assert!(
        usage.stage5_verify_sakui_nodes <= remaining_after4 / 4,
        "Stage 5 anti-starvation cap must be based on the budget remaining after Stage 4 (<= {}): {usage:?}",
        remaining_after4 / 4
    );
    let remaining_after5 = remaining_after4.saturating_sub(usage.stage5_verify_sakui_nodes);
    assert!(
        usage.stage7_yozume_nodes > 0,
        "Stage 7 yozume must receive budget and consume nodes: {usage:?}"
    );
    assert!(
        usage.stage7_yozume_nodes <= remaining_after5 / 3,
        "Stage 7 anti-starvation cap must hold against the post-Stage-5 remainder (<= {}): {usage:?}",
        remaining_after5 / 3
    );
    assert!(
        usage.stage6_analyze_line_nodes > 0,
        "Stage 6 analyze_line must receive budget and consume nodes: {usage:?}"
    );
    assert!(
        usage.stage6_analyze_line_nodes <= remaining_after5 - usage.stage7_yozume_nodes,
        "Stage 6 must fit in the entire budget remaining after Stage 7 (<= {}): {usage:?}",
        remaining_after5 - usage.stage7_yozume_nodes
    );
    assert!(
        usage.total() <= shared_alt_budget,
        "cumulative Stages 4–7 executed nodes ({usage:?}, total={}) must be <= alt_budget={shared_alt_budget}",
        usage.total()
    );
    assert!(
        res.defects.is_empty(),
        "mid-run exhaustion must not fabricate defects: {:?}",
        res.defects
    );
    assert_eq!(res.completeness, Completeness::Unknown);
    assert!(
        res.unverified.yozume_undetermined || res.unverified.surplus_undetermined,
        "mid-run exhaustion must surface unverified flags: {:?}",
        res.unverified
    );
}

#[test]
fn evaluate_unbounded_check_candidate_controlled_bills_certificates_and_downgrades_starved_verdicts_to_unknown(
) {
    // PR #229 fix4 item-1 regression (corridor root): the shared-Control
    // accounting of `evaluate_unbounded_check_candidate_controlled` must bill
    // every Pass 2 `DfpnSolver::solve_controlled` sub-search's certificate
    // extraction / verification in addition to its raw solver visits, so
    // `used > raw_visits_sum` on both measured root checking moves
    // (`9a8b+`: 39 > 15; `1b6b+`: 163 > 102). Pre-fix, only the raw visits
    // were charged to the Control (`used == raw`) and the certificate pass
    // ran unbudgeted.
    //
    // The same accounting guarantees the starved-budget contract: with a
    // total budget of `used - 1` (one node below the full measured
    // consumption) the run MUST downgrade to `ProofBound::unknown()` — the
    // budget-exhausted certificate pass must never certify the definite
    // verdict reached under full budget (`9a8b+`: `upper_only(13)` side
    // solution; `1b6b+`: `proven_no_mate`). Pre-fix, the unbudgeted
    // certificate pass certified those definite verdicts anyway.
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    for (usi, full_bound) in [
        ("9a8b+", ProofBound::upper_only(13)),
        ("1b6b+", ProofBound::proven_no_mate()),
    ] {
        let mv = Move::from_usi(usi).expect("valid USI checking move");
        assert!(
            checking_moves(&board).contains(&mv),
            "{usi} must be a corridor-root checking move"
        );

        // Full budget: raw solver visits AND certificate nodes are all billed.
        let mut ctl_full = Control::unlimited();
        let bound_full = evaluate_unbounded_check_candidate_controlled(
            &board,
            mv,
            1_000_000,
            &mut ctl_full,
            None,
        );
        assert_eq!(
            bound_full, full_bound,
            "{usi}: full-budget bound changed (search semantics regression?)"
        );
        let used = ctl_full.nodes_used();
        let raw_sum = raw_visits_sum(&board, mv, 1_000_000);
        assert!(
            raw_sum > 0,
            "{usi}: raw solver visits must be non-trivial for a meaningful used > raw assertion"
        );
        assert!(
            used > raw_sum,
            "{usi}: shared-Control accounting must bill certificate extraction/verification beyond raw solver visits (used={used}, raw={raw_sum})"
        );

        // Starved budget `used - 1`: the certificate pass is itself budgeted,
        // so exhaustion must downgrade the verdict to Unknown instead of
        // certifying the full-budget definite bound.
        let starved_budget = used - 1;
        let mut ctl_starved = Control::new(None, None, Some(starved_budget));
        let bound_starved = evaluate_unbounded_check_candidate_controlled(
            &board,
            mv,
            1_000_000,
            &mut ctl_starved,
            None,
        );
        assert_eq!(
            bound_starved,
            ProofBound::unknown(),
            "{usi}: budget {starved_budget} (one below full consumption {used}) must downgrade to Unknown instead of certifying {full_bound:?}"
        );
    }
}

#[test]
fn forced_cascade_plan_bills_decider_pool_with_certificate_nodes() {
    // PR #229 fix4 item-2 regression (corridor + forced cascade plan): with
    // `DeciderMode::KhPlusSolver`, `stage1_pct = 100`, minimal engagement
    // thresholds, and `fast_nodes = 1` (so undecided alternatives fall
    // through to the decider), Stage 1 must actually decide mates
    // (`stage1_mate_hits >= 1`) and the decider pool's true executed-node
    // billing (`usage.decider_nodes`) must strictly exceed the per-stage raw
    // telemetry `stage1_nodes + stage2_nodes + stage3_nodes`, because the
    // pool also pays for Stage 1's DAG extraction / verification that the
    // self-reported `stage*_nodes` counters exclude. Pre-fix, the pool was
    // under-charged on this exact setup (decider 86,888 < sum 87,050);
    // post-fix the measured values satisfy decider > sum (18,133 > 17,868).
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(200_000);
    let line = match solver.solve(&board) {
        DfpnResult::Mate { pv, .. } => pv,
        other => panic!("expected mate on corridor position, got {other:?}"),
    };

    let plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: 1,
            decider_multiplier: 4000,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig {
            mode: DeciderMode::KhPlusSolver,
            stage1_pct: 100,
            min_plies_for_cascade: 1,
            min_pool_for_cascade: 1,
            ..DeciderCascadeConfig::default()
        },
        total_node_budget: None,
    };
    let (rep, usage) =
        verify_sakui_budgeted_controlled_with_usage(&board, &line, &plan, None, None);
    assert!(rep.line_valid, "corridor line itself must stay validated");
    let cs = rep.cascade_stats;
    assert!(
        cs.stage1_mate_hits >= 1,
        "forced Stage 1 plan must produce KH strict-mate hits on the corridor, got {cs:?}"
    );
    let decider = usage.decider_nodes;
    let stage123_sum = cs.stage1_nodes + cs.stage2_nodes + cs.stage3_nodes;
    assert!(
        decider > stage123_sum,
        "decider pool billing must cover the cascade's Stage 1-3 consumption including certificate extraction (decider={decider}, stage1+stage2+stage3={stage123_sum}): {usage:?}"
    );
}

#[test]
fn solve_controlled_cache_hit_respects_shared_budget() {
    // PR #229 fix5 item-1 regression (warm root cache hit): under
    // `solve_controlled` the root ProofPieces lookup runs as a child
    // of the shared control and its covering-DAG verification is
    // billed there, so a cache hit may only surface a definite `Mate`
    // when the shared budget actually covers that verification. A
    // zero (or one-node) shared budget must downgrade the hit to
    // `Unknown`. Pre-fix5 the lookup ran on an independent control,
    // ignored `shared` entirely, and returned `Mate { visits: 0 }`
    // even with `shared = 0`.
    let board = three_ply_board();

    // Warm the instance cache (PPT registration) with an uncontrolled
    // `solve` in ProofDagOnly mode.
    let mut solver = DfpnSolver::new(100_000);
    solver.set_tt_mb(4);
    solver.set_solve_mode(SolveMode::ProofDagOnly);
    assert!(matches!(solver.solve(&board), DfpnResult::Mate { .. }));
    assert!(
        solver.proof_pieces_len() > 0,
        "warm-up solve must register the proof"
    );

    // ProofOnly + shared 0: no budget for the covering verification
    // -> the hit must downgrade to Unknown, never Mate.
    solver.set_solve_mode(SolveMode::ProofOnly);
    let mut ctl_zero = Control::new(None, None, Some(0));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_zero),
            DfpnResult::Unknown { .. }
        ),
        "ProofOnly cache hit with shared 0 must downgrade to Unknown"
    );

    // ProofOnly + shared 1: one node is strictly below the covering
    // verification's cost -> Unknown.
    let mut ctl_one = Control::new(None, None, Some(1));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_one),
            DfpnResult::Unknown { .. }
        ),
        "ProofOnly cache hit with shared 1 must downgrade to Unknown"
    );

    // ProofDagOnly + shared 0: the same contract through the DAG mode.
    solver.set_solve_mode(SolveMode::ProofDagOnly);
    let mut ctl_dag_zero = Control::new(None, None, Some(0));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_dag_zero),
            DfpnResult::Unknown { .. }
        ),
        "ProofDagOnly cache hit with shared 0 must downgrade to Unknown"
    );

    // Sufficient shared budget: the hit surfaces as Mate carrying the
    // cache-hit marker `visits == 0` (no raw search ran; the covering
    // and exact-DAG verification were paid from `shared`).
    let mut ctl_full = Control::new(None, None, Some(1_000_000));
    match solver.solve_controlled(&board, &mut ctl_full) {
        DfpnResult::Mate { visits, .. } => assert_eq!(
            visits, 0,
            "warm cache hit must carry the visits:0 marker (no raw search)"
        ),
        other => panic!("warm hit under a sufficient budget must be Mate, got {other:?}"),
    }
}

#[test]
fn solve_controlled_downgrades_on_proof_dag_registration_exhaustion() {
    // PR #229 fix5 item-2 regression: a shared-budget stop during the
    // proof-DAG registration (the TT engine Mate path's final
    // certificate pass) must downgrade the verdict -- ProofDagOnly
    // returns Unknown and Full never enters refine_mate -- instead of
    // discarding the registration result and claiming Mate.
    // Cold/warm re-solves provide the independent observation: after
    // a starved run the instance cache must still be cold (re-solve
    // runs a raw search, visits > 0); after a budget-exact run the
    // registration completed (re-solve hits the cache, visits == 0).
    // Pre-fix5 the starved budget still returned Mate because the
    // registration result was discarded unconditionally.
    let board = three_ply_board();

    // Measure the full shared consumption of a cold ProofDagOnly
    // solve: raw search + certification + registration.
    let mut probe = DfpnSolver::new(100_000);
    probe.set_tt_mb(4);
    probe.set_use_tt_engine(true);
    probe.set_solve_mode(SolveMode::ProofDagOnly);
    let mut ctl_meas = Control::unlimited();
    match probe.solve_controlled(&board, &mut ctl_meas) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "measurement run must be a cold raw solve")
        }
        other => panic!("cold ProofDagOnly solve must be Mate, got {other:?}"),
    }
    let used_full = ctl_meas.nodes_used();
    assert!(used_full > 0, "the solve must have consumed shared nodes");

    // One node short: the raw search and certification still fit, the
    // registration is cut mid-walk -> Unknown, and the cache stays
    // cold (nothing was registered).
    let mut starved = DfpnSolver::new(100_000);
    starved.set_tt_mb(4);
    starved.set_use_tt_engine(true);
    starved.set_solve_mode(SolveMode::ProofDagOnly);
    let mut ctl_starved = Control::new(None, None, Some(used_full - 1));
    assert!(
        matches!(
            starved.solve_controlled(&board, &mut ctl_starved),
            DfpnResult::Unknown { .. }
        ),
        "a shared budget one node short must cut the registration and downgrade to Unknown"
    );
    assert_eq!(
        starved.proof_pieces_len(),
        0,
        "a cut registration must leave the instance cache cold"
    );
    // Independent cold observation: the unlimited re-solve must run a
    // raw search (the starved run registered nothing).
    let mut ctl_re = Control::unlimited();
    match starved.solve_controlled(&board, &mut ctl_re) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "cold re-solve must run a raw search")
        }
        other => panic!("unlimited re-solve must be Mate, got {other:?}"),
    }

    // Budget-exact: the registration completes on its final node ->
    // Mate, and the re-solve observes the completed registration as a
    // warm cache hit.
    let mut exact = DfpnSolver::new(100_000);
    exact.set_tt_mb(4);
    exact.set_use_tt_engine(true);
    exact.set_solve_mode(SolveMode::ProofDagOnly);
    let mut ctl_exact = Control::new(None, None, Some(used_full));
    assert!(
        matches!(
            exact.solve_controlled(&board, &mut ctl_exact),
            DfpnResult::Mate { .. }
        ),
        "the budget-exact run must complete the registration and mate"
    );
    assert!(exact.proof_pieces_len() > 0);
    let mut ctl_re2 = Control::unlimited();
    match exact.solve_controlled(&board, &mut ctl_re2) {
        DfpnResult::Mate { visits, .. } => {
            assert_eq!(visits, 0, "warm re-solve must hit the registered cache")
        }
        other => panic!("warm re-solve must be Mate, got {other:?}"),
    }

    // Full mode: the same one-node-short budget must stay Unknown -- a
    // cut registration must never enter refine_mate.
    let mut full = DfpnSolver::new(100_000);
    full.set_tt_mb(4);
    full.set_use_tt_engine(true);
    full.set_solve_mode(SolveMode::Full);
    let mut ctl_full = Control::new(None, None, Some(used_full - 1));
    assert!(
        matches!(
            full.solve_controlled(&board, &mut ctl_full),
            DfpnResult::Unknown { .. }
        ),
        "Full mode with a cut registration must downgrade to Unknown before refine_mate"
    );
}

#[test]
fn solve_controlled_cache_hit_bills_and_individually_exhausts_covering_verification() {
    // PR #229 fix5 item-1/item-3 regression: the warm ProofOnly cache
    // hit must bill its covering-DAG verification to the shared
    // control (pre-fix5 the lookup ran unbudgeted, so `used_warm == 0`
    // and even an insufficient shared budget still returned Mate), and
    // the billed interval must be exact: `used_warm` mates while
    // `used_warm - 1` downgrades to Unknown. The warm cost is
    // cross-checked against an independent `verify_proof_dag_covering`
    // measurement on the stored covering DAG under a separate control,
    // so an implementation that under-reports its own consumption
    // cannot pass against its own numbers alone.
    let board = three_ply_board();

    let mut solver = DfpnSolver::new(100_000);
    solver.set_tt_mb(4);
    solver.set_solve_mode(SolveMode::ProofDagOnly);
    assert!(matches!(solver.solve(&board), DfpnResult::Mate { .. }));
    assert!(
        solver.proof_pieces_len() > 0,
        "warm-up must register the proof"
    );

    // Warm ProofOnly hit under a generous budget: billed, and the
    // result carries the cache-hit marker (visits == 0).
    solver.set_solve_mode(SolveMode::ProofOnly);
    let mut ctl_warm = Control::new(None, None, Some(1_000_000));
    match solver.solve_controlled(&board, &mut ctl_warm) {
        DfpnResult::Mate { visits, .. } => assert_eq!(visits, 0),
        other => panic!("warm ProofOnly hit must be Mate, got {other:?}"),
    }
    let used_warm = ctl_warm.nodes_used();
    assert!(
        used_warm > 0,
        "the warm hit must bill its covering verification to shared"
    );

    // Independent measurement: replay the covering verification of
    // the hit's stored covering DAG under a separate control.
    let dag = Arc::clone(
        solver
            .last_covering_proof_dag()
            .expect("the warm hit must expose its covering DAG"),
    );
    let mut probe_ctl = Control::unlimited();
    assert!(
        verify_proof_dag_covering(&board, &dag, board.turn, &mut probe_ctl)
            .expect("independent covering verification must not abort")
            .is_some(),
        "the registered covering DAG must independently verify"
    );
    assert_eq!(
        used_warm,
        probe_ctl.nodes_used(),
        "the warm hit must bill exactly the covering verification's independently measured cost"
    );

    // Exact interval on the individually billed pass: the measured
    // cost fits exactly -> Mate; one node short -> the covering
    // verification itself is cut -> Unknown.
    let mut ctl_exact = Control::new(None, None, Some(used_warm));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_exact),
            DfpnResult::Mate { .. }
        ),
        "a shared budget equal to the warm cost must still mate"
    );
    let mut ctl_short = Control::new(None, None, Some(used_warm - 1));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_short),
            DfpnResult::Unknown { .. }
        ),
        "a shared budget one node below the warm cost must cut the covering verification"
    );
}

#[test]
fn solve_controlled_tt_raw_search_capped_to_shared_budget() {
    // PR #229 fix5 item-1/item-3 regression (TT raw search): under
    // `solve_controlled` the raw TT search's visit budget is capped to
    // the shared control's remaining budget before the search starts,
    // so a zero shared budget executes and bills no raw node at all
    // and returns Unknown. Pre-fix5 the raw search ran on the
    // solver-wide `visit_budget` and billed its executed visits
    // (> 0) to the caller. A sufficient budget still solves cold.
    let board = three_ply_board();
    let mut solver = DfpnSolver::new(100_000);
    solver.set_tt_mb(4);
    solver.set_use_tt_engine(true);
    solver.set_solve_mode(SolveMode::ProofOnly);

    // Cold cache, shared 0: no node may be executed or billed.
    let mut ctl_zero = Control::new(None, None, Some(0));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_zero),
            DfpnResult::Unknown { .. }
        ),
        "a zero shared budget must downgrade the cold TT solve to Unknown"
    );
    assert_eq!(
        ctl_zero.nodes_used(),
        0,
        "a zero shared budget must not execute or bill any raw-search node"
    );

    // Sufficient budget: the cold raw search solves and certifies.
    let mut ctl_full = Control::new(None, None, Some(1_000_000));
    match solver.solve_controlled(&board, &mut ctl_full) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "the cold solve must have run the raw search")
        }
        other => panic!("cold solve under a sufficient budget must be Mate, got {other:?}"),
    }
}

#[test]
fn solve_controlled_legacy_raw_search_respects_shared_budget() {
    // PR #229 fix5 item-1/item-3 regression (legacy raw search): under
    // `solve_controlled` the legacy df-pn search draws both its visits
    // and its estimation searches from the shared budget and bills
    // them, so `used_legacy - 1` downgrades to Unknown while the
    // budget-exact run still mates. Pre-fix5 the legacy raw search
    // ignored `shared` and billed nothing, so even `used_legacy - 1`
    // returned Mate. (The `shared = 0` sub-assertion is N/A for the
    // before/after comparison: the fix4 post-proof extraction gate
    // already downgraded it to Unknown pre-fix5.)
    let board = three_ply_board();
    let mut solver = DfpnSolver::new(100_000);
    solver.set_use_tt_engine(false);
    solver.set_solve_mode(SolveMode::ProofOnly);

    // Measure the full shared consumption of a cold legacy solve:
    // raw df-pn visits + estimation searches + post-proof
    // extraction/bound.
    let mut ctl_meas = Control::unlimited();
    match solver.solve_controlled(&board, &mut ctl_meas) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "the measurement run must be a cold raw solve")
        }
        other => panic!("legacy 3-ply solve must mate deterministically, got {other:?}"),
    }
    let used_legacy = ctl_meas.nodes_used();
    assert!(
        used_legacy > 0,
        "the legacy solve must consume shared nodes"
    );

    // One node short: the billed raw/estimation consumption leaves the
    // post-proof passes one node short -> Unknown.
    let mut ctl_short = Control::new(None, None, Some(used_legacy - 1));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_short),
            DfpnResult::Unknown { .. }
        ),
        "a shared budget one node short must downgrade the legacy solve to Unknown"
    );

    // Zero shared budget: Unknown (pre-fix5 N/A: the fix4 extraction
    // gate already downgraded this before fix5).
    let mut ctl_zero = Control::new(None, None, Some(0));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_zero),
            DfpnResult::Unknown { .. }
        ),
        "a zero shared budget must downgrade the legacy solve to Unknown"
    );

    // Budget-exact: raw visits, estimation, and the post-proof passes
    // all fit -> Mate.
    let mut ctl_exact = Control::new(None, None, Some(used_legacy));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut ctl_exact),
            DfpnResult::Mate { .. }
        ),
        "the budget-exact legacy solve must still mate"
    );
}

#[test]
fn solve_controlled_legacy_budget_cap_is_independent_of_reported_accounting() {
    // PR #229 fix6 item-3 regression: the legacy budget cap must be
    // observable independently of the implementation's own reported
    // `nodes_used()`. `visits` from the result and `est_nodes()` from
    // the solver are the actual raw-search work; the budget is one
    // short of that work. The new code must stop the raw search at the
    // budget and return Unknown; the pre-fix6 code may overshoot the
    // budget (and/or still return a definite value).
    let board = three_ply_board();
    let mut probe = DfpnSolver::new(100_000);
    probe.set_use_tt_engine(false);
    probe.set_solve_mode(SolveMode::ProofOnly);
    let mut ctl_probe = Control::unlimited();
    let probe_visits = match probe.solve_controlled(&board, &mut ctl_probe) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "measurement run must be a cold raw solve");
            visits
        }
        other => panic!("cold legacy 3-ply solve must mate, got {other:?}"),
    };
    let budget = probe_visits + probe.est_nodes() - 1;
    assert!(budget > 0, "the probe must have raw work to cap");

    let mut short = DfpnSolver::new(100_000);
    short.set_use_tt_engine(false);
    short.set_solve_mode(SolveMode::ProofOnly);
    let mut ctl_short = Control::new(None, None, Some(budget));
    let result = short.solve_controlled(&board, &mut ctl_short);
    let (visits, est) = match &result {
        DfpnResult::Mate { visits, .. }
        | DfpnResult::NoMate { visits, .. }
        | DfpnResult::Unknown { visits, .. } => (*visits, short.est_nodes()),
    };
    let actual = visits + est;
    assert!(
        actual <= budget,
        "legacy raw search exceeded the shared budget: actual {actual} > budget {budget}"
    );
    assert!(
        matches!(result, DfpnResult::Unknown { .. }),
        "a budget one short of the raw work must not return a definite value, got {result:?}"
    );
}

#[test]
fn solve_legacy_registration_stop_matches_base() {
    // PR #229 fix6 item-4 regression: the registration-stop downgrade
    // must be limited to `solve_controlled`. The old `solve` (no shared
    // control) must keep the base Mate on the same board/budget where
    // the controlled path downgrades one node short.
    let board = three_ply_board();
    let mut probe = DfpnSolver::new(100_000);
    probe.set_tt_mb(4);
    probe.set_use_tt_engine(true);
    probe.set_solve_mode(SolveMode::ProofDagOnly);
    let mut ctl_meas = Control::unlimited();
    let measured_visits = match probe.solve_controlled(&board, &mut ctl_meas) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "measurement run must be a cold raw solve");
            visits
        }
        other => panic!("cold ProofDagOnly solve must mate, got {other:?}"),
    };
    let used_full = ctl_meas.nodes_used();
    assert!(measured_visits > 0 && used_full > 0);

    // Old `solve` (shared = None) must not apply the registration-stop
    // downgrade; it returns the base Mate.
    let mut legacy = DfpnSolver::new(100_000);
    legacy.set_tt_mb(4);
    legacy.set_use_tt_engine(true);
    legacy.set_solve_mode(SolveMode::ProofDagOnly);
    assert!(
        matches!(legacy.solve(&board), DfpnResult::Mate { .. }),
        "old solve must return the base Mate under the registration-stop board"
    );

    // Controlled path keeps the downgrade one node short and the exact
    // budget still mates.
    let mut starved = DfpnSolver::new(100_000);
    starved.set_tt_mb(4);
    starved.set_use_tt_engine(true);
    starved.set_solve_mode(SolveMode::ProofDagOnly);
    let mut ctl_starved = Control::new(None, None, Some(used_full - 1));
    assert!(
        matches!(
            starved.solve_controlled(&board, &mut ctl_starved),
            DfpnResult::Unknown { .. }
        ),
        "controlled one node short must downgrade to Unknown"
    );

    let mut exact = DfpnSolver::new(100_000);
    exact.set_tt_mb(4);
    exact.set_use_tt_engine(true);
    exact.set_solve_mode(SolveMode::ProofDagOnly);
    let mut ctl_exact = Control::new(None, None, Some(used_full));
    assert!(
        matches!(
            exact.solve_controlled(&board, &mut ctl_exact),
            DfpnResult::Mate { .. }
        ),
        "controlled budget-exact must still mate"
    );
}

#[test]
fn full_refinement_cache_hit_caps_before_execution_and_downgrades() {
    // PR #229 fix7 P2-1 regression (Full refinement, warm exact-DAG
    // cache hit): the refinement must be capped by the shared budget
    // before it runs. One node short of the measured warm Full cost
    // must stop and downgrade, and the shared control must not execute
    // past its limit (fix6 charged after the fact and could overrun).
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();

    let mut solver = DfpnSolver::new(200_000);
    solver.set_tt_mb(4);
    solver.set_solve_mode(SolveMode::Full);
    // Warm the instance with an uncontrolled Full solve so the root
    // proof DAG / proof pieces are registered.
    assert!(
        matches!(solver.solve(&board), DfpnResult::Mate { .. }),
        "warm-up Full solve must mate"
    );

    // Warm controlled hit: no raw search (visits == 0), refinement
    // billed to shared; measure the warm cost.
    let mut ctl_warm = Control::new(None, None, Some(10_000_000));
    match solver.solve_controlled(&board, &mut ctl_warm) {
        DfpnResult::Mate { visits, .. } => assert_eq!(
            visits, 0,
            "Full warm cache hit must carry the visits:0 marker"
        ),
        other => panic!("warm Full hit must mate, got {other:?}"),
    }
    let used_warm = ctl_warm.nodes_used();
    assert!(
        used_warm > 0,
        "warm Full hit must bill verification/refinement"
    );

    // A clearly insufficient budget (half the measured warm cost):
    // the pre-cap must stop before the refinement runs and downgrade.
    let budget = (used_warm / 2).max(1);
    let mut ctl_short = Control::new(None, None, Some(budget));
    let res = solver.solve_controlled(&board, &mut ctl_short);
    assert!(
        matches!(res, DfpnResult::Unknown { .. }),
        "a half-budget warm Full call must downgrade, got {res:?}"
    );
    assert!(
        ctl_short.nodes_used() <= budget,
        "pre-execution cap violated: used {} > budget {}",
        ctl_short.nodes_used(),
        budget
    );
}

#[test]
fn full_refinement_new_proof_caps_before_execution_and_downgrades() {
    // PR #229 fix7 P2-1 regression (Full refinement, cold new proof):
    // with a budget one node short of the measured full cold cost, the
    // raw search fits but the refinement must stop before execution and
    // downgrade; shared must not overrun (fix6 post-hoc charging).
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();

    // Measure the full cold Full cost.
    let mut probe = DfpnSolver::new(200_000);
    probe.set_tt_mb(4);
    probe.set_solve_mode(SolveMode::Full);
    let mut ctl_probe = Control::unlimited();
    match probe.solve_controlled(&board, &mut ctl_probe) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "cold Full solve must run the raw search")
        }
        other => panic!("cold Full solve must mate, got {other:?}"),
    }
    let used_full = ctl_probe.nodes_used();

    // Measure the raw-search-only cost (ProofDagOnly, same engine) so
    // the one-node-short budget is above the raw search and the
    // shortfall is in the refinement.
    let mut raw = DfpnSolver::new(200_000);
    raw.set_tt_mb(4);
    raw.set_solve_mode(SolveMode::ProofDagOnly);
    let mut ctl_raw = Control::unlimited();
    match raw.solve_controlled(&board, &mut ctl_raw) {
        DfpnResult::Mate { .. } => {}
        other => panic!("cold ProofDagOnly solve must mate, got {other:?}"),
    }
    let used_raw = ctl_raw.nodes_used();
    assert!(
        used_full > used_raw + 100,
        "expected a meaningful Full refinement gap: full={used_full}, raw={used_raw}"
    );

    // A budget halfway between the raw search and the full cold
    // cost: the raw search fits, but refinement must stop before
    // execution and downgrade; shared must not overrun.
    let budget = used_raw + (used_full - used_raw) / 2;
    let mut short = DfpnSolver::new(200_000);
    short.set_tt_mb(4);
    short.set_solve_mode(SolveMode::Full);
    let mut ctl_short = Control::new(None, None, Some(budget));
    let res = short.solve_controlled(&board, &mut ctl_short);
    assert!(
        matches!(res, DfpnResult::Unknown { .. }),
        "a half-way cold Full budget must downgrade, got {res:?}"
    );
    assert!(
        ctl_short.nodes_used() <= budget,
        "pre-execution cap violated: used {} > budget {}",
        ctl_short.nodes_used(),
        budget
    );
}

#[test]
fn populate_rebuild_verify_joint_budget() {
    let board = Board::from_sfen("6Sbk/9/9/7GP/4P4/3B5/9/9/9 b - 1").unwrap();
    let mut solver = DfpnSolver::new(10_000_000);
    solver.set_tt_mb(4);
    solver.set_use_tt_engine(false);
    solver.set_keep_proofs(false);
    solver.set_solve_mode(SolveMode::Full);
    solver.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 50_000,
        max_ms: None,
    });
    let budget = 91u64;
    let mut ctl = Control::new(None, None, Some(budget));
    let _res = solver.solve_controlled(&board, &mut ctl);
    let timings = solver.last_timings();
    assert!(
        timings.pp_root_rebuilt || timings.pp_root_rebuild_nodes > 0,
        "rebuild fallback must run (rebuilt={} rebuild_nodes={})",
        timings.pp_root_rebuilt,
        timings.pp_root_rebuild_nodes
    );
    assert!(
        ctl.nodes_used() <= budget,
        "rebuild+verify exceeded shared budget: used {} > {}",
        ctl.nodes_used(),
        budget
    );
}

/// PR #229 fix8 item 3 (P2-1): a rebuild-specific `root_rebuild_budget
/// .max_ms` must remain effective when the enclosing shared `Control`
/// has a much looser deadline. Before the fix the shared deadline was
/// inherited verbatim by the rebuild child control, so the rebuild ran
/// to completion (z076: 15,573 nodes / ~136 ms) and consumed time that
/// later stages should have kept.
#[test]
fn populate_rebuild_honors_rebuild_deadline_under_longer_shared_deadline() {
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut solver = DfpnSolver::new(2_000_000);
    solver.set_tt_mb(4);
    solver.set_use_tt_engine(false);
    solver.set_keep_proofs(false);
    solver.set_solve_mode(SolveMode::Full);
    solver.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 500_000,
        max_ms: Some(1),
    });
    let mut ctl = Control::new(
        None,
        Some(Instant::now() + Duration::from_secs(60)),
        Some(10_000_000),
    );
    let res = solver.solve_controlled(&board, &mut ctl);
    let timings = solver.last_timings();
    assert!(
        !timings.pp_root_extracted_direct,
        "z076 rebuild fallback must be the code path under test"
    );
    assert!(
        timings.pp_root_rebuild_nodes > 0,
        "rebuild fallback must actually run"
    );
    assert_eq!(
        timings.pp_root_rebuild_stop,
        Some(StopReason::Deadline),
        "rebuild must stop at its own 1 ms deadline, not the 60 s shared one \
         (nodes={}, rebuilt={})",
        timings.pp_root_rebuild_nodes,
        timings.pp_root_rebuilt
    );
    assert!(
        !timings.pp_root_rebuilt,
        "an interrupted rebuild must not report a rebuilt root proof"
    );
    assert_eq!(
        ctl.stop_reason(),
        Some(StopReason::Deadline),
        "the rebuild deadline must propagate into the shared control"
    );
    assert!(
        matches!(res, DfpnResult::Unknown { .. }),
        "a deadline-interrupted rebuild must downgrade to Unknown, got {res:?}"
    );
}

/// z010 (strict mate in 27 plies): deep enough that the legacy AND/OR
/// solver's 1024-node cancellation sampling boundary is crossed.
fn z010_board() -> Board {
    Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap()
}

/// PR #229 fix8 item 2 (P1-2), direct primitive: `Solver::solve_with_stop`
/// must be governed by the *caller-supplied* stop flag, not by the
/// solver's own `self.stop`.
///
/// Deterministic pre-set flag / node-boundary form: `self.stop` is `None`
/// (set explicitly), so the only thing that can abort the search is the
/// borrowed flag passed to `solve_with_stop`. A set flag must surface as
/// `Unknown` (never a false verdict) once the 1024-node sampling boundary
/// is reached, while an unset flag on a fresh search yields the mate.
#[test]
fn solver_solve_with_stop_honors_explicit_foreign_flag() {
    let board = z010_board();

    // Set external flag, solver's own stop explicitly cleared: only the
    // borrowed flag can cancel this search.
    let mut cancelled = Solver::new(5_000_000);
    cancelled.set_exclude_mudaai(false);
    cancelled.set_cancellation(None, None);
    let external_stop = AtomicBool::new(true);
    match cancelled.solve_with_stop(&board, 27, Some(&external_stop)) {
        SolveResult::Unknown { .. } => {}
        other => panic!(
            "a set borrowed stop flag must cancel the AND/OR search to Unknown, got {other:?}"
        ),
    }

    // Control: the same configuration with an unset borrowed flag finds
    // the mate, so the Unknown above is caused by the flag alone.
    let mut reference = Solver::new(5_000_000);
    reference.set_exclude_mudaai(false);
    reference.set_cancellation(None, None);
    let external_stop = AtomicBool::new(false);
    match reference.solve_with_stop(&board, 27, Some(&external_stop)) {
        SolveResult::Mate { .. } => {}
        other => panic!("unset borrowed stop flag must still find the mate, got {other:?}"),
    }
}

/// PR #229 fix8 item 2 (P1-2), LegacyAndOr refine path: when a **shared**
/// `Control` drives the `DfpnSolver`, the legacy AND/OR refinement must be
/// governed by the shared control's stop flag, and must **not** substitute
/// the solver's own (unrelated) `self.stop` for it.
///
/// Deterministic differential (fails at b462164, passes with the fix):
/// warm the root ProofPieces cache, then set the solver's own stop flag to
/// a *set* foreign flag (distinct from the shared control's flag) and give
/// the shared control a different, *unset* flag. The shared-driven refine
/// must complete and report the minimal line; pre-fix the AND/OR search was
/// handed `self.stop` and aborted at its first 1024-node sample, leaving
/// the unrefined fallback (`pv_minimal == false`).
#[test]
fn legacy_andor_refine_observes_shared_stop_not_solver_stop() {
    let board = z010_board();

    // Warm the root ProofPieces cache with a ProofDagOnly solve so the
    // shared solve below takes the root cache-hit refine path.
    let mut solver = DfpnSolver::new(20_000_000);
    solver.set_use_tt_engine(false);
    solver.set_tt_mb(4);
    solver.set_solve_mode(SolveMode::ProofDagOnly);
    assert!(
        matches!(solver.solve(&board), DfpnResult::Mate { .. }),
        "warm-up ProofDagOnly solve must prove z010"
    );
    assert!(
        solver.proof_pieces_len() > 0,
        "warm-up solve must register the proof for the cache hit"
    );

    solver.set_solve_mode(SolveMode::Full);
    solver.set_minimization_policy(MinimizationPolicy::LegacyAndOr);
    // The solver's own stop flag is set but unrelated to this shared run.
    let solver_stop = Arc::new(AtomicBool::new(true));
    solver.set_cancellation(Some(Arc::clone(&solver_stop)), None);

    // The governing shared flag is a different, unset flag.
    let shared_stop = AtomicBool::new(false);
    let mut shared = Control::new(Some(&shared_stop), None, Some(50_000_000));
    match solver.solve_controlled(&board, &mut shared) {
        DfpnResult::Mate { pv_minimal, .. } => assert!(
            pv_minimal,
            "shared-driven LegacyAndOr refine must complete under the unset shared flag \
             (pre-fix the set solver self.stop aborted the AND/OR search and left pv_minimal=false)"
        ),
        other => panic!(
            "shared-driven LegacyAndOr refine must return a Mate under the unset shared flag, \
             got {other:?}"
        ),
    }
}

/// PR #229 fix8 item 2 (P1-2), boundary guard: a shared control whose stop
/// flag is already set must downgrade the solve to `Unknown` before any
/// unbudgeted refinement, even though the solver's own `self.stop` is
/// cleared. This pins the shared flag as the governing cancellation source
/// at the refine entry (the mid-search forwarding is covered by
/// `solver_solve_with_stop_honors_explicit_foreign_flag` and the
/// LegacyAndOr replacement test above).
#[test]
fn controlled_refine_downgrades_on_preset_shared_stop() {
    let board = z010_board();

    let mut solver = DfpnSolver::new(20_000_000);
    solver.set_use_tt_engine(false);
    solver.set_tt_mb(4);
    solver.set_solve_mode(SolveMode::ProofDagOnly);
    assert!(matches!(solver.solve(&board), DfpnResult::Mate { .. }));
    assert!(solver.proof_pieces_len() > 0);

    solver.set_solve_mode(SolveMode::Full);
    solver.set_minimization_policy(MinimizationPolicy::LegacyAndOr);
    solver.set_cancellation(None, None);

    let shared_stop = AtomicBool::new(true);
    let mut shared = Control::new(Some(&shared_stop), None, Some(50_000_000));
    assert!(
        matches!(
            solver.solve_controlled(&board, &mut shared),
            DfpnResult::Unknown { .. }
        ),
        "a pre-set shared stop flag must downgrade the controlled solve to Unknown"
    );
}

/// PR #229 fix8 item 4 (P2-2): `Control::executed_nodes()` drops the extra
/// node only when `step()` itself rejected an over-budget probe. The
/// `budget` successful steps executed real work and must all be billed.
#[test]
fn executed_nodes_excludes_only_rejected_step_probe() {
    let budget = 5u64;
    let mut ctl = Control::new(None, None, Some(budget));
    for i in 0..budget {
        assert_eq!(ctl.step(), Ok(()), "step {i} must stay within budget");
    }
    assert_eq!(ctl.step(), Err(StopReason::NodeBudget));
    assert_eq!(
        ctl.nodes_used(),
        budget + 1,
        "the rejected probe is still counted in raw nodes_used"
    );
    assert_eq!(ctl.stop_reason(), Some(StopReason::NodeBudget));
    assert_eq!(
        ctl.executed_nodes(),
        budget,
        "only the rejected step probe may be excluded"
    );
}

/// PR #229 fix8 item 4 (P2-2): real over-budget consumption billed through
/// `charge_nodes` is genuine work and must be returned in full.
///
/// Regression vs base 982a8de: the old unconditional `NodeBudget` branch
/// returned `budget` here, under-counting the parent by one node.
///
/// fix9 item 2: the mixed case (rejected step probe, then a real charge) is
/// covered by `executed_nodes_keeps_rejected_probe_after_real_charge`. The
/// fix8 expectation for it (`budget + 2`) was wrong: the rejected probe never
/// executed, so only the real charge may be added.
#[test]
fn executed_nodes_bills_real_charge_overage_in_full() {
    let budget = 5u64;
    let mut ctl = Control::new(None, None, Some(budget));
    ctl.charge_nodes(budget + 1);
    assert_eq!(ctl.nodes_used(), budget + 1);
    assert_eq!(ctl.stop_reason(), Some(StopReason::NodeBudget));
    assert_eq!(
        ctl.executed_nodes(),
        budget + 1,
        "real charge overage must not be reduced by the probe exclusion"
    );
}

/// PR #229 fix9 item 2 (P2): a rejected step probe stays excluded after real
/// consumption is billed through `charge_nodes`.
///
/// With budget 5 the 6th `step()` is rejected (raw `nodes_used` 6, one
/// non-executed increment). A subsequent `charge_nodes(1)` is real work, so
/// `executed_nodes()` must be 6 — not 7 (fix8's wrong expectation) and not 5
/// (which would under-count the real charge).
#[test]
fn executed_nodes_keeps_rejected_probe_after_real_charge() {
    let budget = 5u64;
    let mut ctl = Control::new(None, None, Some(budget));
    for _ in 0..budget {
        assert_eq!(ctl.step(), Ok(()));
    }
    assert_eq!(ctl.step(), Err(StopReason::NodeBudget));
    assert_eq!(ctl.nodes_used(), budget + 1);
    assert_eq!(ctl.executed_nodes(), budget);

    ctl.charge_nodes(1);
    assert_eq!(ctl.nodes_used(), budget + 2);
    assert_eq!(
        ctl.executed_nodes(),
        budget + 1,
        "charge_nodes must keep the rejected probe excluded"
    );
    assert_eq!(ctl.stop_reason(), Some(StopReason::NodeBudget));

    // Repeated real charges keep the same invariant.
    ctl.charge_nodes(1);
    assert_eq!(ctl.nodes_used(), budget + 3);
    assert_eq!(ctl.executed_nodes(), budget + 2);
}

/// PR #229 fix8 item 4 (P2-2): `absorb_child` keeps the old intent (a child's
/// rejected probe is not charged) but bills a child's *real* overage in full,
/// including when that overage tips the parent over its own cap.
#[test]
fn absorb_child_distinguishes_real_overage_from_rejected_probe() {
    // (a) Child's real overage: cap 5, charge 6 -> parent bills 6.
    let mut parent = Control::new(None, None, Some(100));
    let mut child = parent.sub_budget(5);
    child.charge_nodes(6);
    assert_eq!(child.executed_nodes(), 6);
    parent.absorb_child(&child);
    assert_eq!(parent.nodes_used(), 6);
    assert_eq!(parent.executed_nodes(), 6);

    // (b) Child's rejected step probe: cap 5, 6 steps -> parent bills 5.
    let mut parent = Control::new(None, None, Some(100));
    let mut child = parent.sub_budget(5);
    for _ in 0..5 {
        assert_eq!(child.step(), Ok(()));
    }
    assert_eq!(child.step(), Err(StopReason::NodeBudget));
    assert_eq!(child.executed_nodes(), 5);
    parent.absorb_child(&child);
    assert_eq!(parent.nodes_used(), 5);
    assert_eq!(parent.executed_nodes(), 5);

    // (c) Child's real overage that exhausts the parent's own cap: parent
    // stops on NodeBudget but must still report the full absorbed amount.
    let mut parent = Control::new(None, None, Some(10));
    let mut child = parent.sub_budget(10);
    child.charge_nodes(12);
    assert_eq!(child.executed_nodes(), 12);
    parent.absorb_child(&child);
    assert_eq!(parent.nodes_used(), 12);
    assert_eq!(parent.stop_reason(), Some(StopReason::NodeBudget));
    assert_eq!(
        parent.executed_nodes(),
        12,
        "a real absorbed overage must not lose one node to probe exclusion"
    );
}

/// PR #229 fix9 item 2 (P2): absorbing real child consumption must not
/// resurrect the parent's rejected step probe, and a child's own probe is
/// still never billed to the parent.
#[test]
fn absorb_child_keeps_parent_rejected_probe_after_real_child_charge() {
    let budget = 5u64;
    let mut parent = Control::new(None, None, Some(budget));
    for _ in 0..budget {
        assert_eq!(parent.step(), Ok(()));
    }
    assert_eq!(parent.step(), Err(StopReason::NodeBudget));
    assert_eq!(parent.nodes_used(), budget + 1);
    assert_eq!(parent.executed_nodes(), budget);

    // Built independently: the parent's exhausted cap must not shrink the
    // child's own budget.
    let mut child = Control::new(None, None, Some(3));
    child.charge_nodes(2);
    assert_eq!(child.executed_nodes(), 2);

    parent.absorb_child(&child);
    assert_eq!(parent.nodes_used(), budget + 1 + 2);
    assert_eq!(
        parent.executed_nodes(),
        budget + 2,
        "parent executed + child executed - the single rejected probe"
    );
    assert_eq!(parent.stop_reason(), Some(StopReason::NodeBudget));

    // A child whose only overage is its own rejected probe stays free of
    // charge for the parent, while the parent's probe remains excluded.
    let mut probe_child = Control::new(None, None, Some(2));
    assert_eq!(probe_child.step(), Ok(()));
    assert_eq!(probe_child.step(), Ok(()));
    assert_eq!(probe_child.step(), Err(StopReason::NodeBudget));
    assert_eq!(probe_child.executed_nodes(), 2);
    parent.absorb_child(&probe_child);
    assert_eq!(parent.nodes_used(), budget + 1 + 2 + 2);
    assert_eq!(parent.executed_nodes(), budget + 4);
}

/// PR #229 fix9 item 2 (P2): without a rejected probe, a child's real
/// overage is still billed in full, including past the parent's own cap
/// (the fix8 guarantee is unchanged).
#[test]
fn absorb_child_bills_real_overage_in_full_without_parent_probe() {
    let mut parent = Control::new(None, None, Some(8));
    assert_eq!(parent.step(), Ok(()));
    assert_eq!(parent.step(), Ok(()));
    assert_eq!(parent.step(), Ok(()));

    let mut child = Control::new(None, None, Some(5));
    child.charge_nodes(6);
    assert_eq!(child.executed_nodes(), 6);

    parent.absorb_child(&child);
    assert_eq!(parent.nodes_used(), 9);
    assert_eq!(parent.stop_reason(), Some(StopReason::NodeBudget));
    assert_eq!(
        parent.executed_nodes(),
        9,
        "no probe on either side: every executed node is billed"
    );
}

/// PR #229 fix8 item 4 (P2-2): `sub_budget` children start with a fresh
/// probe state and never inherit the parent's rejected-step flag.
#[test]
fn sub_budget_child_does_not_inherit_rejected_step_probe() {
    let mut parent = Control::new(None, None, Some(2));
    assert_eq!(parent.step(), Ok(()));
    assert_eq!(parent.step(), Ok(()));
    assert_eq!(parent.step(), Err(StopReason::NodeBudget));
    assert_eq!(parent.executed_nodes(), 2);

    let child = parent.sub_budget(2);
    assert_eq!(child.nodes_used(), 0);
    assert_eq!(
        child.executed_nodes(),
        0,
        "a fresh child must not inherit the parent's rejected probe exclusion"
    );
}

/// Shared assertion for PR #229 fix10 (P2): overwriting a parent's
/// `StopReason::NodeBudget` with a child's external/memory stop in
/// `absorb_child` must neither over-count (by resurrecting the parent's
/// rejected step probe) nor under-count (when the parent had no probe).
fn assert_absorb_external_stop_accounting<'a>(
    expected: StopReason,
    make_child: impl Fn(u64) -> Control<'a>,
) {
    let budget = 5u64;

    // (a) Over-counting guard: parent executes 5 steps, rejects the 6th probe,
    // then absorbs a 2-node child stopped externally -> real work is 7, not 8
    // (and not 6). Upstream grandparent must also observe 7 and the stop reason.
    let mut parent = Control::new(None, None, Some(budget));
    for _ in 0..budget {
        assert_eq!(parent.step(), Ok(()));
    }
    assert_eq!(parent.step(), Err(StopReason::NodeBudget));
    assert_eq!(parent.nodes_used(), 6);
    assert_eq!(parent.executed_nodes(), 5);

    let child = make_child(2);
    assert_eq!(child.executed_nodes(), 2);
    assert_eq!(child.stop_reason(), Some(expected));

    parent.absorb_child(&child);
    assert_eq!(parent.stop_reason(), Some(expected));
    assert_eq!(parent.nodes_used(), 8);
    assert_eq!(
        parent.executed_nodes(),
        7,
        "overwriting stop_reason with {expected:?} must keep the rejected probe excluded"
    );

    let mut grandparent = Control::new(None, None, Some(100));
    grandparent.absorb_child(&parent);
    assert_eq!(grandparent.stop_reason(), Some(expected));
    assert_eq!(grandparent.nodes_used(), 7);
    assert_eq!(grandparent.executed_nodes(), 7);

    // (b) Over-counting guard with zero-node child: probe still excluded (5, not 6).
    let mut parent_zero = Control::new(None, None, Some(budget));
    for _ in 0..budget {
        assert_eq!(parent_zero.step(), Ok(()));
    }
    assert_eq!(parent_zero.step(), Err(StopReason::NodeBudget));
    let child_zero = make_child(0);
    assert_eq!(child_zero.executed_nodes(), 0);
    parent_zero.absorb_child(&child_zero);
    assert_eq!(parent_zero.stop_reason(), Some(expected));
    assert_eq!(parent_zero.nodes_used(), 6);
    assert_eq!(parent_zero.executed_nodes(), 5);

    // (c) Under-counting guard (real overage, no probe): parent billed 6 real
    // nodes via charge_nodes, then absorbs a 2-node externally-stopped child ->
    // real work is 8, must not drop a node to 7.
    let mut parent_real = Control::new(None, None, Some(budget));
    parent_real.charge_nodes(6);
    assert_eq!(parent_real.stop_reason(), Some(StopReason::NodeBudget));
    assert_eq!(parent_real.executed_nodes(), 6);
    let child_real = make_child(2);
    parent_real.absorb_child(&child_real);
    assert_eq!(parent_real.stop_reason(), Some(expected));
    assert_eq!(parent_real.nodes_used(), 8);
    assert_eq!(
        parent_real.executed_nodes(),
        8,
        "without a rejected probe, real overage + child work must be billed in full ({expected:?})"
    );

    // (d) Under-counting guard (at-budget parent without probe, pushed over
    // budget by absorbing child): 5 real steps + 2 child nodes -> 7, not 6.
    let mut parent_exact = Control::new(None, None, Some(budget));
    for _ in 0..budget {
        assert_eq!(parent_exact.step(), Ok(()));
    }
    assert_eq!(parent_exact.stop_reason(), None);
    let child_exact = make_child(2);
    parent_exact.absorb_child(&child_exact);
    assert_eq!(parent_exact.stop_reason(), Some(expected));
    assert_eq!(parent_exact.nodes_used(), 7);
    assert_eq!(parent_exact.executed_nodes(), 7);
}

#[test]
fn absorb_child_cancelled_preserves_rejected_probe_without_over_or_under_count() {
    let stop = AtomicBool::new(true);
    assert_absorb_external_stop_accounting(StopReason::Cancelled, |nodes| {
        let mut child = Control::new(Some(&stop), None, Some(10));
        child.charge_nodes(nodes);
        assert_eq!(child.check_now(), Err(StopReason::Cancelled));
        child
    });
}

#[test]
fn absorb_child_deadline_preserves_rejected_probe_without_over_or_under_count() {
    let past = Instant::now() - Duration::from_millis(1);
    assert_absorb_external_stop_accounting(StopReason::Deadline, |nodes| {
        let mut child = Control::new(None, Some(past), Some(10));
        child.charge_nodes(nodes);
        assert_eq!(child.check_now(), Err(StopReason::Deadline));
        child
    });
}

#[test]
fn absorb_child_memory_budget_preserves_rejected_probe_without_over_or_under_count() {
    assert_absorb_external_stop_accounting(StopReason::MemoryBudget, |nodes| {
        let mut child = Control::new(None, None, Some(10)).with_memory_budget(1_000);
        child.charge_nodes(nodes);
        assert_eq!(child.check_memory(2_000), Err(StopReason::MemoryBudget));
        child
    });
}

// PR #229 fix9 item 1 (P1): the PV-verification safety net re-search runs
// within the *remaining* node budget and the caller-facing node count is
// the *sum* of the first pass and the re-search.
//
// The tests below drive the re-search deterministically through the item-1a
// seam `Solver::set_force_safety_net_retry(true)` (which simulates a
// transposition-table defect) and observe it through `Solver::retry_telemetry`
// (an independent counter system), never through the return value alone.

/// Item 1 (P1), "re-search completes" form: with a generous budget both the
/// table-enabled first pass and the table-disabled re-search finish, and the
/// reported node count is their sum. `retry_telemetry()` records one retry,
/// the first pass matches a plain (unforced) solve, and the retry consumed
/// nodes on top of it.
#[test]
fn solver_pv_retry_sums_first_and_retry_pass_nodes() {
    let board = three_ply_board();

    // Reference: a plain solve reports only the table-enabled first pass.
    let mut reference = Solver::new(100_000);
    reference.set_exclude_mudaai(false);
    let first_nodes = match reference.solve(&board, 3) {
        SolveResult::Mate { nodes, .. } => nodes,
        other => panic!("plain 3-ply solve must mate, got {other:?}"),
    };
    assert_eq!(
        reference.retry_telemetry().retries,
        0,
        "no re-search must fire on a plain solve"
    );

    // Force the re-search with room to complete.
    let mut solver = Solver::new(100_000);
    solver.set_exclude_mudaai(false);
    solver.set_force_safety_net_retry(true);
    let res = solver.solve(&board, 3);
    let tel = solver.retry_telemetry();

    assert_eq!(tel.retries, 1, "the forced re-search must run exactly once");
    assert_eq!(
        tel.first_pass_nodes, first_nodes,
        "the first pass must match the plain solve"
    );
    assert!(tel.retry_pass_nodes > 0, "the re-search must consume nodes");

    match res {
        SolveResult::Mate { nodes, .. } => {
            assert_eq!(
                nodes,
                tel.first_pass_nodes + tel.retry_pass_nodes,
                "the reported node count must be the sum of the two passes"
            );
        }
        other => panic!("a completed re-search must still report Mate, got {other:?}"),
    }
}

/// Item 1 (P1), "re-search hits the cap" form: the re-search's node limit
/// must be the *remaining* budget (`node_limit - first pass`), not a fresh
/// full `node_limit`.
///
/// z010's 27-ply mate needs ~237k nodes with the transposition table on, but
/// well over 5M with it off (measured 2026-12: 237,090 vs >5,000,000). Give
/// the re-search only `delta` remaining nodes: it aborts at the `delta + 1`
/// boundary (the search increments `self.nodes` and then tests `> limit`), so
/// the reported sum stays bounded by `node_limit + 1` rather than approaching
/// `first_nodes + node_limit` (the pre-fix double-budget behaviour).
#[test]
fn solver_pv_retry_caps_research_to_remaining_budget() {
    let board = z010_board();

    // Measure the table-enabled first pass so the remaining budget is
    // expressed relative to it (robust to node-count changes).
    let mut baseline = Solver::new(5_000_000);
    baseline.set_exclude_mudaai(false);
    let first_nodes = match baseline.solve(&board, 27) {
        SolveResult::Mate { nodes, .. } => nodes,
        other => panic!("z010 table-on solve must mate, got {other:?}"),
    };

    // Nodes left for the re-search: small enough that the table-disabled
    // re-search (which needs >5M nodes) deterministically aborts, but large
    // enough to leave a clear margin above the first pass.
    let delta = 1_000u64;
    let node_limit = first_nodes + delta;

    let mut solver = Solver::new(node_limit);
    solver.set_exclude_mudaai(false);
    solver.set_force_safety_net_retry(true);
    let res = solver.solve(&board, 27);
    let tel = solver.retry_telemetry();

    assert_eq!(tel.retries, 1, "the forced re-search must run once");
    assert_eq!(
        tel.first_pass_nodes, first_nodes,
        "the first pass must match the plain solve"
    );
    // The re-search ran with limit `node_limit - first_nodes = delta` and
    // aborted one node past it.
    assert_eq!(
        tel.retry_pass_nodes,
        delta + 1,
        "the re-search must be capped to the remaining {delta} nodes (plus the off-by-one abort node)"
    );

    match res {
        SolveResult::Unknown { nodes } => {
            assert_eq!(
                nodes,
                tel.first_pass_nodes + tel.retry_pass_nodes,
                "the reported node count must be the sum of the two passes"
            );
            assert_eq!(
                nodes,
                node_limit + 1,
                "the sum must stay within the shared budget (off-by-one only)"
            );
        }
        other => panic!("a capped re-search must abort to Unknown, got {other:?}"),
    }
}

/// Item 1 (P1): the conventional (no shared Control) path verdicts are
/// unchanged. The safety net is only reachable when the first pass returns
/// `Mate` and its PV fails independent verification, so a forced re-search
/// must preserve a proven mate (never downgrade it to NoMate/Unknown), and a
/// non-mate board must never trigger a re-search at all.
#[test]
fn solver_pv_retry_leaves_no_shared_verdicts_unchanged() {
    // Mate board: forcing the re-search still reports Mate (with summed nodes).
    let board = three_ply_board();
    let mut forced = Solver::new(100_000);
    forced.set_exclude_mudaai(false);
    forced.set_force_safety_net_retry(true);
    assert!(
        matches!(forced.solve(&board, 3), SolveResult::Mate { .. }),
        "a forced re-search must not change a proven mate into a non-mate"
    );

    // Non-mate board: the safety net keys on a `Mate` result, so it must
    // never fire (telemetry stays zero) even when forced.
    let nomate = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    let mut solver = Solver::new(100_000);
    solver.set_exclude_mudaai(false);
    solver.set_force_safety_net_retry(true);
    match solver.solve(&nomate, 7) {
        SolveResult::Mate { .. } => panic!("a lone king + single gold must not be a mate"),
        SolveResult::NoMateWithinDepth { .. } | SolveResult::Unknown { .. } => {}
    }
    assert_eq!(
        solver.retry_telemetry().retries,
        0,
        "a non-mate result must never trigger the re-search"
    );
}
