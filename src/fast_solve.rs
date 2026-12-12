//! Fast solving under an explicit completeness assumption (Issue #221 Entry 1).
//!
//! This entry point assumes the caller provides a valid, complete tsume
//! position (unique main line, no defects) and focuses solely on finding and
//! certifying the forced-mate line and length as fast as possible.
//!
//! All completeness-verification-only searches (`refine_nr_line`,
//! `verify_sakui`, `analyze_line`, `classify_variations`, unbounded alternative
//! disproof) are omitted (`verification_nodes == 0`). Mate proof, independent
//! covering `ProofDag` replay, shortest-mate confirmation, and PV extraction
//! are preserved so the returned main line is sound and separated from
//! composition verification.

use crate::board::{Board, Move};
use crate::check::MateStatus;
use crate::control::{Control, StopReason};
use crate::convention::{CertificateRef, ConventionRuleset, LengthBreakdown};
use crate::dfpn::{DfpnResult, DfpnSolver};
use crate::movegen::is_mated;
use crate::proof::verify_proof_dag_covering;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Explicit assumption recorded on every [`FastSolveResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolveAssumption {
    /// The caller assumes the input composition is complete; this entry point
    /// does not verify uniqueness, variations, or composition defects.
    CompletenessAssumed,
}

impl SolveAssumption {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CompletenessAssumed => "completeness_assumed",
        }
    }
}

/// Stage at which [`solve_fast_with_config`] stopped when returning `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastSolveStage {
    MateSearch,
    ProofVerification,
    ShortestRefinement,
    MudaaiFiltering,
}

impl FastSolveStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MateSearch => "mate_search",
            Self::ProofVerification => "proof_verification",
            Self::ShortestRefinement => "shortest_refinement",
            Self::MudaaiFiltering => "mudaai_filtering",
        }
    }
}

/// Resource limits and cancellation configuration for [`solve_fast_with_config`].
#[derive(Debug, Clone)]
pub struct FastSolveConfig {
    /// Per-stage work limit. The solver and independent proof replay each
    /// receive this limit separately; their work is not cumulatively budgeted.
    pub visit_budget: u64,
    pub time_limit: Option<Duration>,
    pub stop: Option<Arc<AtomicBool>>,
}

impl FastSolveConfig {
    pub fn new(visit_budget: u64) -> Self {
        Self {
            visit_budget,
            time_limit: None,
            stop: None,
        }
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

/// Work counters from the fast entry point.
///
/// `verification_nodes` counts nodes of composition-completeness checking
/// searches (such as uniqueness or defect searches), not proof replay or
/// shortest-mate confirmation. It is always zero for this entry point.
/// `proof_search_*` are the counters reported by the full solver; they are
/// not a sum of the other fields. `shortest_search_*` expose the bounded
/// shortest-search counters when the solver provides them. `None` means no
/// counters were available, not necessarily that no refinement was done.
/// `proof_replay_nodes` counts control steps in the additional independent
/// DAG replay. These counters describe different work and must not be summed
/// as if they were disjoint totals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FastSolveStats {
    pub elapsed_us: u64,
    pub proof_search_visits: u64,
    pub proof_search_nodes: usize,
    pub shortest_search_visits: Option<u64>,
    pub shortest_search_nodes: Option<usize>,
    pub proof_replay_nodes: u64,
    pub verification_nodes: u64,
}

/// Details when [`solve_fast_with_config`] could not establish a complete
/// shortest main-line mate within the configured limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastSolveUnknown {
    pub stop_reason: Option<StopReason>,
    pub stopped_stage: FastSolveStage,
    pub mate_status: MateStatus,
    pub partial_proven_bound_strict: Option<usize>,
    pub partial_pv: Option<Vec<Move>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
// Keep the evidence directly accessible without a heap allocation for every mate.
#[allow(clippy::large_enum_variant)]
pub enum FastSolveOutcome {
    Mate {
        pv: Vec<Move>,
        /// The full solver's minimality flag (always `true` for `Mate`;
        /// unconfirmed shortest results surface as `Unknown`).
        pv_minimal: bool,
        /// Proven strict upper bound, which can differ from the cleaned PV length.
        proven_bound_strict: usize,
        certificate_ref: CertificateRef,
        lengths: LengthBreakdown,
        author_intent_asserted: bool,
    },
    NoMate,
    /// The search, independent proof replay, or shortest-mate confirmation
    /// did not establish a complete main-line verdict.
    Unknown(FastSolveUnknown),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastSolveResult {
    pub assumption: SolveAssumption,
    pub outcome: FastSolveOutcome,
    pub stats: FastSolveStats,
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

/// Solve with the existing full solver, assuming completeness and skipping all
/// composition-verification searches.
pub fn solve_assuming_complete(board: &Board, visit_budget: u64) -> FastSolveResult {
    solve_fast(board, visit_budget)
}

/// Solve with explicit limits while assuming completeness.
pub fn solve_assuming_complete_with_config(
    board: &Board,
    config: &FastSolveConfig,
) -> FastSolveResult {
    solve_fast_with_config(board, config)
}

/// Short alias for [`solve_assuming_complete`].
pub fn solve_fast(board: &Board, visit_budget: u64) -> FastSolveResult {
    solve_fast_with_config(board, &FastSolveConfig::new(visit_budget))
}

/// Solve with explicit [`FastSolveConfig`], assuming completeness and skipping
/// all composition-verification searches.
pub fn solve_fast_with_config(board: &Board, config: &FastSolveConfig) -> FastSolveResult {
    let t_start = Instant::now();
    let deadline = config.time_limit.map(|d| t_start + d);
    let mut stats = FastSolveStats::default();

    if let Some(flag) = config.stop.as_ref() {
        if flag.load(Ordering::Relaxed) {
            stats.elapsed_us = t_start.elapsed().as_micros() as u64;
            return FastSolveResult {
                assumption: SolveAssumption::CompletenessAssumed,
                outcome: FastSolveOutcome::Unknown(FastSolveUnknown {
                    stop_reason: Some(StopReason::Cancelled),
                    stopped_stage: FastSolveStage::MateSearch,
                    mate_status: MateStatus::Unknown,
                    partial_proven_bound_strict: None,
                    partial_pv: None,
                }),
                stats,
            };
        }
    }
    if let Some(dl) = deadline {
        if Instant::now() >= dl {
            stats.elapsed_us = t_start.elapsed().as_micros() as u64;
            return FastSolveResult {
                assumption: SolveAssumption::CompletenessAssumed,
                outcome: FastSolveOutcome::Unknown(FastSolveUnknown {
                    stop_reason: Some(StopReason::Deadline),
                    stopped_stage: FastSolveStage::MateSearch,
                    mate_status: MateStatus::Unknown,
                    partial_proven_bound_strict: None,
                    partial_pv: None,
                }),
                stats,
            };
        }
    }
    if config.visit_budget == 0 {
        stats.elapsed_us = t_start.elapsed().as_micros() as u64;
        return FastSolveResult {
            assumption: SolveAssumption::CompletenessAssumed,
            outcome: FastSolveOutcome::Unknown(FastSolveUnknown {
                stop_reason: Some(StopReason::NodeBudget),
                stopped_stage: FastSolveStage::MateSearch,
                mate_status: MateStatus::Unknown,
                partial_proven_bound_strict: None,
                partial_pv: None,
            }),
            stats,
        };
    }

    let mut solver = Box::new(DfpnSolver::new(config.visit_budget));
    solver.set_cancellation(config.stop.clone(), deadline);
    let result = solver.solve(board);
    if let Some(shortest) = solver.last_shortest_stats() {
        stats.shortest_search_visits = Some(shortest.bounded_visits);
        stats.shortest_search_nodes = Some(shortest.bounded_nodes);
    }

    let outcome = match result {
        DfpnResult::Mate {
            pv,
            visits,
            nodes,
            pv_minimal,
        } => {
            stats.proof_search_visits = visits;
            stats.proof_search_nodes = nodes;
            let Some(dag) = solver.last_covering_proof_dag() else {
                stats.elapsed_us = t_start.elapsed().as_micros() as u64;
                return FastSolveResult {
                    assumption: SolveAssumption::CompletenessAssumed,
                    outcome: FastSolveOutcome::Unknown(FastSolveUnknown {
                        stop_reason: infer_stop_reason(&config.stop, deadline, None),
                        stopped_stage: FastSolveStage::ProofVerification,
                        mate_status: MateStatus::Unknown,
                        partial_proven_bound_strict: None,
                        partial_pv: None,
                    }),
                    stats,
                };
            };
            let mut replay_ctl =
                Control::new(config.stop.as_deref(), deadline, Some(config.visit_budget));
            let replay = verify_proof_dag_covering(board, dag, board.turn, &mut replay_ctl);
            stats.proof_replay_nodes = replay_ctl.nodes_used();
            let vp = match replay {
                Ok(Some(vp)) => vp,
                _ => {
                    stats.elapsed_us = t_start.elapsed().as_micros() as u64;
                    return FastSolveResult {
                        assumption: SolveAssumption::CompletenessAssumed,
                        outcome: FastSolveOutcome::Unknown(FastSolveUnknown {
                            stop_reason: replay_ctl
                                .stop_reason()
                                .or_else(|| infer_stop_reason(&config.stop, deadline, None)),
                            stopped_stage: FastSolveStage::ProofVerification,
                            mate_status: MateStatus::Unknown,
                            partial_proven_bound_strict: None,
                            partial_pv: None,
                        }),
                        stats,
                    };
                }
            };
            let proven_bound_strict = solver
                .last_proven_upper_bound()
                .unwrap_or(vp.upper_bound)
                .min(vp.upper_bound);
            if !pv_minimal {
                FastSolveOutcome::Unknown(FastSolveUnknown {
                    stop_reason: infer_stop_reason(
                        &config.stop,
                        deadline,
                        Some(StopReason::NodeBudget),
                    ),
                    stopped_stage: FastSolveStage::ShortestRefinement,
                    mate_status: MateStatus::ProvenMate,
                    partial_proven_bound_strict: Some(proven_bound_strict),
                    partial_pv: Some(pv),
                })
            } else {
                let cert_ref = CertificateRef::covering_proof_dag(dag.len());
                let lengths = LengthBreakdown::from_derived(
                    proven_bound_strict,
                    pv.len(),
                    !is_mated(board),
                    cert_ref,
                    &ConventionRuleset::DEFAULT,
                );
                FastSolveOutcome::Mate {
                    pv,
                    pv_minimal: true,
                    proven_bound_strict,
                    certificate_ref: cert_ref,
                    lengths,
                    author_intent_asserted: false,
                }
            }
        }
        DfpnResult::NoMate { visits, nodes } => {
            stats.proof_search_visits = visits;
            stats.proof_search_nodes = nodes;
            if solver.nomate_disproof_touches_history() {
                FastSolveOutcome::Unknown(FastSolveUnknown {
                    stop_reason: None,
                    stopped_stage: FastSolveStage::MateSearch,
                    mate_status: MateStatus::Unknown,
                    partial_proven_bound_strict: None,
                    partial_pv: None,
                })
            } else {
                FastSolveOutcome::NoMate
            }
        }
        DfpnResult::Unknown { visits, nodes } => {
            stats.proof_search_visits = visits;
            stats.proof_search_nodes = nodes;
            FastSolveOutcome::Unknown(FastSolveUnknown {
                stop_reason: infer_stop_reason(
                    &config.stop,
                    deadline,
                    Some(StopReason::NodeBudget),
                ),
                stopped_stage: FastSolveStage::MateSearch,
                mate_status: MateStatus::Unknown,
                partial_proven_bound_strict: None,
                partial_pv: None,
            })
        }
    };
    stats.elapsed_us = t_start.elapsed().as_micros() as u64;
    FastSolveResult {
        assumption: SolveAssumption::CompletenessAssumed,
        outcome,
        stats,
    }
}
