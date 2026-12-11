//! Independent composition completeness verification (Issue #221 Entry 2).
//!
//! This entry point evaluates a board position from scratch against an explicit
//! [`ConventionRuleset`] and returns a three-valued completeness verdict:
//! - [`CompletenessVerdict::Complete`]: every required check completed with no
//!   defect and no undetermined convention policy.
//! - [`CompletenessVerdict::Incomplete`]: a verified counterexample (invalid
//!   initial position, proven history-independent no-mate, side solution
//!   within or beyond the composed length, surplus hand, defender escape,
//!   non-limited defence, or ruleset-defect variation) was proven.
//! - [`CompletenessVerdict::Unknown`]: no counterexample was proven, and at
//!   least one required check or convention policy remains pending (surfaced
//!   explicitly in [`CompletenessUnknown::pending_checks`]).

use crate::board::{Board, InitValidationError, Move};
use crate::check::MateStatus;
use crate::control::{Control, StopReason};
use crate::convention::{
    CertificateRef, ConventionNote, ConventionRuleset, LengthBreakdown, SameLengthSurplusPolicy,
    VariableLengthPolicy,
};
use crate::derive::{defend_moves_sorted, refine_nr_line_controlled};
use crate::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use crate::movegen::{checking_moves, is_mated};
use crate::mudaai;
use crate::proof::{verify_proof_dag_covering, MateValue};
use crate::sakui::{
    check_attacker_alt_controlled, classify_variations_controlled, nominal_remaining,
    same_solution_r0_among_checks, CountingModel, DefenderBranchClassification, DefenderBranchKind,
    VariationClassificationReport, Verdict,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Resource limits and cancellation settings for [`verify_completeness_with_ruleset`].
#[derive(Debug, Clone)]
pub struct CompletenessConfig {
    pub solve_node_limit: u64,
    pub verify_node_limit: u64,
    pub per_alt_node_limit: u64,
    pub time_limit: Option<Duration>,
    pub stop: Option<Arc<AtomicBool>>,
}

impl CompletenessConfig {
    pub fn new(solve_node_limit: u64, verify_node_limit: u64) -> Self {
        Self {
            solve_node_limit,
            verify_node_limit,
            per_alt_node_limit: verify_node_limit.min(200_000),
            time_limit: None,
            stop: None,
        }
    }

    pub fn with_per_alt_node_limit(mut self, limit: u64) -> Self {
        self.per_alt_node_limit = limit;
        self
    }

    pub fn with_time_limit(mut self, limit: Duration) -> Self {
        self.time_limit = Some(limit);
        self
    }

    pub fn with_stop(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }
}

impl Default for CompletenessConfig {
    fn default() -> Self {
        Self::new(2_000_000, 2_000_000)
    }
}

/// Separate work counters for [`verify_completeness_with_ruleset`].
///
/// `verification_nodes` counts only completeness-verification searches
/// (`refine_nr_line_controlled`, attacker alternative checks, and variation
/// classification). `proof_replay_nodes` counts independent `ProofDag` replay
/// steps. Both counters consume `verify_node_limit`; `shortest_search_*` expose bounded shortest-mate refinement
/// counters separately.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompletenessStats {
    pub elapsed_us: u64,
    pub proof_search_visits: u64,
    pub proof_search_nodes: usize,
    pub shortest_search_visits: Option<u64>,
    pub shortest_search_nodes: Option<usize>,
    pub proof_replay_nodes: u64,
    pub verification_nodes: u64,
}

/// A verification obligation that completed cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletedCheck {
    ValidInit,
    ForcedMate {
        proof_dag_nodes: usize,
    },
    MainLineOptimalValueAndEconomy {
        value: MateValue,
    },
    AttackerUniqueness {
        checked_plies: usize,
        disproven_alternatives: usize,
        equivalence_rule: &'static str,
    },
    DefenderBranches {
        checked_branches: usize,
    },
    ConventionPolicyDecided,
}

/// Reason a defender branch remains pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefenderPendingReason {
    BudgetOrLimitReached,
    MudaaiModelUnsupported,
}

/// A remaining verification obligation preventing [`CompletenessVerdict::Complete`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingCheck {
    ForcedMateSearch,
    ProofDagVerification,
    AttackerUniquenessNotCompleted,
    DefenderBranchesNotCompleted,
    ConventionPolicyNotChecked,
    MainLineOptimalValueAndSurplus,
    MudaaiNominalCertification {
        dropped_pairs: usize,
    },
    AttackerAlternativeWithinBound {
        ply: usize,
        mv: Move,
        nominal_remaining: usize,
    },
    AttackerAlternativeUnbounded {
        ply: usize,
        mv: Move,
        disproved_within_nominal: bool,
    },
    DefenderAlternative {
        ply: usize,
        mv: Move,
        reason: DefenderPendingReason,
    },
    VariationClassificationIncomplete {
        undetermined_branches: usize,
    },
    ConventionPolicyUndetermined {
        policy: &'static str,
    },
}

/// Verified counterexample refuting completeness under the applied ruleset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletenessCounterexample {
    InvalidInit {
        error: InitValidationError,
    },
    NoMate {
        disproof_verified: bool,
        history_independent: bool,
    },
    SideSolution {
        ply: usize,
        chosen: Move,
        alt_move: Move,
        nominal_remaining: usize,
        witness_line: Option<Vec<Move>>,
        strict_bound: Option<usize>,
        longer_than_composed: Option<bool>,
        certificate_ref: Option<CertificateRef>,
    },
    SurplusHand {
        line: Vec<Move>,
        value: MateValue,
        terminal_attacker_hand: [u8; 7],
    },
    NonLimitedDefence {
        ply: usize,
        chosen: Move,
        alt_defence: Move,
        continuation_plies: Option<usize>,
        witness_line: Vec<Move>,
    },
    DefenderEscape {
        ply: usize,
        chosen: Move,
        alt_defence: Move,
    },
    SameLengthSurplus {
        branch: DefenderBranchClassification,
    },
    VariableLengthDefence {
        branch: DefenderBranchClassification,
    },
}

/// Complete proof evidence when every obligation closed with no defect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletenessProof {
    pub ruleset: ConventionRuleset,
    pub counting_model: CountingModel,
    pub line: Vec<Move>,
    pub length: usize,
    pub value: MateValue,
    pub lengths: LengthBreakdown,
    pub certificate_ref: CertificateRef,
    pub verified_checks: Vec<CompletedCheck>,
    pub variation_classification: VariationClassificationReport,
    pub convention_notes: Vec<ConventionNote>,
    pub author_intent_asserted: bool,
}

/// Refutation evidence when a counterexample was proven.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletenessRefutation {
    pub ruleset: ConventionRuleset,
    pub primary_counterexample: CompletenessCounterexample,
    pub additional_counterexamples: Vec<CompletenessCounterexample>,
    pub mate_status: MateStatus,
    pub candidate_line: Option<Vec<Move>>,
    pub lengths: Option<LengthBreakdown>,
    pub certificate_ref: Option<CertificateRef>,
    pub early_terminated: bool,
    pub completed_checks: Vec<CompletedCheck>,
    pub skipped_checks: Vec<PendingCheck>,
    pub convention_notes: Vec<ConventionNote>,
}

/// Undetermined completeness result listing every remaining obligation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletenessUnknown {
    pub ruleset: ConventionRuleset,
    pub mate_status: MateStatus,
    pub candidate_line: Option<Vec<Move>>,
    pub lengths: Option<LengthBreakdown>,
    pub certificate_ref: Option<CertificateRef>,
    pub completed_checks: Vec<CompletedCheck>,
    pub pending_checks: Vec<PendingCheck>,
    pub stop_reason: Option<StopReason>,
    pub variation_classification: Option<VariationClassificationReport>,
    pub convention_notes: Vec<ConventionNote>,
}

/// Three-valued completeness verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletenessVerdict {
    Complete(CompletenessProof),
    Incomplete(CompletenessRefutation),
    Unknown(CompletenessUnknown),
}

impl CompletenessVerdict {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Complete(_) => "complete",
            Self::Incomplete(_) => "incomplete",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// Full output of [`verify_completeness_with_ruleset`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletenessResult {
    pub verdict: CompletenessVerdict,
    pub stats: CompletenessStats,
}

fn completeness_notes(ruleset: &ConventionRuleset) -> Vec<ConventionNote> {
    let mut notes = Vec::new();
    if ruleset.same_length_surplus_hand == SameLengthSurplusPolicy::Undetermined {
        notes.push(ConventionNote::SameLengthSurplusPolicyUndetermined);
    }
    if ruleset.variable_length_defence == VariableLengthPolicy::Undetermined {
        notes.push(ConventionNote::VariableLengthPolicyUndetermined);
    }
    notes.push(ConventionNote::AuthorIntentNotAssertedFromBoard);
    notes
}

fn infer_stop_reason(
    stop: &Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    fallback: Option<StopReason>,
) -> Option<StopReason> {
    if let Some(flag) = stop.as_ref() {
        if flag.load(Ordering::Relaxed) {
            return Some(StopReason::Cancelled);
        }
    }
    if let Some(dl) = deadline {
        if Instant::now() >= dl {
            return Some(StopReason::Deadline);
        }
    }
    fallback
}

// The stage number identifies the check that produced the counterexample.
// Later obligations have not been carried out; branch-specific obligations
// already discovered are retained as well.
fn skipped_after(pending: &[PendingCheck], stage: u8) -> Vec<PendingCheck> {
    let mut skipped = pending.to_vec();
    if stage == 0 {
        skipped.push(PendingCheck::ForcedMateSearch);
    }
    if stage <= 1 {
        skipped.push(PendingCheck::ProofDagVerification);
    }
    if stage <= 1 {
        skipped.push(PendingCheck::MainLineOptimalValueAndSurplus);
    }
    if stage <= 3 {
        skipped.push(PendingCheck::AttackerUniquenessNotCompleted);
    }
    if stage <= 4 {
        skipped.push(PendingCheck::DefenderBranchesNotCompleted);
    }
    skipped.push(PendingCheck::ConventionPolicyNotChecked);
    skipped
}

fn verification_stop_reason(
    ctl: &Control,
    stop: &Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> Option<StopReason> {
    ctl.stop_reason()
        .or_else(|| infer_stop_reason(stop, deadline, None))
        .or_else(|| (ctl.remaining_budget() == Some(0)).then_some(StopReason::NodeBudget))
}

struct AttackerAltItem {
    ply: usize,
    pos_idx: usize,
    chosen: Move,
    mv: Move,
    rem: usize,
    disproved_within_nominal: bool,
    proved_within_nominal: bool,
    disproved_unbounded: bool,
    local_budget_exhausted: bool,
}

fn branch_to_counterexample(branch: DefenderBranchClassification) -> CompletenessCounterexample {
    let ply = branch.branch_ply + 1;
    let chosen = branch.composed_reply;
    let alt_defence = branch.reply;
    match branch.kind {
        DefenderBranchKind::Escape => CompletenessCounterexample::DefenderEscape {
            ply,
            chosen,
            alt_defence,
        },
        DefenderBranchKind::Hendo { .. } => CompletenessCounterexample::NonLimitedDefence {
            ply,
            chosen,
            alt_defence,
            continuation_plies: branch.eval.map(|e| e.plies.saturating_sub(ply)),
            witness_line: branch.witness_line,
        },
        DefenderBranchKind::SameLengthSurplus => {
            CompletenessCounterexample::SameLengthSurplus { branch }
        }
        DefenderBranchKind::Hencho { .. } => {
            CompletenessCounterexample::VariableLengthDefence { branch }
        }
        DefenderBranchKind::ShortVariation { .. } | DefenderBranchKind::Undetermined => {
            unreachable!("non-defect branch passed to branch_to_counterexample")
        }
    }
}

/// Verify completeness under [`ConventionRuleset::DEFAULT`].
pub fn verify_completeness(board: &Board, config: &CompletenessConfig) -> CompletenessResult {
    verify_completeness_with_ruleset(board, config, &ConventionRuleset::DEFAULT)
}

/// Verify completeness of `board` under an explicit [`ConventionRuleset`].
pub fn verify_completeness_with_ruleset(
    board: &Board,
    config: &CompletenessConfig,
    ruleset: &ConventionRuleset,
) -> CompletenessResult {
    // Run on a 16 MiB stack so callers on small threads (e.g. Rust's default
    // 2 MiB debug test threads) never hit stack overflow during deep df-pn or
    // (n, r) probes.
    let board_owned = board.clone();
    let cfg_owned = config.clone();
    let ruleset_copy = *ruleset;
    if let Ok(handle) = std::thread::Builder::new()
        .name("verify-completeness".to_string())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || verify_completeness_inner(&board_owned, &cfg_owned, &ruleset_copy))
    {
        if let Ok(res) = handle.join() {
            return res;
        }
    }
    verify_completeness_inner(board, config, ruleset)
}

fn verify_completeness_inner(
    board: &Board,
    config: &CompletenessConfig,
    ruleset: &ConventionRuleset,
) -> CompletenessResult {
    let t_start = Instant::now();
    let deadline = config.time_limit.map(|d| t_start + d);
    let mut stats = CompletenessStats::default();
    let notes = completeness_notes(ruleset);
    let mut completed_checks = Vec::new();
    let mut pending_checks = Vec::new();

    // Record undecided policies even when a later stage stops early.
    if ruleset.same_length_surplus_hand == SameLengthSurplusPolicy::Undetermined {
        pending_checks.push(PendingCheck::ConventionPolicyUndetermined {
            policy: "same_length_surplus_hand",
        });
    }
    if ruleset.variable_length_defence == VariableLengthPolicy::Undetermined {
        pending_checks.push(PendingCheck::ConventionPolicyUndetermined {
            policy: "variable_length_defence",
        });
    }

    // Stage 1: Initial position admissibility ValidInit(x_0).
    let attacker = board.turn;
    if let Err(error) = board.validate_init(attacker) {
        stats.elapsed_us = t_start.elapsed().as_micros() as u64;
        return CompletenessResult {
            verdict: CompletenessVerdict::Incomplete(CompletenessRefutation {
                ruleset: *ruleset,
                primary_counterexample: CompletenessCounterexample::InvalidInit { error },
                additional_counterexamples: Vec::new(),
                mate_status: MateStatus::Unknown,
                candidate_line: None,
                lengths: None,
                certificate_ref: None,
                early_terminated: true,
                completed_checks,
                skipped_checks: skipped_after(&pending_checks, 0),
                convention_notes: notes,
            }),
            stats,
        };
    }
    completed_checks.push(CompletedCheck::ValidInit);

    // Pre-check stop flag, deadline, or zero solve budget before root search.
    if let Some(reason) = infer_stop_reason(&config.stop, deadline, None) {
        pending_checks.push(PendingCheck::ForcedMateSearch);
        stats.elapsed_us = t_start.elapsed().as_micros() as u64;
        return CompletenessResult {
            verdict: CompletenessVerdict::Unknown(CompletenessUnknown {
                ruleset: *ruleset,
                mate_status: MateStatus::Unknown,
                candidate_line: None,
                lengths: None,
                certificate_ref: None,
                completed_checks,
                pending_checks,
                stop_reason: Some(reason),
                variation_classification: None,
                convention_notes: notes,
            }),
            stats,
        };
    }
    if config.solve_node_limit == 0 {
        pending_checks.push(PendingCheck::ForcedMateSearch);
        stats.elapsed_us = t_start.elapsed().as_micros() as u64;
        return CompletenessResult {
            verdict: CompletenessVerdict::Unknown(CompletenessUnknown {
                ruleset: *ruleset,
                mate_status: MateStatus::Unknown,
                candidate_line: None,
                lengths: None,
                certificate_ref: None,
                completed_checks,
                pending_checks,
                stop_reason: Some(StopReason::NodeBudget),
                variation_classification: None,
                convention_notes: notes,
            }),
            stats,
        };
    }

    // Stage 2: Root forced-mate proof + independent covering ProofDag replay.
    let mut root_solver = Box::new(DfpnSolver::new(config.solve_node_limit));
    root_solver.set_cancellation(config.stop.clone(), deadline);
    let root_res = root_solver.solve(board);
    if let Some(shortest) = root_solver.last_shortest_stats() {
        stats.shortest_search_visits = Some(shortest.bounded_visits);
        stats.shortest_search_nodes = Some(shortest.bounded_nodes);
    }

    let (vp, dag_nodes, strict_bound) = match root_res {
        DfpnResult::NoMate { visits, nodes } => {
            stats.proof_search_visits = visits;
            stats.proof_search_nodes = nodes;
            stats.elapsed_us = t_start.elapsed().as_micros() as u64;
            if !root_solver.nomate_disproof_touches_history() {
                return CompletenessResult {
                    verdict: CompletenessVerdict::Incomplete(CompletenessRefutation {
                        ruleset: *ruleset,
                        primary_counterexample: CompletenessCounterexample::NoMate {
                            disproof_verified: false,
                            history_independent: true,
                        },
                        additional_counterexamples: Vec::new(),
                        mate_status: MateStatus::NoMate,
                        candidate_line: None,
                        lengths: None,
                        certificate_ref: None,
                        early_terminated: true,
                        completed_checks,
                        skipped_checks: skipped_after(&pending_checks, 1),
                        convention_notes: notes,
                    }),
                    stats,
                };
            }
            pending_checks.push(PendingCheck::ForcedMateSearch);
            return CompletenessResult {
                verdict: CompletenessVerdict::Unknown(CompletenessUnknown {
                    ruleset: *ruleset,
                    mate_status: MateStatus::Unknown,
                    candidate_line: None,
                    lengths: None,
                    certificate_ref: None,
                    completed_checks,
                    pending_checks,
                    stop_reason: infer_stop_reason(&config.stop, deadline, None),
                    variation_classification: None,
                    convention_notes: notes,
                }),
                stats,
            };
        }
        DfpnResult::Unknown { visits, nodes } => {
            stats.proof_search_visits = visits;
            stats.proof_search_nodes = nodes;
            stats.elapsed_us = t_start.elapsed().as_micros() as u64;
            pending_checks.push(PendingCheck::ForcedMateSearch);
            return CompletenessResult {
                verdict: CompletenessVerdict::Unknown(CompletenessUnknown {
                    ruleset: *ruleset,
                    mate_status: MateStatus::Unknown,
                    candidate_line: None,
                    lengths: None,
                    certificate_ref: None,
                    completed_checks,
                    pending_checks,
                    stop_reason: infer_stop_reason(
                        &config.stop,
                        deadline,
                        Some(StopReason::NodeBudget),
                    ),
                    variation_classification: None,
                    convention_notes: notes,
                }),
                stats,
            };
        }
        DfpnResult::Mate { visits, nodes, .. } => {
            stats.proof_search_visits = visits;
            stats.proof_search_nodes = nodes;
            let Some(dag) = root_solver.last_covering_proof_dag() else {
                stats.elapsed_us = t_start.elapsed().as_micros() as u64;
                pending_checks.push(PendingCheck::ProofDagVerification);
                return CompletenessResult {
                    verdict: CompletenessVerdict::Unknown(CompletenessUnknown {
                        ruleset: *ruleset,
                        mate_status: MateStatus::Unknown,
                        candidate_line: None,
                        lengths: None,
                        certificate_ref: None,
                        completed_checks,
                        pending_checks,
                        stop_reason: infer_stop_reason(&config.stop, deadline, None),
                        variation_classification: None,
                        convention_notes: notes,
                    }),
                    stats,
                };
            };
            let mut replay_ctl = Control::new(config.stop.as_deref(), deadline, None);
            let replay = verify_proof_dag_covering(board, dag, attacker, &mut replay_ctl);
            stats.proof_replay_nodes = stats
                .proof_replay_nodes
                .saturating_add(replay_ctl.nodes_used());
            let vp = match replay {
                Ok(Some(vp)) => vp,
                _ => {
                    stats.elapsed_us = t_start.elapsed().as_micros() as u64;
                    pending_checks.push(PendingCheck::ProofDagVerification);
                    return CompletenessResult {
                        verdict: CompletenessVerdict::Unknown(CompletenessUnknown {
                            ruleset: *ruleset,
                            mate_status: MateStatus::Unknown,
                            candidate_line: None,
                            lengths: None,
                            certificate_ref: None,
                            completed_checks,
                            pending_checks,
                            stop_reason: replay_ctl
                                .stop_reason()
                                .or_else(|| infer_stop_reason(&config.stop, deadline, None)),
                            variation_classification: None,
                            convention_notes: notes,
                        }),
                        stats,
                    };
                }
            };
            let dag_nodes = dag.len();
            let bound = root_solver
                .last_proven_upper_bound()
                .unwrap_or(vp.upper_bound)
                .min(vp.upper_bound);
            (vp, dag_nodes, bound)
        }
    };

    let cert_ref = CertificateRef::covering_proof_dag(dag_nodes);
    completed_checks.push(CompletedCheck::ForcedMate {
        proof_dag_nodes: dag_nodes,
    });

    // Shared verification budget for Stages 3-5.
    let mut verify_ctl = Control::new(
        config.stop.as_deref(),
        deadline,
        Some(config.verify_node_limit),
    );

    // Stage 3: (n, r) optimal value, main-line surplus check, and mudaai filtering.
    let (value, value_refined, raw_pv) =
        refine_nr_line_controlled(board, attacker, vp.value, vp.pv, &mut verify_ctl);
    let mut filter_ctl = Control::new(
        config.stop.as_deref(),
        deadline,
        verify_ctl.remaining_budget(),
    );
    let (line, dropped, filter_aborted) =
        match mudaai::filter_pv_controlled(board, &raw_pv, &mut filter_ctl) {
            Ok((filtered, d)) => {
                verify_ctl.absorb_child(&filter_ctl);
                (filtered, d, false)
            }
            Err(_) => {
                verify_ctl.absorb_child(&filter_ctl);
                (raw_pv, 0, true)
            }
        };

    let effective_strict = strict_bound.min(value.plies);
    let lengths = LengthBreakdown::from_derived(
        effective_strict,
        line.len(),
        !is_mated(board),
        cert_ref,
        ruleset,
    );

    if value_refined && dropped == 0 && !filter_aborted {
        if value.has_surplus() {
            let final_board = line.iter().fold(board.clone(), |b, &mv| b.apply(mv));
            let terminal_attacker_hand = *final_board.hand(attacker);
            stats.verification_nodes = verify_ctl.nodes_used();
            stats.elapsed_us = t_start.elapsed().as_micros() as u64;
            return CompletenessResult {
                verdict: CompletenessVerdict::Incomplete(CompletenessRefutation {
                    ruleset: *ruleset,
                    primary_counterexample: CompletenessCounterexample::SurplusHand {
                        line: line.clone(),
                        value,
                        terminal_attacker_hand,
                    },
                    additional_counterexamples: Vec::new(),
                    mate_status: MateStatus::ProvenMate,
                    candidate_line: Some(line),
                    lengths: Some(lengths),
                    certificate_ref: Some(cert_ref),
                    early_terminated: true,
                    completed_checks,
                    skipped_checks: skipped_after(&pending_checks, 2),
                    convention_notes: notes,
                }),
                stats,
            };
        }
        completed_checks.push(CompletedCheck::MainLineOptimalValueAndEconomy { value });
    } else {
        if !value_refined || filter_aborted {
            pending_checks.push(PendingCheck::MainLineOptimalValueAndSurplus);
        }
        if dropped > 0 {
            pending_checks.push(PendingCheck::MudaaiNominalCertification {
                dropped_pairs: dropped,
            });
        }
    }

    // Build positions along the candidate line for Stages 4-5.
    let mut positions = Vec::with_capacity(line.len() + 1);
    positions.push(board.clone());
    for &mv in &line {
        let next = positions.last().expect("root").apply(mv);
        positions.push(next);
    }

    // Stage 4: Attacker alternatives (余詰), skipping same_solution_r0 equivalents.
    let mut attacker_alts = Vec::new();
    let mut checked_attacker_plies = 0usize;
    for i in (0..line.len()).step_by(2) {
        checked_attacker_plies += 1;
        let pos = &positions[i];
        let chosen = line[i];
        let rem = nominal_remaining(&positions, &line, i);
        let checks = checking_moves(pos);
        for &mv in &checks {
            if same_solution_r0_among_checks(pos, &checks, chosen, mv) {
                continue;
            }
            attacker_alts.push(AttackerAltItem {
                ply: i + 1,
                pos_idx: i,
                chosen,
                mv,
                rem,
                disproved_within_nominal: false,
                proved_within_nominal: false,
                disproved_unbounded: false,
                local_budget_exhausted: false,
            });
        }
    }

    // Stage 4a: Bounded nominal check within remaining length.
    for alt in &mut attacker_alts {
        if verify_ctl.check_now().is_err() || verify_ctl.remaining_budget() == Some(0) {
            break;
        }
        let before = verify_ctl.nodes_used();
        let verdict = check_attacker_alt_controlled(
            &positions[alt.pos_idx],
            alt.mv,
            alt.rem,
            config.per_alt_node_limit,
            &mut verify_ctl,
        );
        match verdict {
            Verdict::Yes => {
                alt.proved_within_nominal = true;
                // A terminal mate has a complete, independently replayable
                // witness. Longer nominal proofs currently carry no proof DAG.
                if is_mated(&positions[alt.pos_idx].apply(alt.mv)) {
                    stats.verification_nodes = verify_ctl.nodes_used();
                    stats.elapsed_us = t_start.elapsed().as_micros() as u64;
                    return CompletenessResult {
                        verdict: CompletenessVerdict::Incomplete(CompletenessRefutation {
                            ruleset: *ruleset,
                            primary_counterexample: CompletenessCounterexample::SideSolution {
                                ply: alt.ply,
                                chosen: alt.chosen,
                                alt_move: alt.mv,
                                nominal_remaining: alt.rem,
                                witness_line: Some(vec![alt.mv]),
                                strict_bound: Some(1),
                                longer_than_composed: Some(false),
                                certificate_ref: None,
                            },
                            additional_counterexamples: Vec::new(),
                            mate_status: MateStatus::ProvenMate,
                            candidate_line: Some(line),
                            lengths: Some(lengths),
                            certificate_ref: Some(cert_ref),
                            early_terminated: true,
                            completed_checks,
                            skipped_checks: skipped_after(&pending_checks, 3),
                            convention_notes: notes,
                        }),
                        stats,
                    };
                }
            }
            Verdict::No => {
                alt.disproved_within_nominal = true;
            }
            Verdict::Unknown => {
                alt.local_budget_exhausted =
                    verify_ctl.nodes_used().saturating_sub(before) >= config.per_alt_node_limit;
            }
        }
    }

    // Stage 4b: Unbounded mate / history-independent disproof check (REQ-005).
    let mut alt_solver = Box::new(DfpnSolver::new(config.per_alt_node_limit));
    alt_solver.set_tt_mb(2);
    alt_solver.set_solve_mode(SolveMode::ProofDagOnly);

    let mut disproven_unbounded_count = 0usize;
    let mut pending_local_budget_exhausted = false;
    for alt in &mut attacker_alts {
        let after_alt = positions[alt.pos_idx].apply(alt.mv);
        if is_mated(&after_alt) {
            stats.verification_nodes = verify_ctl.nodes_used();
            stats.elapsed_us = t_start.elapsed().as_micros() as u64;
            return CompletenessResult {
                verdict: CompletenessVerdict::Incomplete(CompletenessRefutation {
                    ruleset: *ruleset,
                    primary_counterexample: CompletenessCounterexample::SideSolution {
                        ply: alt.ply,
                        chosen: alt.chosen,
                        alt_move: alt.mv,
                        nominal_remaining: alt.rem,
                        witness_line: Some(vec![alt.mv]),
                        strict_bound: Some(1),
                        longer_than_composed: Some(false),
                        certificate_ref: None,
                    },
                    additional_counterexamples: Vec::new(),
                    mate_status: MateStatus::ProvenMate,
                    candidate_line: Some(line),
                    lengths: Some(lengths),
                    certificate_ref: Some(cert_ref),
                    early_terminated: true,
                    completed_checks,
                    skipped_checks: skipped_after(&pending_checks, 3),
                    convention_notes: notes,
                }),
                stats,
            };
        }

        let evasions = defend_moves_sorted(&after_alt);
        let mut disproven = false;
        let mut saw_unknown = false;
        // (evasion_move, strict_sub_bound, sub_pv, dag_nodes)
        let mut worst_witness: Option<(Move, usize, Vec<Move>, usize)> = None;

        for ev in evasions {
            if verify_ctl.check_now().is_err() {
                saw_unknown = true;
                break;
            }
            let probe_budget = match verify_ctl.remaining_budget() {
                Some(0) => {
                    saw_unknown = true;
                    break;
                }
                Some(rem) => rem.min(config.per_alt_node_limit),
                None => config.per_alt_node_limit,
            };
            if probe_budget == 0 {
                alt.local_budget_exhausted = true;
                saw_unknown = true;
                break;
            }
            let next_pos = after_alt.apply(ev);
            alt_solver.set_visit_budget(probe_budget);
            alt_solver.set_cancellation(config.stop.clone(), deadline);
            match alt_solver.solve(&next_pos) {
                DfpnResult::NoMate { visits, .. } => {
                    verify_ctl.charge_nodes(visits.max(1));
                    let _ = verify_ctl.check_now();
                    if !alt_solver.nomate_disproof_touches_history() {
                        disproven = true;
                        break;
                    }
                    saw_unknown = true;
                }
                DfpnResult::Unknown { visits, .. } => {
                    alt.local_budget_exhausted |= visits >= probe_budget;
                    verify_ctl.charge_nodes(visits.max(1));
                    let _ = verify_ctl.check_now();
                    saw_unknown = true;
                }
                DfpnResult::Mate { visits, .. } => {
                    verify_ctl.charge_nodes(visits.max(1));
                    let _ = verify_ctl.check_now();
                    let Some(alt_dag) = alt_solver.last_covering_proof_dag().cloned() else {
                        saw_unknown = true;
                        continue;
                    };
                    let mut replay_ctl = Control::new(config.stop.as_deref(), deadline, None);
                    let replay =
                        verify_proof_dag_covering(&next_pos, &alt_dag, attacker, &mut replay_ctl);
                    stats.proof_replay_nodes = stats
                        .proof_replay_nodes
                        .saturating_add(replay_ctl.nodes_used());
                    if replay_ctl.is_aborted_externally() {
                        let _ = verify_ctl.check_now();
                    }
                    let Ok(Some(alt_vp)) = replay else {
                        saw_unknown = true;
                        continue;
                    };
                    let sub_bound = alt_solver
                        .last_proven_upper_bound()
                        .unwrap_or(alt_vp.upper_bound)
                        .min(alt_vp.upper_bound);
                    let replace = worst_witness
                        .as_ref()
                        .is_none_or(|(_, best_b, _, _)| sub_bound > *best_b);
                    if replace {
                        worst_witness = Some((ev, sub_bound, alt_vp.pv, alt_dag.len()));
                    }
                }
            }
        }

        if disproven {
            alt.disproved_unbounded = true;
            disproven_unbounded_count += 1;
        } else if !saw_unknown {
            // Every defender evasion after `alt.mv` has a verified ProofDag.
            let (witness_line, strict_bound_val, alt_cert) = match worst_witness {
                Some((ev, sub_b, sub_pv, alt_dag_nodes)) => {
                    let mut w = Vec::with_capacity(2 + sub_pv.len());
                    w.push(alt.mv);
                    w.push(ev);
                    w.extend(sub_pv);
                    (
                        Some(w),
                        Some(2 + sub_b),
                        Some(CertificateRef::covering_proof_dag(alt_dag_nodes)),
                    )
                }
                None => (Some(vec![alt.mv]), Some(1), None),
            };
            let longer_than_composed = if alt.proved_within_nominal {
                Some(false)
            } else if alt.disproved_within_nominal {
                Some(true)
            } else if strict_bound_val.is_some_and(|sb| sb <= alt.rem.saturating_add(1)) {
                Some(false)
            } else {
                None
            };
            stats.verification_nodes = verify_ctl.nodes_used();
            stats.elapsed_us = t_start.elapsed().as_micros() as u64;
            return CompletenessResult {
                verdict: CompletenessVerdict::Incomplete(CompletenessRefutation {
                    ruleset: *ruleset,
                    primary_counterexample: CompletenessCounterexample::SideSolution {
                        ply: alt.ply,
                        chosen: alt.chosen,
                        alt_move: alt.mv,
                        nominal_remaining: alt.rem,
                        witness_line,
                        strict_bound: strict_bound_val,
                        longer_than_composed,
                        certificate_ref: alt_cert,
                    },
                    additional_counterexamples: Vec::new(),
                    mate_status: MateStatus::ProvenMate,
                    candidate_line: Some(line),
                    lengths: Some(lengths),
                    certificate_ref: Some(cert_ref),
                    early_terminated: true,
                    completed_checks,
                    skipped_checks: skipped_after(&pending_checks, 3),
                    convention_notes: notes,
                }),
                stats,
            };
        } else if alt.disproved_within_nominal {
            pending_local_budget_exhausted |= alt.local_budget_exhausted;
            pending_checks.push(PendingCheck::AttackerAlternativeUnbounded {
                ply: alt.ply,
                mv: alt.mv,
                disproved_within_nominal: true,
            });
        } else {
            pending_local_budget_exhausted |= alt.local_budget_exhausted;
            pending_checks.push(PendingCheck::AttackerAlternativeWithinBound {
                ply: alt.ply,
                mv: alt.mv,
                nominal_remaining: alt.rem,
            });
        }
    }

    if disproven_unbounded_count == attacker_alts.len() {
        completed_checks.push(CompletedCheck::AttackerUniqueness {
            checked_plies: checked_attacker_plies,
            disproven_alternatives: disproven_unbounded_count,
            equivalence_rule: "same_solution_r0",
        });
    }

    // Stage 5: Defender alternatives & variation classification.
    let variation_classification = if dropped == 0 && !filter_aborted {
        let nr_budget = config.per_alt_node_limit.min(40_000);
        let (vc, early_defect) = classify_variations_controlled(
            board,
            &line,
            CountingModel::BasicAllLegal,
            ruleset,
            &mut verify_ctl,
            config.stop.clone(),
            config.per_alt_node_limit,
            nr_budget,
            &mut stats.proof_replay_nodes,
            true,
        );
        if let Some(defect_branch) = early_defect {
            let cex = branch_to_counterexample(defect_branch);
            stats.verification_nodes = verify_ctl.nodes_used();
            stats.elapsed_us = t_start.elapsed().as_micros() as u64;
            return CompletenessResult {
                verdict: CompletenessVerdict::Incomplete(CompletenessRefutation {
                    ruleset: *ruleset,
                    primary_counterexample: cex,
                    additional_counterexamples: Vec::new(),
                    mate_status: MateStatus::ProvenMate,
                    candidate_line: Some(line),
                    lengths: Some(lengths),
                    certificate_ref: Some(cert_ref),
                    early_terminated: true,
                    completed_checks,
                    skipped_checks: skipped_after(&pending_checks, 4),
                    convention_notes: notes,
                }),
                stats,
            };
        }

        let mut undetermined_count = 0usize;
        for b in &vc.defender_branches {
            if matches!(b.kind, DefenderBranchKind::Undetermined) {
                undetermined_count += 1;
                pending_checks.push(PendingCheck::DefenderAlternative {
                    ply: b.branch_ply + 1,
                    mv: b.reply,
                    reason: DefenderPendingReason::BudgetOrLimitReached,
                });
            }
        }
        if vc.all_defender_branches_determined() {
            completed_checks.push(CompletedCheck::DefenderBranches {
                checked_branches: vc.defender_branches.len(),
            });
        } else if undetermined_count == 0 || !vc.inspection_completed {
            pending_checks.push(PendingCheck::VariationClassificationIncomplete {
                undetermined_branches: undetermined_count,
            });
        }
        Some(vc)
    } else {
        // The nominal fallback has no shared control, so leave these
        // branches pending rather than execute an unbounded search.
        let reason = if dropped > 0 {
            DefenderPendingReason::MudaaiModelUnsupported
        } else {
            DefenderPendingReason::BudgetOrLimitReached
        };
        let mut branch_count = 0usize;
        for p in (1..line.len()).step_by(2) {
            let y = &positions[p];
            let composed_reply = line[p];
            for mv in defend_moves_sorted(y) {
                if mv == composed_reply {
                    continue;
                }
                branch_count += 1;
                pending_checks.push(PendingCheck::DefenderAlternative {
                    ply: p + 1,
                    mv,
                    reason,
                });
            }
        }
        pending_checks.push(PendingCheck::VariationClassificationIncomplete {
            undetermined_branches: branch_count,
        });
        None
    };

    // Stage 6: Convention ruleset policy check and three-valued aggregation.
    if !ruleset.has_undetermined_policy() {
        completed_checks.push(CompletedCheck::ConventionPolicyDecided);
    }

    stats.verification_nodes = verify_ctl.nodes_used();
    stats.elapsed_us = t_start.elapsed().as_micros() as u64;

    if pending_checks.is_empty() {
        let vc = variation_classification
            .expect("variation classification must exist when pending_checks is empty");
        CompletenessResult {
            verdict: CompletenessVerdict::Complete(CompletenessProof {
                ruleset: *ruleset,
                counting_model: CountingModel::BasicAllLegal,
                length: line.len(),
                line,
                value,
                lengths,
                certificate_ref: cert_ref,
                verified_checks: completed_checks,
                variation_classification: vc,
                convention_notes: notes,
                author_intent_asserted: ruleset.author_intent.asserts_intent(),
            }),
            stats,
        }
    } else {
        CompletenessResult {
            verdict: CompletenessVerdict::Unknown(CompletenessUnknown {
                ruleset: *ruleset,
                mate_status: MateStatus::ProvenMate,
                candidate_line: Some(line),
                lengths: Some(lengths),
                certificate_ref: Some(cert_ref),
                completed_checks,
                pending_checks,
                stop_reason: verification_stop_reason(&verify_ctl, &config.stop, deadline)
                    .or(pending_local_budget_exhausted.then_some(StopReason::NodeBudget)),
                variation_classification,
                convention_notes: notes,
            }),
            stats,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convention::AuthorIntentPolicy;

    #[test]
    fn early_invalid_init_reports_unperformed_checks_and_policies() {
        let board = Board::from_sfen("4k4/4G4/4P4/9/9/9/9/9/4K4 b - 1").unwrap();
        let result = verify_completeness(&board, &CompletenessConfig::new(100_000, 100_000));
        let CompletenessVerdict::Incomplete(refutation) = result.verdict else {
            panic!("expected invalid init");
        };
        assert!(refutation
            .skipped_checks
            .contains(&PendingCheck::ForcedMateSearch));
        assert!(refutation
            .skipped_checks
            .contains(&PendingCheck::ProofDagVerification));
        assert!(refutation
            .skipped_checks
            .contains(&PendingCheck::AttackerUniquenessNotCompleted));
        assert!(refutation
            .skipped_checks
            .contains(&PendingCheck::DefenderBranchesNotCompleted));
        assert!(refutation
            .skipped_checks
            .iter()
            .any(|p| matches!(p, PendingCheck::ConventionPolicyUndetermined { .. })));
    }

    #[test]
    fn local_alternative_budget_exhaustion_reports_reason() {
        let board = Board::from_sfen("9/7sl/6P1k/9/6G1P/6L2/9/9/9 b B 1").unwrap();
        let cfg = CompletenessConfig::new(200_000, 500_000).with_per_alt_node_limit(0);
        let result = verify_completeness(&board, &cfg);
        match result.verdict {
            CompletenessVerdict::Unknown(unknown) => {
                assert!(unknown.pending_checks.iter().any(|p| matches!(
                    p,
                    PendingCheck::AttackerAlternativeWithinBound { .. }
                        | PendingCheck::AttackerAlternativeUnbounded { .. }
                )));
                assert_eq!(unknown.stop_reason, Some(StopReason::NodeBudget));
            }
            other => panic!("expected unresolved alternative, got {other:?}"),
        }
    }

    #[test]
    fn exact_budget_boundary_reports_node_budget() {
        let mut ctl = Control::new(None, None, Some(1));
        ctl.charge_nodes(1);
        assert_eq!(
            verification_stop_reason(&ctl, &None, None),
            Some(StopReason::NodeBudget)
        );
    }

    #[test]
    fn immediate_side_mate_has_replayable_witness() {
        let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b G 1").unwrap();
        let cfg = CompletenessConfig::new(100_000, 100_000);
        let result = verify_completeness(&board, &cfg);
        let CompletenessVerdict::Incomplete(refutation) = result.verdict else {
            panic!("expected an incomplete composition");
        };
        let CompletenessCounterexample::SideSolution {
            ply,
            alt_move,
            witness_line,
            strict_bound,
            longer_than_composed,
            ..
        } = refutation.primary_counterexample
        else {
            panic!("expected a side solution");
        };
        assert_eq!(ply, 1);
        assert_eq!(witness_line, Some(vec![alt_move]));
        assert_eq!(strict_bound, Some(1));
        assert_eq!(longer_than_composed, Some(false));
        assert!(is_mated(&board.apply(alt_move)));
    }

    #[test]
    fn controlled_variation_classifier_detects_hencho_and_respects_ruleset_policy() {
        let board = Board::from_sfen("9/9/3plpn2/3lk4/3n1nP2/9/4PN3/9/9 b LGp 1").unwrap();
        let short_line: Vec<Move> = "L*5f 5d4d G*3d"
            .split_whitespace()
            .map(|s| Move::from_usi(s).unwrap())
            .collect();

        let defect_rules = ConventionRuleset {
            id: "test-hencho-defect",
            version: "0.1.0",
            same_length_surplus_hand: SameLengthSurplusPolicy::Defect,
            variable_length_defence: VariableLengthPolicy::Defect,
            author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
        };
        let allowed_rules = ConventionRuleset {
            variable_length_defence: VariableLengthPolicy::AllowedNote,
            ..defect_rules
        };

        let mut ctl_defect = Control::new(None, None, Some(500_000));
        let mut replay1 = 0u64;
        let (_vc_def, early_def) = classify_variations_controlled(
            &board,
            &short_line,
            CountingModel::BasicAllLegal,
            &defect_rules,
            &mut ctl_defect,
            None,
            200_000,
            100_000,
            &mut replay1,
            true,
        );
        let branch = early_def.expect("Hencho must trigger early defect under Defect policy");
        assert!(
            matches!(branch.kind, DefenderBranchKind::Hencho { .. }),
            "{branch:?}"
        );
        assert!(matches!(
            branch_to_counterexample(branch),
            CompletenessCounterexample::VariableLengthDefence { .. }
        ));

        let mut ctl_allow = Control::new(None, None, Some(500_000));
        let mut replay2 = 0u64;
        let (vc_allow, early_allow) = classify_variations_controlled(
            &board,
            &short_line,
            CountingModel::BasicAllLegal,
            &allowed_rules,
            &mut ctl_allow,
            None,
            200_000,
            100_000,
            &mut replay2,
            true,
        );
        assert!(
            early_allow.is_none(),
            "Hencho must NOT be treated as a defect under AllowedNote policy"
        );
        assert!(!vc_allow.hencho_branches().is_empty());
    }
}
