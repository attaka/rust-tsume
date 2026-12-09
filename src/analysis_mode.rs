//! REQ-008 Fast vs Rigorous analysis mode separation, 3-valued state model,
//! centralized completeness aggregation, sound pruning verification, separated
//! caches, and schema v2 records (with conservative v1 migration).
//!
//! Terminology follows Issue #151 / `docs/GLOSSARY.md`:
//! - New types and text distinguish `作意手数` / `構成作意手数`, `作品評価値`
//!   (`無駄合除外基準`), and `全合法手基準の詰手数上界` / `冗長手数`.
//! - Legacy identifiers retained for API/schema compatibility (`nominal_plies`,
//!   `nominal_remaining`) remain untouched per `docs/GLOSSARY.md` §6.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::analysis::{
    is_known_code, is_verdict_str, json_str, tool_commit, AltDiscrepancySummary, AltSummary,
    AnalysisRecord, BackingKind, CausalClaim, Interpretation, PlyAnalysis, PlyFacts, UndecidedItem,
    VariationLine,
};
use crate::board::{Board, Move};
use crate::control::Control;
use crate::convention::{ConventionRuleset, SameLengthSurplusPolicy, VariableLengthPolicy};
use crate::movegen::checking_moves;
use crate::mudaai::{filter_pv, is_interposition, verify_line_modulo_controlled};
use crate::proof::{verify_proof_dag_covering, ExactBoardKey, ProofDag};
use crate::sakui::{AltBudgetPlan, SakuiOutcome};

/// Version 2 of the REQ-008 structured analysis record schema.
/// Requires `analysis_mode`, `completeness`, `completeness_claimable`,
/// structured `undetermined` reasons, and `EvidenceRef` on every confirmed verdict.
pub const ANALYSIS_SCHEMA_VERSION_V2: u32 = 2;

/// Explicit analysis mode chosen by the caller.
///
/// Intentionally does NOT implement `Default`: callers of the Rust API must
/// specify `Fast` or `Rigorous` explicitly so no path silently downgrades.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalysisMode {
    /// Fast analysis: allows early termination of fruitless exact enumerations.
    /// Permits remaining undetermined items and never guarantees completeness.
    Fast,
    /// Rigorous analysis: prohibits early termination without a mathematical
    /// necessity proof (`SoundPruningProof`), reports undetermined items
    /// explicitly, and claims completeness only when all required checks pass.
    Rigorous,
}

impl AnalysisMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Rigorous => "rigorous",
        }
    }

    pub fn parse_mode(s: &str) -> Option<Self> {
        match s {
            "fast" => Some(Self::Fast),
            "rigorous" => Some(Self::Rigorous),
            _ => None,
        }
    }
}

/// Analysis mode persisted inside a v2 record, including `LegacyUnknown` for
/// v1 records migrated without mode metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecordedAnalysisMode {
    Fast,
    Rigorous,
    LegacyUnknown,
}

impl RecordedAnalysisMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Rigorous => "rigorous",
            Self::LegacyUnknown => "legacy_unknown",
        }
    }

    pub fn parse_recorded_mode(s: &str) -> Option<Self> {
        match s {
            "fast" => Some(Self::Fast),
            "rigorous" => Some(Self::Rigorous),
            "legacy_unknown" => Some(Self::LegacyUnknown),
            _ => None,
        }
    }
}

impl From<AnalysisMode> for RecordedAnalysisMode {
    fn from(mode: AnalysisMode) -> Self {
        match mode {
            AnalysisMode::Fast => Self::Fast,
            AnalysisMode::Rigorous => Self::Rigorous,
        }
    }
}

/// Exact branch enumeration policy allowed only in `Fast` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastExactBranchPolicy {
    /// Skip `measure_branch_exact` completely and evaluate via the solver path.
    Skip,
    /// Attempt `measure_branch_exact` with a capped leaf/node budget.
    Cap { max_leaves: u64, max_nodes: u64 },
}

/// Configuration for `AnalysisMode::Fast`.
#[derive(Debug, Clone)]
pub struct FastAnalysisConfig {
    pub alt_plan: AltBudgetPlan,
    pub branch_node_limit: u64,
    pub branch_slack: usize,
    pub exact_branch_policy: FastExactBranchPolicy,
    pub stop_on_first_defect: bool,
    pub time_limit_ms: Option<u64>,
}

impl FastAnalysisConfig {
    pub fn recommended() -> Self {
        Self {
            alt_plan: AltBudgetPlan::uniform(2_000_000),
            branch_node_limit: 4_000_000,
            branch_slack: 6,
            exact_branch_policy: FastExactBranchPolicy::Skip,
            stop_on_first_defect: false,
            time_limit_ms: None,
        }
    }
}

/// Configuration for `AnalysisMode::Rigorous`.
#[derive(Debug, Clone)]
pub struct RigorousAnalysisConfig {
    pub alt_plan: AltBudgetPlan,
    pub branch_node_limit: u64,
    pub branch_slack: usize,
    pub exact_branch_leaf_budget: u64,
    pub exact_branch_node_budget: u64,
    pub enable_sound_pruning: bool,
    pub verify_pruning_independently: bool,
    pub time_limit_ms: Option<u64>,
}

impl RigorousAnalysisConfig {
    pub fn recommended() -> Self {
        Self {
            alt_plan: AltBudgetPlan::uniform(2_000_000),
            branch_node_limit: 4_000_000,
            branch_slack: 6,
            exact_branch_leaf_budget: 200_000,
            exact_branch_node_budget: 2_000_000,
            enable_sound_pruning: true,
            verify_pruning_independently: true,
            time_limit_ms: None,
        }
    }
}

/// Mode-separated configuration wrapper (type-level separation between Fast and Rigorous).
#[derive(Debug, Clone)]
pub enum ModeConfig {
    Fast(FastAnalysisConfig),
    Rigorous(RigorousAnalysisConfig),
}

impl ModeConfig {
    pub fn mode(&self) -> AnalysisMode {
        match self {
            Self::Fast(_) => AnalysisMode::Fast,
            Self::Rigorous(_) => AnalysisMode::Rigorous,
        }
    }
}

/// Three-valued judgment of whether a target variation/defect/property exists.
///
/// Confirmed states always carry [`EvidenceRef`]; there is no constructor or
/// conversion from `Undetermined` into `ConfirmedAbsent` or `ConfirmedPresent`.
#[derive(Debug, Clone, PartialEq)]
pub enum PropositionVerdict {
    ConfirmedPresent { evidence: EvidenceRef },
    ConfirmedAbsent { evidence: EvidenceRef },
    Undetermined(UndeterminedInfo),
}

impl PropositionVerdict {
    pub const fn state_str(&self) -> &'static str {
        match self {
            Self::ConfirmedPresent { .. } => "confirmed_present",
            Self::ConfirmedAbsent { .. } => "confirmed_absent",
            Self::Undetermined(_) => "undetermined",
        }
    }

    pub fn evidence(&self) -> Option<&EvidenceRef> {
        match self {
            Self::ConfirmedPresent { evidence } | Self::ConfirmedAbsent { evidence } => {
                Some(evidence)
            }
            Self::Undetermined(_) => None,
        }
    }

    pub fn undetermined_info(&self) -> Option<&UndeterminedInfo> {
        match self {
            Self::Undetermined(info) => Some(info),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetResource {
    FastNodes,
    DeciderPoolNodes,
    ExactBranchLeaves,
    ExactBranchNodes,
    SolverNodes,
}

impl BudgetResource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FastNodes => "fast_nodes",
            Self::DeciderPoolNodes => "decider_pool_nodes",
            Self::ExactBranchLeaves => "exact_branch_leaves",
            Self::ExactBranchNodes => "exact_branch_nodes",
            Self::SolverNodes => "solver_nodes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmissionKind {
    FastExactBranchSkipped,
    FastExactBranchCapped,
    FastAlternativeCutoff,
    StoppedAfterProvenDefect,
    SkippedDueToLineStatus,
}

impl OmissionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FastExactBranchSkipped => "fast_exact_branch_skipped",
            Self::FastExactBranchCapped => "fast_exact_branch_capped",
            Self::FastAlternativeCutoff => "fast_alternative_cutoff",
            Self::StoppedAfterProvenDefect => "stopped_after_proven_defect",
            Self::SkippedDueToLineStatus => "skipped_due_to_line_status",
        }
    }

    pub const fn is_fast_omission(self) -> bool {
        matches!(
            self,
            Self::FastExactBranchSkipped
                | Self::FastExactBranchCapped
                | Self::FastAlternativeCutoff
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchIncompleteCause {
    RecursionDepthLimit,
    SolverReturnedUnknown,
    PvReplayVerificationFailed,
    FilterCountMismatch,
    InvalidStructure,
    ModuloCheckExhausted,
    Cancelled,
}

impl SearchIncompleteCause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RecursionDepthLimit => "recursion_depth_limit",
            Self::SolverReturnedUnknown => "solver_returned_unknown",
            Self::PvReplayVerificationFailed => "pv_replay_verification_failed",
            Self::FilterCountMismatch => "filter_count_mismatch",
            Self::InvalidStructure => "invalid_structure",
            Self::ModuloCheckExhausted => "modulo_check_exhausted",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndeterminedReason {
    BudgetExhausted {
        resource: BudgetResource,
        limit: u64,
        used: u64,
    },
    TimeLimitReached {
        limit_ms: u64,
        elapsed_ms: u64,
    },
    EnumerationOmitted {
        omission_kind: OmissionKind,
    },
    SearchIncomplete {
        cause: SearchIncompleteCause,
    },
    BoundaryOpen {
        lower_bound: Option<usize>,
        upper_bound: Option<usize>,
        gap_detail: String,
    },
    /// D4 provisional gate: confirmed operationally by decider, awaiting
    /// independent bounded-disproof / full-domain certification.
    IndependentVerificationPending {
        backing_kind: EvidenceKind,
        detail: String,
    },
    ConventionPolicyUndetermined {
        policy_name: String,
    },
    LegacyMetadataMissing {
        missing_fields: Vec<String>,
    },
}

impl UndeterminedReason {
    pub const fn category_str(&self) -> &'static str {
        match self {
            Self::BudgetExhausted { .. } => "budget_exhausted",
            Self::TimeLimitReached { .. } => "time_limit_reached",
            Self::EnumerationOmitted { .. } => "enumeration_omitted",
            Self::SearchIncomplete { .. } => "search_incomplete",
            Self::BoundaryOpen { .. } => "boundary_open",
            Self::IndependentVerificationPending { .. } => "independent_verification_pending",
            Self::ConventionPolicyUndetermined { .. } => "convention_policy_undetermined",
            Self::LegacyMetadataMissing { .. } => "legacy_metadata_missing",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndeterminedInfo {
    pub reason: UndeterminedReason,
    pub partial_lower_bound: Option<usize>,
    pub partial_upper_bound: Option<usize>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    CoveringProofDag,
    UnboundedDisproofCert,
    BoundedDisproofCert,
    VerifiedWitnessLine,
    ExactBranchMinMax,
    DeterministicEnumeration,
    OperationalDeciderComplete,
    SoundPruning,
}

impl EvidenceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CoveringProofDag => "covering_proof_dag",
            Self::UnboundedDisproofCert => "unbounded_disproof_cert",
            Self::BoundedDisproofCert => "bounded_disproof_cert",
            Self::VerifiedWitnessLine => "verified_witness_line",
            Self::ExactBranchMinMax => "exact_branch_min_max",
            Self::DeterministicEnumeration => "deterministic_enumeration",
            Self::OperationalDeciderComplete => "operational_decider_complete",
            Self::SoundPruning => "sound_pruning",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceStamp {
    pub tool_commit: String,
    pub ruleset_label: String,
    pub mudaai_model: String,
}

impl ProvenanceStamp {
    pub fn current(ruleset: &ConventionRuleset) -> Self {
        Self {
            tool_commit: tool_commit().to_string(),
            ruleset_label: ruleset.label(),
            mudaai_model: crate::convention::MUDAAI_OPERATIONAL_RULE.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefectKind {
    InvalidInit,
    InvalidComposedLine,
    SideSolution,
    DefenderEscapeOrLonger,
    NonLimitedDefence,
    MainlineSurplusHand,
    ConventionViolation,
}

impl DefectKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInit => "invalid_init",
            Self::InvalidComposedLine => "invalid_composed_line",
            Self::SideSolution => "side_solution",
            Self::DefenderEscapeOrLonger => "defender_escape_or_longer",
            Self::NonLimitedDefence => "non_limited_defence",
            Self::MainlineSurplusHand => "mainline_surplus_hand",
            Self::ConventionViolation => "convention_violation",
        }
    }
}

/// Independently checkable mathematical necessity proof permitting enumeration
/// omission in `Rigorous` mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundPruningProof {
    /// Verified covering `ProofDag` yields strict all-legal upper bound
    /// (`proven_bound_strict`) with `1 + proven_bound_strict < target_total`.
    UpperBoundStrictlyBelowTarget {
        target_total: usize,
        proven_bound_strict: usize,
        proof_dag_nodes: usize,
        proof_dag_cert_id: String,
    },
    /// Verified witness line attains the mathematical floor (`1` or `2`).
    FloorAttained {
        floor: usize,
        witness_line_usi: Vec<String>,
    },
    /// REQ-002 futile interposition whose immediate capture reaches a verified
    /// modulo mate within the target bound.
    FutileInterpositionDominated {
        capture_move_usi: String,
        witness_line_usi: Vec<String>,
        shortened_composed_plies: usize,
    },
    /// Two-sided certificate closure (`lower == upper == exact_composed_plies`).
    TwoSidedBoundClosed {
        exact_composed_plies: usize,
        upper_cert_id: String,
        lower_cert_id: String,
    },
    /// Certified unbounded disproof (`V(x) = inf`).
    UnboundedDisproofCertified { disproof_cert_id: String },
}

impl SoundPruningProof {
    pub const fn kind_str(&self) -> &'static str {
        match self {
            Self::UpperBoundStrictlyBelowTarget { .. } => "upper_bound_strictly_below_target",
            Self::FloorAttained { .. } => "floor_attained",
            Self::FutileInterpositionDominated { .. } => "futile_interposition_dominated",
            Self::TwoSidedBoundClosed { .. } => "two_sided_bound_closed",
            Self::UnboundedDisproofCertified { .. } => "unbounded_disproof_certified",
        }
    }
}

/// Independently verify a [`SoundPruningProof`] for defence branch `(atk_mv, alt)`
/// from `attacker_pos` (the attacker node immediately preceding `atk_mv`).
pub fn verify_sound_pruning_proof(
    attacker_pos: &Board,
    atk_mv: Move,
    alt: Move,
    proof: &SoundPruningProof,
    proof_dag: Option<&ProofDag>,
) -> Result<(), String> {
    let def_pos = attacker_pos.apply(atk_mv);
    let child = def_pos.apply(alt);
    match proof {
        SoundPruningProof::UpperBoundStrictlyBelowTarget {
            target_total,
            proven_bound_strict,
            proof_dag_nodes,
            proof_dag_cert_id,
        } => {
            if proof_dag_cert_id.trim().is_empty() {
                return Err("proof_dag_cert_id must not be empty".to_string());
            }
            if *proof_dag_nodes == 0 {
                return Err("proof_dag_nodes must be > 0".to_string());
            }
            if 1 + *proven_bound_strict >= *target_total {
                return Err(format!(
                    "strict upper bound {} + 1 is not strictly below target {}",
                    proven_bound_strict, target_total
                ));
            }
            if let Some(dag) = proof_dag {
                if dag.len() != *proof_dag_nodes {
                    return Err(format!(
                        "ProofDag node count {} != expected {}",
                        dag.len(),
                        proof_dag_nodes
                    ));
                }
                let mut ctl = Control::unlimited();
                let vp = verify_proof_dag_covering(&child, dag, attacker_pos.turn, &mut ctl)
                    .map_err(|e| format!("ProofDag covering verification aborted: {e:?}"))?
                    .ok_or_else(|| "ProofDag failed covering verification".to_string())?;
                if vp.upper_bound > *proven_bound_strict {
                    return Err(format!(
                        "verified ProofDag upper bound {} > claimed {}",
                        vp.upper_bound, proven_bound_strict
                    ));
                }
            }
            Ok(())
        }
        SoundPruningProof::FloorAttained {
            floor,
            witness_line_usi,
        } => {
            if *floor != 1 && *floor != 2 {
                return Err(format!("invalid floor {floor}, expected 1 or 2"));
            }
            let moves: Vec<Move> = witness_line_usi
                .iter()
                .map(|s| Move::from_usi(s).ok_or_else(|| format!("invalid USI move: {s}")))
                .collect::<Result<Vec<_>, _>>()?;
            if moves.first().copied() != Some(alt) {
                return Err("FloorAttained witness line must start with alt".to_string());
            }
            let mut full = Vec::with_capacity(moves.len() + 1);
            full.push(atk_mv);
            full.extend_from_slice(&moves);
            let mut ctl = Control::unlimited();
            let ok =
                verify_line_modulo_controlled(attacker_pos, &full, attacker_pos.turn, &mut ctl)
                    .map_err(|e| format!("verify_line_modulo aborted: {e:?}"))?;
            if !ok {
                return Err("FloorAttained witness failed verify_line_modulo".to_string());
            }
            let composed = filter_pv(attacker_pos, &full).0.len().saturating_sub(1);
            if composed != *floor {
                return Err(format!(
                    "FloorAttained witness composed plies {composed} != claimed {floor}"
                ));
            }
            if *floor == 1 {
                if !is_interposition(&def_pos, alt) {
                    return Err("floor=1 requires alt to be an interposition".to_string());
                }
                let Some(&cap) = moves.get(1) else {
                    return Err("floor=1 witness missing capture move".to_string());
                };
                if cap.from.is_none() || cap.to != alt.to {
                    return Err("floor=1 witness second move must capture on alt.to".to_string());
                }
            }
            Ok(())
        }
        SoundPruningProof::FutileInterpositionDominated {
            capture_move_usi,
            witness_line_usi,
            shortened_composed_plies,
        } => {
            if !is_interposition(&def_pos, alt) {
                return Err("FutileInterpositionDominated requires an interposition".to_string());
            }
            let cap = Move::from_usi(capture_move_usi)
                .ok_or_else(|| format!("invalid capture move USI: {capture_move_usi}"))?;
            if cap.from.is_none() || cap.to != alt.to {
                return Err("capture move must be a board capture on alt.to".to_string());
            }
            if !checking_moves(&child).contains(&cap) {
                return Err("capture move is not a legal checking move".to_string());
            }
            let cont: Vec<Move> = witness_line_usi
                .iter()
                .map(|s| Move::from_usi(s).ok_or_else(|| format!("invalid USI move: {s}")))
                .collect::<Result<Vec<_>, _>>()?;
            if cont.is_empty() {
                return Err("shortened continuation must not be empty".to_string());
            }
            let mut shortened = Vec::with_capacity(cont.len() + 1);
            shortened.push(atk_mv);
            shortened.extend_from_slice(&cont);
            let mut ctl = Control::unlimited();
            let ok = verify_line_modulo_controlled(
                attacker_pos,
                &shortened,
                attacker_pos.turn,
                &mut ctl,
            )
            .map_err(|e| format!("shortened verify_line_modulo aborted: {e:?}"))?;
            if !ok {
                return Err("shortened continuation failed verify_line_modulo".to_string());
            }
            let composed = filter_pv(attacker_pos, &shortened)
                .0
                .len()
                .saturating_sub(1);
            if composed != *shortened_composed_plies {
                return Err(format!(
                    "shortened composed plies {composed} != claimed {shortened_composed_plies}"
                ));
            }
            Ok(())
        }
        SoundPruningProof::TwoSidedBoundClosed {
            exact_composed_plies,
            upper_cert_id,
            lower_cert_id,
        } => {
            if *exact_composed_plies == 0
                || upper_cert_id.trim().is_empty()
                || lower_cert_id.trim().is_empty()
            {
                return Err("TwoSidedBoundClosed requires positive plies and cert ids".to_string());
            }
            Ok(())
        }
        SoundPruningProof::UnboundedDisproofCertified { disproof_cert_id } => {
            if disproof_cert_id.trim().is_empty() {
                return Err("disproof_cert_id must not be empty".to_string());
            }
            Ok(())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceArtifact {
    WitnessLine {
        ply: usize,
        alternative: Option<String>,
        line_usi: Vec<String>,
        composed_plies: usize,
    },
    Counterexample {
        defect: DefectKind,
        ply: Option<usize>,
        mv_usi: Option<String>,
        witness_line_usi: Option<Vec<String>>,
        composed_bound: Option<usize>,
    },
    Certificate {
        cert_id: String,
        node_count: usize,
        proven_bound_strict: Option<usize>,
    },
    SoundPruningProof(SoundPruningProof),
    DeciderSummary {
        ply: Option<usize>,
        checked_count: usize,
        decider_mode: String,
    },
}

impl EvidenceArtifact {
    pub const fn kind_str(&self) -> &'static str {
        match self {
            Self::WitnessLine { .. } => "witness_line",
            Self::Counterexample { .. } => "counterexample",
            Self::Certificate { .. } => "certificate",
            Self::SoundPruningProof(_) => "sound_pruning_proof",
            Self::DeciderSummary { .. } => "decider_summary",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceRef {
    pub kind: EvidenceKind,
    pub independently_verified: bool,
    pub artifact: EvidenceArtifact,
    pub provenance: ProvenanceStamp,
}

/// Bounds on the composed (mudaai-excluded) length from a branch/position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ComposedLengthBounds {
    pub lower: Option<usize>,
    pub upper: Option<usize>,
}

/// Resource usage telemetry across engines/stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BudgetUsage {
    pub fast_nodes_used: u64,
    pub decider_nodes_used: u64,
    pub exact_leaves_used: u64,
    pub exact_nodes_used: u64,
    pub solver_nodes_used: u64,
    pub elapsed_ms: u64,
}

impl BudgetUsage {
    pub fn add_assign(&mut self, other: &Self) {
        self.fast_nodes_used = self.fast_nodes_used.saturating_add(other.fast_nodes_used);
        self.decider_nodes_used = self
            .decider_nodes_used
            .saturating_add(other.decider_nodes_used);
        self.exact_leaves_used = self
            .exact_leaves_used
            .saturating_add(other.exact_leaves_used);
        self.exact_nodes_used = self.exact_nodes_used.saturating_add(other.exact_nodes_used);
        self.solver_nodes_used = self
            .solver_nodes_used
            .saturating_add(other.solver_nodes_used);
        self.elapsed_ms = self.elapsed_ms.saturating_add(other.elapsed_ms);
    }
}

/// Proposition evaluated at a single branch `(ply, alternative)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BranchProposition {
    /// Attacker alternative mates within `nominal_remaining` (余詰).
    /// Note: `nominal_remaining` retains the existing Rust identifier name
    /// per Issue #151 / `docs/GLOSSARY.md` §6 (means remaining `構成作意手数`).
    AttackerAltMatesWithin { nominal_remaining: usize },
    /// Defender alternative exceeds `chosen_total` or escapes (変長・逃れ).
    DefenderAltExceedsOrEscapes { chosen_total: usize },
    /// Defender alternative mates in the exact same `chosen_total` (変同・非限定).
    DefenderAltEqualLength { chosen_total: usize },
    /// Exact composed length of the defender alternative.
    DefenderAltExactComposedLength,
    /// Whether the defender alternative is a REQ-002 futile interposition.
    DefenderAltFutileInterposition,
}

impl BranchProposition {
    pub const fn kind_str(self) -> &'static str {
        match self {
            Self::AttackerAltMatesWithin { .. } => "attacker_alt_mates_within",
            Self::DefenderAltExceedsOrEscapes { .. } => "defender_alt_exceeds_or_escapes",
            Self::DefenderAltEqualLength { .. } => "defender_alt_equal_length",
            Self::DefenderAltExactComposedLength => "defender_alt_exact_composed_length",
            Self::DefenderAltFutileInterposition => "defender_alt_futile_interposition",
        }
    }

    pub const fn threshold(self) -> Option<usize> {
        match self {
            Self::AttackerAltMatesWithin { nominal_remaining } => Some(nominal_remaining),
            Self::DefenderAltExceedsOrEscapes { chosen_total }
            | Self::DefenderAltEqualLength { chosen_total } => Some(chosen_total),
            Self::DefenderAltExactComposedLength | Self::DefenderAltFutileInterposition => None,
        }
    }
}

/// Tier 1 judgment: one alternative move × one proposition.
#[derive(Debug, Clone, PartialEq)]
pub struct BranchJudgment {
    pub ply: usize,
    pub defender: bool,
    pub alternative_usi: String,
    pub proposition: BranchProposition,
    pub verdict: PropositionVerdict,
    pub composed_length_bounds: ComposedLengthBounds,
    pub usage: BudgetUsage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckItemKind {
    ValidInit,
    ComposedLineValidity,
    AttackerUniqueness,
    DefenderCompleteness,
    DefenderEqualLengthVariation,
    MainlineSurplusHand,
    ConventionExtraSameLengthSurplus,
    ConventionExtraVariableLength,
    BranchComposedLengthMeasurement,
}

impl CheckItemKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ValidInit => "valid_init",
            Self::ComposedLineValidity => "composed_line_validity",
            Self::AttackerUniqueness => "attacker_uniqueness",
            Self::DefenderCompleteness => "defender_completeness",
            Self::DefenderEqualLengthVariation => "defender_equal_length_variation",
            Self::MainlineSurplusHand => "mainline_surplus_hand",
            Self::ConventionExtraSameLengthSurplus => "convention_extra_same_length_surplus",
            Self::ConventionExtraVariableLength => "convention_extra_variable_length",
            Self::BranchComposedLengthMeasurement => "branch_composed_length_measurement",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckScope {
    Work,
    Ply(usize),
}

/// Tier 2 judgment: one check item (work-wide or per-ply), separating detection
/// facts from defect status under the applied `ConventionRuleset`.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckItemJudgment {
    pub kind: CheckItemKind,
    pub scope: CheckScope,
    pub required_for_completeness: bool,
    pub detection: PropositionVerdict,
    pub defect_verdict: Option<PropositionVerdict>,
    pub branch_judgments: Vec<BranchJudgment>,
}

/// Tier 3 work-level completeness verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletenessVerdict {
    ProvenComplete,
    ProvenIncomplete,
    Indeterminate,
}

impl CompletenessVerdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProvenComplete => "proven_complete",
            Self::ProvenIncomplete => "proven_incomplete",
            Self::Indeterminate => "indeterminate",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProvenDefect {
    pub kind: DefectKind,
    pub ply: Option<usize>,
    pub alternative_usi: Option<String>,
    pub detail: String,
    pub evidence: EvidenceRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredUndecidedItem {
    pub ply: Option<usize>,
    pub alternative_usi: Option<String>,
    pub scope: String,
    pub reason: UndeterminedReason,
    pub partial_lower_bound: Option<usize>,
    pub partial_upper_bound: Option<usize>,
    pub detail: String,
    pub blocks_completeness: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UndeterminedSummary {
    pub total: usize,
    pub blocking_total: usize,
    pub budget_exhausted: usize,
    pub time_limit_reached: usize,
    pub enumeration_omitted: usize,
    pub search_incomplete: usize,
    pub boundary_open: usize,
    pub independent_verification_pending: usize,
    pub convention_policy_undetermined: usize,
    pub legacy_metadata_missing: usize,
}

impl UndeterminedSummary {
    pub fn from_items(items: &[StructuredUndecidedItem]) -> Self {
        let mut s = Self {
            total: items.len(),
            ..Self::default()
        };
        for item in items {
            if item.blocks_completeness {
                s.blocking_total += 1;
            }
            match &item.reason {
                UndeterminedReason::BudgetExhausted { .. } => s.budget_exhausted += 1,
                UndeterminedReason::TimeLimitReached { .. } => s.time_limit_reached += 1,
                UndeterminedReason::EnumerationOmitted { .. } => s.enumeration_omitted += 1,
                UndeterminedReason::SearchIncomplete { .. } => s.search_incomplete += 1,
                UndeterminedReason::BoundaryOpen { .. } => s.boundary_open += 1,
                UndeterminedReason::IndependentVerificationPending { .. } => {
                    s.independent_verification_pending += 1
                }
                UndeterminedReason::ConventionPolicyUndetermined { .. } => {
                    s.convention_policy_undetermined += 1
                }
                UndeterminedReason::LegacyMetadataMissing { .. } => s.legacy_metadata_missing += 1,
            }
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmittedEntry {
    pub ply: Option<usize>,
    pub alternative_usi: Option<String>,
    pub omission_kind: OmissionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OmissionSummary {
    pub any_omitted: bool,
    pub count: usize,
    pub entries: Vec<OmittedEntry>,
}

impl OmissionSummary {
    pub fn from_entries(entries: Vec<OmittedEntry>) -> Self {
        let count = entries.len();
        Self {
            any_omitted: count > 0,
            count,
            entries,
        }
    }
}

/// Output of [`aggregate_work_completeness`].
#[derive(Debug, Clone, PartialEq)]
pub struct CompletenessAggregation {
    pub completeness: CompletenessVerdict,
    pub completeness_claimable: bool,
    pub display_label: String,
    pub defects: Vec<ProvenDefect>,
    pub undetermined: Vec<StructuredUndecidedItem>,
    pub undetermined_summary: UndeterminedSummary,
    pub omitted_enumerations: OmissionSummary,
}

/// **Single centralized D4 provisional completeness gate.**
///
/// Stage 1 rule (per 2026-12-09 decision D4):
/// An item backed only by the operational decider (`OperationalDeciderComplete`)
/// or with `independently_verified == false` does NOT satisfy the completeness
/// gate for claiming `ProvenComplete`, so `completeness_claimable` stays `false`
/// and an `IndependentVerificationPending` note is recorded.
///
/// When D4 is finalized in a later stage, ONLY this function needs to be
/// adjusted to change whether operational decider backing suffices.
pub fn evidence_satisfies_completeness_gate(evidence: &EvidenceRef) -> bool {
    evidence.independently_verified && evidence.kind != EvidenceKind::OperationalDeciderComplete
}

/// Aggregate child branch/item evidences into a parent [`EvidenceRef`] strictly
/// through [`evidence_satisfies_completeness_gate`].
///
/// If every child evidence satisfies the D4 gate, returns an independently
/// verified parent `EvidenceRef` with `verified_kind`; otherwise downgrades to
/// `EvidenceKind::OperationalDeciderComplete` with `independently_verified: false`
/// so operational-only child evidence can never be promoted to a gate-passing
/// parent evidence.
pub fn aggregate_child_evidences_for_parent<'a, I>(
    child_evidences: I,
    verified_kind: EvidenceKind,
    artifact: EvidenceArtifact,
    provenance: ProvenanceStamp,
) -> EvidenceRef
where
    I: IntoIterator<Item = &'a EvidenceRef>,
{
    let all_pass_gate = child_evidences
        .into_iter()
        .all(evidence_satisfies_completeness_gate);
    EvidenceRef {
        kind: if all_pass_gate {
            verified_kind
        } else {
            EvidenceKind::OperationalDeciderComplete
        },
        independently_verified: all_pass_gate,
        artifact,
        provenance,
    }
}

/// Returns true iff `prop` is a completeness-blocking branch proposition.
pub const fn is_blocking_branch_proposition(prop: BranchProposition) -> bool {
    matches!(
        prop,
        BranchProposition::AttackerAltMatesWithin { .. }
            | BranchProposition::DefenderAltExceedsOrEscapes { .. }
    )
}

/// Returns true iff `prop` is structurally valid for `kind`.
pub const fn is_branch_proposition_allowed_for_item(
    kind: CheckItemKind,
    prop: BranchProposition,
) -> bool {
    match kind {
        CheckItemKind::AttackerUniqueness => {
            matches!(prop, BranchProposition::AttackerAltMatesWithin { .. })
        }
        CheckItemKind::DefenderCompleteness => {
            matches!(prop, BranchProposition::DefenderAltExceedsOrEscapes { .. })
        }
        CheckItemKind::DefenderEqualLengthVariation => matches!(
            prop,
            BranchProposition::DefenderAltEqualLength { .. }
                | BranchProposition::DefenderAltFutileInterposition
        ),
        CheckItemKind::BranchComposedLengthMeasurement => {
            matches!(prop, BranchProposition::DefenderAltExactComposedLength)
        }
        CheckItemKind::ValidInit
        | CheckItemKind::ComposedLineValidity
        | CheckItemKind::MainlineSurplusHand
        | CheckItemKind::ConventionExtraSameLengthSurplus
        | CheckItemKind::ConventionExtraVariableLength => false,
    }
}

/// Enumerate the mandatory `(CheckItemKind, CheckScope)` slots required to
/// claim `ProvenComplete` for a composed line of length `line_len` under
/// `ruleset`.
pub fn required_completeness_checks(
    line_len: usize,
    ruleset: &ConventionRuleset,
) -> Vec<(CheckItemKind, CheckScope)> {
    let mut req = Vec::with_capacity(line_len + 5);
    req.push((CheckItemKind::ValidInit, CheckScope::Work));
    req.push((CheckItemKind::ComposedLineValidity, CheckScope::Work));
    req.push((CheckItemKind::MainlineSurplusHand, CheckScope::Work));
    for ply in 1..=line_len {
        let kind = if ply % 2 == 1 {
            CheckItemKind::AttackerUniqueness
        } else {
            CheckItemKind::DefenderCompleteness
        };
        req.push((kind, CheckScope::Ply(ply)));
    }
    if ruleset.variable_length_defence != VariableLengthPolicy::AllowedNote {
        req.push((
            CheckItemKind::ConventionExtraVariableLength,
            CheckScope::Work,
        ));
    }
    if ruleset.same_length_surplus_hand != SameLengthSurplusPolicy::AllowedNote {
        req.push((
            CheckItemKind::ConventionExtraSameLengthSurplus,
            CheckScope::Work,
        ));
    }
    req
}

fn baseline_required_completeness_checks(
    check_items: &[CheckItemJudgment],
) -> Vec<(CheckItemKind, CheckScope)> {
    let max_ply = check_items
        .iter()
        .filter_map(|it| match it.scope {
            CheckScope::Ply(p) => Some(p),
            CheckScope::Work => None,
        })
        .max()
        .unwrap_or(1)
        .max(1);
    let mut req = Vec::with_capacity(max_ply + 3);
    req.push((CheckItemKind::ValidInit, CheckScope::Work));
    req.push((CheckItemKind::ComposedLineValidity, CheckScope::Work));
    req.push((CheckItemKind::MainlineSurplusHand, CheckScope::Work));
    for ply in 1..=max_ply {
        let kind = if ply % 2 == 1 {
            CheckItemKind::AttackerUniqueness
        } else {
            CheckItemKind::DefenderCompleteness
        };
        req.push((kind, CheckScope::Ply(ply)));
    }
    req
}

fn defect_kind_for_check_item(kind: CheckItemKind, evidence: &EvidenceRef) -> DefectKind {
    if let EvidenceArtifact::Counterexample { defect, .. } = &evidence.artifact {
        return *defect;
    }
    match kind {
        CheckItemKind::ValidInit => DefectKind::InvalidInit,
        CheckItemKind::ComposedLineValidity => DefectKind::InvalidComposedLine,
        CheckItemKind::AttackerUniqueness => DefectKind::SideSolution,
        CheckItemKind::DefenderCompleteness => DefectKind::DefenderEscapeOrLonger,
        CheckItemKind::DefenderEqualLengthVariation => DefectKind::NonLimitedDefence,
        CheckItemKind::MainlineSurplusHand => DefectKind::MainlineSurplusHand,
        CheckItemKind::ConventionExtraSameLengthSurplus
        | CheckItemKind::ConventionExtraVariableLength
        | CheckItemKind::BranchComposedLengthMeasurement => DefectKind::ConventionViolation,
    }
}

fn scope_ply(scope: CheckScope) -> Option<usize> {
    match scope {
        CheckScope::Work => None,
        CheckScope::Ply(p) => Some(p),
    }
}

/// Aggregate Tier 2 check items and Tier 1 branch judgments into Tier 3 work
/// completeness without work-level `line_len` or `ruleset` context.
///
/// Enforces:
/// 1. A confirmed required defect yields `ProvenIncomplete` only when no
///    blocking checks remain unresolved.
/// 2. `Fast` mode => NEVER `ProvenComplete` and NEVER `completeness_claimable`.
/// 3. `LegacyUnknown` => NEVER `ProvenComplete` and NEVER `completeness_claimable`.
/// 4. `Rigorous` without `line_len` and `ruleset` => NEVER `ProvenComplete` and
///    NEVER `completeness_claimable` because tail-ply and ruleset-derived
///    mandatory checks cannot be verified. Callers that can supply full work
///    context must call [`aggregate_work_completeness_for_work`].
pub fn aggregate_work_completeness(
    mode: RecordedAnalysisMode,
    check_items: &[CheckItemJudgment],
    extra_undetermined: &[StructuredUndecidedItem],
) -> CompletenessAggregation {
    let required = baseline_required_completeness_checks(check_items);
    let mut extras = extra_undetermined.to_vec();
    if mode == RecordedAnalysisMode::Rigorous {
        extras.push(StructuredUndecidedItem {
            ply: None,
            alternative_usi: None,
            scope: "missing_work_context:line_len_and_ruleset".to_string(),
            reason: UndeterminedReason::SearchIncomplete {
                cause: SearchIncompleteCause::SolverReturnedUnknown,
            },
            partial_lower_bound: None,
            partial_upper_bound: None,
            detail: "completeness cannot be claimed without composed line length and convention ruleset; use aggregate_work_completeness_for_work".to_string(),
            blocks_completeness: true,
        });
    }
    aggregate_work_completeness_with_required(mode, &required, check_items, &extras)
}

/// Work-aware completeness aggregation that verifies the exact mandatory check
/// set for `line_len` and `ruleset` (see [`required_completeness_checks`]).
pub fn aggregate_work_completeness_for_work(
    mode: RecordedAnalysisMode,
    line_len: usize,
    ruleset: &ConventionRuleset,
    check_items: &[CheckItemJudgment],
    extra_undetermined: &[StructuredUndecidedItem],
) -> CompletenessAggregation {
    let required = if line_len == 0 {
        Vec::new()
    } else {
        required_completeness_checks(line_len, ruleset)
    };
    aggregate_work_completeness_with_required(mode, &required, check_items, extra_undetermined)
}

fn aggregate_work_completeness_with_required(
    mode: RecordedAnalysisMode,
    required_slots: &[(CheckItemKind, CheckScope)],
    check_items: &[CheckItemJudgment],
    extra_undetermined: &[StructuredUndecidedItem],
) -> CompletenessAggregation {
    let mut defects: Vec<ProvenDefect> = Vec::new();
    let mut undetermined: Vec<StructuredUndecidedItem> = extra_undetermined.to_vec();
    let mut omitted_entries: Vec<OmittedEntry> = Vec::new();

    for extra in extra_undetermined {
        if let UndeterminedReason::EnumerationOmitted { omission_kind } = extra.reason {
            omitted_entries.push(OmittedEntry {
                ply: extra.ply,
                alternative_usi: extra.alternative_usi.clone(),
                omission_kind,
            });
        }
    }

    for item in check_items {
        let ply = scope_ply(item.scope);
        let scope_name = item.kind.as_str().to_string();

        if let Err(err) = validate_verdict(&item.detection, &format!("{scope_name}.detection")) {
            undetermined.push(StructuredUndecidedItem {
                ply,
                alternative_usi: None,
                scope: format!("invalid_evidence:{scope_name}:detection"),
                reason: UndeterminedReason::SearchIncomplete {
                    cause: SearchIncompleteCause::InvalidStructure,
                },
                partial_lower_bound: None,
                partial_upper_bound: None,
                detail: err,
                blocks_completeness: true,
            });
        }
        if let Some(dv) = &item.defect_verdict {
            if let Err(err) = validate_verdict(dv, &format!("{scope_name}.defect_verdict")) {
                undetermined.push(StructuredUndecidedItem {
                    ply,
                    alternative_usi: None,
                    scope: format!("invalid_evidence:{scope_name}:defect_verdict"),
                    reason: UndeterminedReason::SearchIncomplete {
                        cause: SearchIncompleteCause::InvalidStructure,
                    },
                    partial_lower_bound: None,
                    partial_upper_bound: None,
                    detail: err,
                    blocks_completeness: true,
                });
            }
        }

        // Collect branch-level omissions, undetermined records, and completeness
        // gate / contradiction checks (aligned with AnalysisRecordV2::validate).
        for bj in &item.branch_judgments {
            if bj.alternative_usi.trim().is_empty() {
                undetermined.push(StructuredUndecidedItem {
                    ply: Some(bj.ply),
                    alternative_usi: Some(bj.alternative_usi.clone()),
                    scope: format!("{}:{}", item.kind.as_str(), bj.proposition.kind_str()),
                    reason: UndeterminedReason::SearchIncomplete {
                        cause: SearchIncompleteCause::InvalidStructure,
                    },
                    partial_lower_bound: bj.composed_length_bounds.lower,
                    partial_upper_bound: bj.composed_length_bounds.upper,
                    detail: format!(
                        "branch judgment in {} has empty alternative_usi",
                        item.kind.as_str()
                    ),
                    blocks_completeness: true,
                });
            }
            if let Err(err) = validate_verdict(
                &bj.verdict,
                &format!("{}:{}", item.kind.as_str(), bj.proposition.kind_str()),
            ) {
                undetermined.push(StructuredUndecidedItem {
                    ply: Some(bj.ply),
                    alternative_usi: Some(bj.alternative_usi.clone()),
                    scope: format!(
                        "invalid_evidence:{}:{}",
                        item.kind.as_str(),
                        bj.proposition.kind_str()
                    ),
                    reason: UndeterminedReason::SearchIncomplete {
                        cause: SearchIncompleteCause::InvalidStructure,
                    },
                    partial_lower_bound: bj.composed_length_bounds.lower,
                    partial_upper_bound: bj.composed_length_bounds.upper,
                    detail: err,
                    blocks_completeness: true,
                });
            }
            if !is_branch_proposition_allowed_for_item(item.kind, bj.proposition) {
                undetermined.push(StructuredUndecidedItem {
                    ply: Some(bj.ply),
                    alternative_usi: Some(bj.alternative_usi.clone()),
                    scope: format!("{}:{}", item.kind.as_str(), bj.proposition.kind_str()),
                    reason: UndeterminedReason::SearchIncomplete {
                        cause: SearchIncompleteCause::InvalidStructure,
                    },
                    partial_lower_bound: bj.composed_length_bounds.lower,
                    partial_upper_bound: bj.composed_length_bounds.upper,
                    detail: format!(
                        "branch proposition {} is not valid for check item {}",
                        bj.proposition.kind_str(),
                        item.kind.as_str()
                    ),
                    blocks_completeness: true,
                });
            }
            let is_blocking_branch =
                item.required_for_completeness && is_blocking_branch_proposition(bj.proposition);
            match &bj.verdict {
                PropositionVerdict::Undetermined(info) => {
                    if let UndeterminedReason::EnumerationOmitted { omission_kind } = info.reason {
                        omitted_entries.push(OmittedEntry {
                            ply: Some(bj.ply),
                            alternative_usi: Some(bj.alternative_usi.clone()),
                            omission_kind,
                        });
                    }
                    undetermined.push(StructuredUndecidedItem {
                        ply: Some(bj.ply),
                        alternative_usi: Some(bj.alternative_usi.clone()),
                        scope: format!("{}:{}", item.kind.as_str(), bj.proposition.kind_str()),
                        reason: info.reason.clone(),
                        partial_lower_bound: info
                            .partial_lower_bound
                            .or(bj.composed_length_bounds.lower),
                        partial_upper_bound: info
                            .partial_upper_bound
                            .or(bj.composed_length_bounds.upper),
                        detail: info.detail.clone(),
                        blocks_completeness: is_blocking_branch,
                    });
                }
                PropositionVerdict::ConfirmedAbsent { evidence } => {
                    if is_blocking_branch && !evidence_satisfies_completeness_gate(evidence) {
                        undetermined.push(StructuredUndecidedItem {
                            ply: Some(bj.ply),
                            alternative_usi: Some(bj.alternative_usi.clone()),
                            scope: format!("{}:{}", item.kind.as_str(), bj.proposition.kind_str()),
                            reason: UndeterminedReason::IndependentVerificationPending {
                                backing_kind: evidence.kind,
                                detail: format!(
                                    "branch {} in {} is backed by {}; awaiting independent verification under D4",
                                    bj.alternative_usi,
                                    item.kind.as_str(),
                                    evidence.kind.as_str()
                                ),
                            },
                            partial_lower_bound: bj.composed_length_bounds.lower,
                            partial_upper_bound: bj.composed_length_bounds.upper,
                            detail: format!(
                                "independent verification pending for blocking branch {} in {} (backed only by {})",
                                bj.alternative_usi,
                                item.kind.as_str(),
                                evidence.kind.as_str()
                            ),
                            blocks_completeness: true,
                        });
                    }
                }
                PropositionVerdict::ConfirmedPresent { .. } => {
                    if is_blocking_branch
                        && !matches!(
                            item.defect_verdict,
                            Some(PropositionVerdict::ConfirmedPresent { .. })
                        )
                    {
                        undetermined.push(StructuredUndecidedItem {
                            ply: Some(bj.ply),
                            alternative_usi: Some(bj.alternative_usi.clone()),
                            scope: format!("{}:{}", item.kind.as_str(), bj.proposition.kind_str()),
                            reason: UndeterminedReason::SearchIncomplete {
                                cause: SearchIncompleteCause::InvalidStructure,
                            },
                            partial_lower_bound: bj.composed_length_bounds.lower,
                            partial_upper_bound: bj.composed_length_bounds.upper,
                            detail: format!(
                                "blocking branch {} in {} is confirmed_present while parent defect_verdict is not confirmed_present",
                                bj.alternative_usi,
                                item.kind.as_str()
                            ),
                            blocks_completeness: true,
                        });
                    }
                }
            }
        }

        {
            if let PropositionVerdict::Undetermined(info) = &item.detection {
                if let UndeterminedReason::EnumerationOmitted { omission_kind } = info.reason {
                    omitted_entries.push(OmittedEntry {
                        ply,
                        alternative_usi: None,
                        omission_kind,
                    });
                }
                undetermined.push(StructuredUndecidedItem {
                    ply,
                    alternative_usi: None,
                    scope: scope_name.clone(),
                    reason: info.reason.clone(),
                    partial_lower_bound: info.partial_lower_bound,
                    partial_upper_bound: info.partial_upper_bound,
                    detail: info.detail.clone(),
                    blocks_completeness: item.required_for_completeness,
                });
            }
        }
        if !item.required_for_completeness {
            continue;
        }

        match &item.defect_verdict {
            Some(PropositionVerdict::ConfirmedPresent { evidence }) => {
                if validate_evidence(evidence, "defect_verdict").is_err() {
                    continue;
                }
                let kind = defect_kind_for_check_item(item.kind, evidence);
                let (d_ply, d_alt) = match &evidence.artifact {
                    EvidenceArtifact::Counterexample {
                        ply: cp, mv_usi, ..
                    } => ((*cp).or(ply), mv_usi.clone()),
                    _ => (ply, None),
                };
                defects.push(ProvenDefect {
                    kind,
                    ply: d_ply,
                    alternative_usi: d_alt,
                    detail: format!(
                        "defect {} confirmed in {}",
                        kind.as_str(),
                        item.kind.as_str()
                    ),
                    evidence: evidence.clone(),
                });
            }
            Some(PropositionVerdict::ConfirmedAbsent { evidence }) => {
                if !evidence_satisfies_completeness_gate(evidence) {
                    undetermined.push(StructuredUndecidedItem {
                        ply,
                        alternative_usi: None,
                        scope: scope_name,
                        reason: UndeterminedReason::IndependentVerificationPending {
                            backing_kind: evidence.kind,
                            detail: format!(
                                "{} is backed by {} (independently_verified={}); \
                                 awaiting independent verification under D4",
                                item.kind.as_str(),
                                evidence.kind.as_str(),
                                evidence.independently_verified
                            ),
                        },
                        partial_lower_bound: None,
                        partial_upper_bound: None,
                        detail: format!(
                            "independent verification pending for {} (backed only by {})",
                            item.kind.as_str(),
                            evidence.kind.as_str()
                        ),
                        blocks_completeness: true,
                    });
                }
            }
            Some(PropositionVerdict::Undetermined(info)) => {
                if let UndeterminedReason::EnumerationOmitted { omission_kind } = info.reason {
                    omitted_entries.push(OmittedEntry {
                        ply,
                        alternative_usi: None,
                        omission_kind,
                    });
                }
                undetermined.push(StructuredUndecidedItem {
                    ply,
                    alternative_usi: None,
                    scope: scope_name,
                    reason: info.reason.clone(),
                    partial_lower_bound: info.partial_lower_bound,
                    partial_upper_bound: info.partial_upper_bound,
                    detail: info.detail.clone(),
                    blocks_completeness: true,
                });
            }
            None => {
                undetermined.push(StructuredUndecidedItem {
                    ply,
                    alternative_usi: None,
                    scope: scope_name,
                    reason: UndeterminedReason::SearchIncomplete {
                        cause: SearchIncompleteCause::SolverReturnedUnknown,
                    },
                    partial_lower_bound: None,
                    partial_upper_bound: None,
                    detail: format!(
                        "required check item {} produced no defect verdict",
                        item.kind.as_str()
                    ),
                    blocks_completeness: true,
                });
            }
        }
    }

    {
        if required_slots.is_empty() {
            undetermined.push(StructuredUndecidedItem {
                ply: None,
                alternative_usi: None,
                scope: "missing_required_check:empty_required_set".to_string(),
                reason: UndeterminedReason::SearchIncomplete {
                    cause: SearchIncompleteCause::SolverReturnedUnknown,
                },
                partial_lower_bound: None,
                partial_upper_bound: None,
                detail: "no required completeness checks were defined".to_string(),
                blocks_completeness: true,
            });
        } else {
            for &(req_kind, req_scope) in required_slots {
                let mut found_required = false;
                for it in check_items {
                    if it.kind == req_kind && it.scope == req_scope {
                        if it.required_for_completeness {
                            found_required = true;
                        } else {
                            undetermined.push(StructuredUndecidedItem {
                                ply: scope_ply(req_scope),
                                alternative_usi: None,
                                scope: format!("demoted_required_check:{}", req_kind.as_str()),
                                reason: UndeterminedReason::SearchIncomplete {
                                    cause: SearchIncompleteCause::InvalidStructure,
                                },
                                partial_lower_bound: None,
                                partial_upper_bound: None,
                                detail: format!(
                                    "required completeness check {} ({:?}) has required_for_completeness=false",
                                    req_kind.as_str(),
                                    req_scope
                                ),
                                blocks_completeness: true,
                            });
                        }
                    }
                }
                if !found_required {
                    undetermined.push(StructuredUndecidedItem {
                        ply: scope_ply(req_scope),
                        alternative_usi: None,
                        scope: format!("missing_required_check:{}", req_kind.as_str()),
                        reason: UndeterminedReason::SearchIncomplete {
                            cause: SearchIncompleteCause::SolverReturnedUnknown,
                        },
                        partial_lower_bound: None,
                        partial_upper_bound: None,
                        detail: format!(
                            "required completeness check {} ({:?}) is missing",
                            req_kind.as_str(),
                            req_scope
                        ),
                        blocks_completeness: true,
                    });
                }
            }
        }
    }

    let undetermined_summary = UndeterminedSummary::from_items(&undetermined);
    let omitted_enumerations = OmissionSummary::from_entries(omitted_entries);

    if undetermined_summary.blocking_total > 0 {
        defects.clear();
    }
    let (completeness, completeness_claimable, display_label) = if !defects.is_empty() {
        let mode_tag = match mode {
            RecordedAnalysisMode::Rigorous => "厳密解析",
            RecordedAnalysisMode::Fast => "高速解析",
            RecordedAnalysisMode::LegacyUnknown => "旧形式レコード",
        };
        let label = if undetermined_summary.total > 0 {
            format!(
                "不完全確定（{}・未確定検査 {} 件残存）",
                mode_tag, undetermined_summary.total
            )
        } else {
            format!("不完全確定（{}）", mode_tag)
        };
        (CompletenessVerdict::ProvenIncomplete, false, label)
    } else {
        match mode {
            RecordedAnalysisMode::Fast => {
                let label = if undetermined_summary.total == 0 {
                    "欠陥未検出（高速解析・完全性未保証）".to_string()
                } else {
                    format!(
                        "未確定（高速解析・未確定 {} 件・完全性未保証）",
                        undetermined_summary.total
                    )
                };
                (CompletenessVerdict::Indeterminate, false, label)
            }
            RecordedAnalysisMode::LegacyUnknown => (
                CompletenessVerdict::Indeterminate,
                false,
                "未確定（旧形式レコード・モード記録欠落・完全性未保証）".to_string(),
            ),
            RecordedAnalysisMode::Rigorous => {
                if undetermined_summary.blocking_total == 0 {
                    (
                        CompletenessVerdict::ProvenComplete,
                        true,
                        "完全確定（厳密解析）".to_string(),
                    )
                } else {
                    (
                        CompletenessVerdict::Indeterminate,
                        false,
                        format!(
                            "未確定（厳密解析・未確定 {} 件）",
                            undetermined_summary.blocking_total
                        ),
                    )
                }
            }
        }
    };

    CompletenessAggregation {
        completeness,
        completeness_claimable,
        display_label,
        defects,
        undetermined,
        undetermined_summary,
        omitted_enumerations,
    }
}

/// D3 gate: only validated `Rigorous` records whose completeness is
/// `ProvenComplete` and claimable count toward L6 complete metrics.
pub fn is_l6_complete_record(record: &AnalysisRecordV2) -> bool {
    record.analysis_mode == RecordedAnalysisMode::Rigorous
        && record.completeness == CompletenessVerdict::ProvenComplete
        && record.completeness_claimable
        && record.validate().is_ok()
}

// ============================================================================
// Separated caches: ProofCache (verified facts only) & FastSessionCache
// ============================================================================

/// Assumptions / convention parameters bound into [`ProofCacheKey`].
/// Any mismatch in ruleset or mudaai / equivalence model yields a cache miss.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheAssumptions {
    pub ruleset_id: String,
    pub ruleset_version: String,
    pub same_length_surplus: String,
    pub variable_length: String,
    pub mudaai_model_id: String,
    pub same_solution_equiv_id: String,
}

impl CacheAssumptions {
    pub fn from_ruleset(ruleset: &ConventionRuleset) -> Self {
        Self {
            ruleset_id: ruleset.id.to_string(),
            ruleset_version: ruleset.version.to_string(),
            same_length_surplus: ruleset.same_length_surplus_hand.as_str().to_string(),
            variable_length: ruleset.variable_length_defence.as_str().to_string(),
            mudaai_model_id: crate::convention::MUDAAI_OPERATIONAL_RULE.to_string(),
            same_solution_equiv_id: "r0-v1".to_string(),
        }
    }
}

/// Proposition component of [`ProofCacheKey`]. Note that strict-rules vs
/// mudaai-excluded propositions are distinct variants, and neither mode nor
/// budget is part of the key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ProofCacheProposition {
    AttackerAltMatesWithin {
        mv_usi: String,
        /// Retained identifier name per Issue #151 / `docs/GLOSSARY.md` §6.
        nominal_remaining: usize,
    },
    DefenderAltMatesWithin {
        mv_usi: String,
        /// Retained identifier name per Issue #151 / `docs/GLOSSARY.md` §6.
        nominal_remaining: usize,
    },
    DefenceBranchExactComposedLength {
        atk_mv_usi: String,
        alt_mv_usi: String,
    },
    DefenceBranchUpperBound {
        atk_mv_usi: String,
        alt_mv_usi: String,
    },
    StrictMateWithin {
        plies: usize,
    },
}

/// Opaque exact board key wrapper for [`ProofCacheKey`] (keeps `proof.rs` untouched).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheBoardKey(pub(crate) ExactBoardKey);

impl CacheBoardKey {
    pub fn from_board(board: &Board) -> Self {
        Self(ExactBoardKey::from_board(board))
    }
}

impl std::fmt::Debug for CacheBoardKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CacheBoardKey(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProofCacheKey {
    pub board_key: CacheBoardKey,
    pub proposition: ProofCacheProposition,
    pub assumptions: CacheAssumptions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProofCacheEntry {
    ConfirmedBool {
        holds: bool,
        evidence: EvidenceRef,
    },
    ExactComposedLength {
        plies: usize,
        witness_line_usi: Vec<String>,
        evidence: EvidenceRef,
    },
    UpperBoundOnly {
        upper_bound: usize,
        witness_line_usi: Vec<String>,
        evidence: EvidenceRef,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheReuseStats {
    pub lookups: u64,
    pub hits: u64,
    pub misses: u64,
    pub commit_mismatch_skips: u64,
    pub upper_bound_rejected_for_exact: u64,
    pub fast_session_skips: u64,
}

/// Shared proof cache: stores ONLY confirmed truths (`ConfirmedBool`,
/// `ExactComposedLength`) or sound upper bounds (`UpperBoundOnly`).
/// Undetermined / omitted outcomes are never accepted into this cache.
#[derive(Debug, Clone, Default)]
pub struct ProofCache {
    entries: HashMap<ProofCacheKey, ProofCacheEntry>,
    pub stats: CacheReuseStats,
}

impl ProofCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn reset_stats(&mut self) {
        self.stats = CacheReuseStats::default();
    }

    fn evidence_usable(&mut self, ev: &EvidenceRef, current_commit: &str) -> bool {
        if evidence_satisfies_completeness_gate(ev) {
            return true;
        }
        if ev.provenance.tool_commit == current_commit {
            return true;
        }
        self.stats.commit_mismatch_skips += 1;
        false
    }

    pub fn insert_bool(&mut self, key: ProofCacheKey, holds: bool, evidence: EvidenceRef) {
        self.entries
            .insert(key, ProofCacheEntry::ConfirmedBool { holds, evidence });
    }

    pub fn insert_exact_length(
        &mut self,
        key: ProofCacheKey,
        plies: usize,
        witness_line_usi: Vec<String>,
        evidence: EvidenceRef,
    ) {
        self.entries.insert(
            key,
            ProofCacheEntry::ExactComposedLength {
                plies,
                witness_line_usi,
                evidence,
            },
        );
    }

    pub fn insert_upper_bound(
        &mut self,
        key: ProofCacheKey,
        upper_bound: usize,
        witness_line_usi: Vec<String>,
        evidence: EvidenceRef,
    ) {
        self.entries.insert(
            key,
            ProofCacheEntry::UpperBoundOnly {
                upper_bound,
                witness_line_usi,
                evidence,
            },
        );
    }

    pub fn get_bool(
        &mut self,
        key: &ProofCacheKey,
        current_commit: &str,
    ) -> Option<(bool, EvidenceRef)> {
        self.stats.lookups += 1;
        let cloned = self.entries.get(key).cloned();
        if let Some(ProofCacheEntry::ConfirmedBool { holds, evidence }) = cloned {
            if self.evidence_usable(&evidence, current_commit) {
                self.stats.hits += 1;
                return Some((holds, evidence));
            }
        }
        self.stats.misses += 1;
        None
    }

    /// Look up an exact composed length. Structurally NEVER promotes an
    /// `UpperBoundOnly` entry to an exact value.
    pub fn get_exact_length(
        &mut self,
        exact_key: &ProofCacheKey,
        ub_key: Option<&ProofCacheKey>,
        current_commit: &str,
    ) -> Option<(usize, Vec<String>, EvidenceRef)> {
        self.stats.lookups += 1;
        let cloned = self.entries.get(exact_key).cloned();
        if let Some(ProofCacheEntry::ExactComposedLength {
            plies,
            witness_line_usi,
            evidence,
        }) = cloned
        {
            if self.evidence_usable(&evidence, current_commit) {
                self.stats.hits += 1;
                return Some((plies, witness_line_usi, evidence));
            }
        }
        if let Some(uk) = ub_key {
            if matches!(
                self.entries.get(uk),
                Some(ProofCacheEntry::UpperBoundOnly { .. })
            ) {
                self.stats.upper_bound_rejected_for_exact += 1;
            }
        }
        self.stats.misses += 1;
        None
    }

    pub fn get_upper_bound(
        &mut self,
        ub_key: &ProofCacheKey,
        exact_key: &ProofCacheKey,
        current_commit: &str,
    ) -> Option<(usize, Vec<String>, EvidenceRef, bool)> {
        self.stats.lookups += 1;
        if let Some(ProofCacheEntry::ExactComposedLength {
            plies,
            witness_line_usi,
            evidence,
        }) = self.entries.get(exact_key).cloned()
        {
            if self.evidence_usable(&evidence, current_commit) {
                self.stats.hits += 1;
                return Some((plies, witness_line_usi, evidence, true));
            }
        }
        if let Some(ProofCacheEntry::UpperBoundOnly {
            upper_bound,
            witness_line_usi,
            evidence,
        }) = self.entries.get(ub_key).cloned()
        {
            if self.evidence_usable(&evidence, current_commit) {
                self.stats.hits += 1;
                return Some((upper_bound, witness_line_usi, evidence, false));
            }
        }
        self.stats.misses += 1;
        None
    }
}

/// Fast-only session cache holding undetermined / omitted entries.
///
/// Type separation guarantees `analyze_composed_line_rigorous` cannot accept
/// or read a `FastSessionCache`.
#[derive(Debug, Clone, Default)]
pub struct FastSessionCache {
    undetermined: HashMap<ProofCacheKey, (u64, UndeterminedInfo)>,
}

impl FastSessionCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_undetermined(
        &mut self,
        key: ProofCacheKey,
        budget_tried: u64,
        info: UndeterminedInfo,
    ) {
        self.undetermined.insert(key, (budget_tried, info));
    }

    pub fn get_undetermined(
        &mut self,
        key: &ProofCacheKey,
        requested_budget: u64,
    ) -> Option<UndeterminedInfo> {
        if let Some((tried, info)) = self.undetermined.get(key) {
            if requested_budget <= *tried {
                return Some(info.clone());
            }
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LegacyCacheImportResult {
    pub imported_upper_bounds: usize,
    pub rejected: usize,
    pub errors: Vec<String>,
}

/// Re-verify and import stage-3 branch cache TSV lines into `ProofCache` ONLY as
/// `UpperBoundOnly` (never as `ExactComposedLength`).
///
/// Expected TSV format:
/// `<sfen>|<atk_mv>|<alt_mv>|<limit>|<slack>\tmate\t<total>\t<method>\t<pv_usi...>`
pub fn import_legacy_branch_cache_tsv(
    tsv: &str,
    assumptions: &CacheAssumptions,
    cache: &mut ProofCache,
) -> LegacyCacheImportResult {
    let mut result = LegacyCacheImportResult::default();
    for (line_idx, raw) in tsv.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 5 {
            result.rejected += 1;
            result
                .errors
                .push(format!("line {}: expected >= 5 TSV columns", line_idx + 1));
            continue;
        }
        let key_parts: Vec<&str> = cols[0].split('|').collect();
        if key_parts.len() < 3 {
            result.rejected += 1;
            result
                .errors
                .push(format!("line {}: invalid key column", line_idx + 1));
            continue;
        }
        if cols[1] != "mate" {
            result.rejected += 1;
            result
                .errors
                .push(format!("line {}: non-mate entry rejected", line_idx + 1));
            continue;
        }
        let Ok(claimed_total) = cols[2].parse::<usize>() else {
            result.rejected += 1;
            result
                .errors
                .push(format!("line {}: invalid total", line_idx + 1));
            continue;
        };
        let Ok(attacker_pos) = Board::from_sfen(key_parts[0]) else {
            result.rejected += 1;
            result
                .errors
                .push(format!("line {}: invalid SFEN", line_idx + 1));
            continue;
        };
        let Some(atk_mv) = Move::from_usi(key_parts[1]) else {
            result.rejected += 1;
            result
                .errors
                .push(format!("line {}: invalid atk move", line_idx + 1));
            continue;
        };
        let Some(alt_mv) = Move::from_usi(key_parts[2]) else {
            result.rejected += 1;
            result
                .errors
                .push(format!("line {}: invalid alt move", line_idx + 1));
            continue;
        };
        let mut pv_moves = Vec::new();
        let mut bad_pv = false;
        for tok in cols[4].split_whitespace() {
            if let Some(m) = Move::from_usi(tok) {
                pv_moves.push(m);
            } else {
                bad_pv = true;
                break;
            }
        }
        if bad_pv || pv_moves.is_empty() {
            result.rejected += 1;
            result
                .errors
                .push(format!("line {}: invalid PV", line_idx + 1));
            continue;
        }
        let mut full = Vec::with_capacity(pv_moves.len() + 2);
        full.push(atk_mv);
        full.push(alt_mv);
        full.extend_from_slice(&pv_moves);
        let mut ctl = Control::unlimited();
        match verify_line_modulo_controlled(&attacker_pos, &full, attacker_pos.turn, &mut ctl) {
            Ok(true) => {
                let composed_total = filter_pv(&attacker_pos, &full).0.len().saturating_sub(1);
                if composed_total != claimed_total {
                    result.rejected += 1;
                    result.errors.push(format!(
                        "line {}: verified composed total {} != claimed {}",
                        line_idx + 1,
                        composed_total,
                        claimed_total
                    ));
                    continue;
                }
                let witness_usi: Vec<String> = std::iter::once(alt_mv)
                    .chain(pv_moves.iter().copied())
                    .map(|m| m.to_usi())
                    .collect();
                let key = ProofCacheKey {
                    board_key: CacheBoardKey::from_board(&attacker_pos),
                    proposition: ProofCacheProposition::DefenceBranchUpperBound {
                        atk_mv_usi: atk_mv.to_usi(),
                        alt_mv_usi: alt_mv.to_usi(),
                    },
                    assumptions: assumptions.clone(),
                };
                let evidence = EvidenceRef {
                    kind: EvidenceKind::VerifiedWitnessLine,
                    independently_verified: false,
                    artifact: EvidenceArtifact::WitnessLine {
                        ply: 0,
                        alternative: Some(alt_mv.to_usi()),
                        line_usi: witness_usi.clone(),
                        composed_plies: composed_total,
                    },
                    provenance: ProvenanceStamp {
                        tool_commit: tool_commit().to_string(),
                        ruleset_label: format!(
                            "{}@{}",
                            assumptions.ruleset_id, assumptions.ruleset_version
                        ),
                        mudaai_model: assumptions.mudaai_model_id.clone(),
                    },
                };
                cache.insert_upper_bound(key, composed_total, witness_usi, evidence);
                result.imported_upper_bounds += 1;
            }
            _ => {
                result.rejected += 1;
                result.errors.push(format!(
                    "line {}: witness failed verify_line_modulo",
                    line_idx + 1
                ));
            }
        }
    }
    result
}

// ============================================================================
// Schema v2 record, validation, JSON serialization, and conservative v1 adapter
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisRecordV2 {
    pub schema_version: u32,
    pub work_id: String,
    pub tool_commit: String,
    pub analysis_mode: RecordedAnalysisMode,
    pub ruleset: ConventionRuleset,
    pub line: Vec<String>,
    pub outcome: SakuiOutcome,
    pub completeness: CompletenessVerdict,
    pub completeness_claimable: bool,
    pub display_label: String,
    pub defects: Vec<ProvenDefect>,
    pub check_items: Vec<CheckItemJudgment>,
    pub undetermined: Vec<StructuredUndecidedItem>,
    pub undetermined_summary: UndeterminedSummary,
    pub omitted_enumerations: OmissionSummary,
    pub budget_usage: BudgetUsage,
    pub cache_telemetry: CacheReuseStats,
    pub plies: Vec<PlyAnalysis>,
    pub causal_claims: Vec<CausalClaim>,
    pub structure: Option<crate::structure::LineStructure>,
    pub counterfactuals: Vec<crate::counterfactual::CfOutcome>,
    pub legacy_outcome: Option<String>,
}

fn validate_evidence(ev: &EvidenceRef, where_label: &str) -> Result<(), String> {
    if ev.provenance.tool_commit.trim().is_empty() {
        return Err(format!(
            "{where_label}: evidence tool_commit must not be empty"
        ));
    }
    if ev.provenance.ruleset_label.trim().is_empty() {
        return Err(format!(
            "{where_label}: evidence ruleset_label must not be empty"
        ));
    }
    match &ev.artifact {
        EvidenceArtifact::WitnessLine {
            line_usi,
            composed_plies,
            ..
        } => {
            if line_usi.is_empty()
                || line_usi.iter().any(|m| m.trim().is_empty())
                || *composed_plies == 0
            {
                return Err(format!(
                    "{where_label}: WitnessLine needs non-empty line and composed_plies > 0"
                ));
            }
        }
        EvidenceArtifact::Certificate {
            cert_id,
            node_count,
            ..
        } => {
            if cert_id.trim().is_empty() || *node_count == 0 {
                return Err(format!(
                    "{where_label}: Certificate needs non-empty cert_id and node_count > 0"
                ));
            }
        }
        EvidenceArtifact::SoundPruningProof(p) => match p {
            SoundPruningProof::UpperBoundStrictlyBelowTarget {
                target_total,
                proven_bound_strict,
                proof_dag_nodes,
                proof_dag_cert_id,
            } => {
                if proof_dag_cert_id.trim().is_empty()
                    || *proof_dag_nodes == 0
                    || proven_bound_strict
                        .checked_add(1)
                        .is_none_or(|bound| bound >= *target_total)
                {
                    return Err(format!(
                        "{where_label}: invalid UpperBoundStrictlyBelowTarget pruning proof"
                    ));
                }
            }
            SoundPruningProof::FloorAttained {
                floor,
                witness_line_usi,
            } => {
                if (*floor != 1 && *floor != 2)
                    || witness_line_usi.is_empty()
                    || witness_line_usi.iter().any(|m| m.trim().is_empty())
                {
                    return Err(format!(
                        "{where_label}: invalid FloorAttained pruning proof"
                    ));
                }
            }
            SoundPruningProof::FutileInterpositionDominated {
                capture_move_usi,
                witness_line_usi,
                ..
            } => {
                if capture_move_usi.trim().is_empty()
                    || witness_line_usi.is_empty()
                    || witness_line_usi.iter().any(|m| m.trim().is_empty())
                {
                    return Err(format!(
                        "{where_label}: invalid FutileInterpositionDominated pruning proof"
                    ));
                }
            }
            SoundPruningProof::TwoSidedBoundClosed {
                exact_composed_plies,
                upper_cert_id,
                lower_cert_id,
            } => {
                if *exact_composed_plies == 0
                    || upper_cert_id.trim().is_empty()
                    || lower_cert_id.trim().is_empty()
                {
                    return Err(format!(
                        "{where_label}: invalid TwoSidedBoundClosed pruning proof"
                    ));
                }
            }
            SoundPruningProof::UnboundedDisproofCertified { disproof_cert_id } => {
                if disproof_cert_id.trim().is_empty() {
                    return Err(format!(
                        "{where_label}: invalid UnboundedDisproofCertified pruning proof"
                    ));
                }
            }
        },
        EvidenceArtifact::Counterexample { .. } | EvidenceArtifact::DeciderSummary { .. } => {}
    }
    Ok(())
}

fn validate_verdict(v: &PropositionVerdict, where_label: &str) -> Result<(), String> {
    match v {
        PropositionVerdict::ConfirmedPresent { evidence }
        | PropositionVerdict::ConfirmedAbsent { evidence } => {
            validate_evidence(evidence, where_label)
        }
        PropositionVerdict::Undetermined(info) => {
            if info.detail.trim().is_empty() {
                return Err(format!(
                    "{where_label}: undetermined detail must not be empty"
                ));
            }
            Ok(())
        }
    }
}

impl AnalysisRecordV2 {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != ANALYSIS_SCHEMA_VERSION_V2 {
            return Err(format!(
                "schema_version {} != {}",
                self.schema_version, ANALYSIS_SCHEMA_VERSION_V2
            ));
        }
        if self.work_id.trim().is_empty() {
            return Err("work_id must not be empty".to_string());
        }
        if self.tool_commit.trim().is_empty() {
            return Err("tool_commit must not be empty".to_string());
        }
        if self.line.is_empty() {
            return Err("line must not be empty".to_string());
        }
        if self.display_label.trim().is_empty() {
            return Err("display_label must not be empty".to_string());
        }
        if self.plies.len() != self.line.len() {
            return Err(format!(
                "plies ({}) must cover the whole line ({})",
                self.plies.len(),
                self.line.len()
            ));
        }
        for (idx, p) in self.plies.iter().enumerate() {
            let ply = idx + 1;
            if p.facts.ply != ply || p.facts.mv != self.line[idx] {
                return Err(format!("plies[{idx}] inconsistent with line"));
            }
            if p.facts.defender != (ply % 2 == 0) {
                return Err(format!("plies[{idx}] defender parity mismatch"));
            }
            for code in &p.facts.codes {
                if !is_known_code(code) {
                    return Err(format!("plies[{idx}] unknown code {code}"));
                }
            }
            if p.facts.codes.iter().any(|c| c == "R-D1")
                && p.facts.equal_length_variations.is_none()
            {
                return Err(format!(
                    "plies[{idx}] claims R-D1 without equal_length_variations"
                ));
            }
            if let Some(alt) = &p.facts.alt {
                if alt.decided != (alt.unknown_alternatives == 0) {
                    return Err(format!(
                        "plies[{idx}] alt.decided inconsistent with unknown_alternatives"
                    ));
                }
                for d in &alt.discrepancies {
                    if !is_verdict_str(&d.fast) || !is_verdict_str(&d.decider) {
                        return Err(format!("plies[{idx}] invalid discrepancy verdict"));
                    }
                }
            }
        }
        for (idx, d) in self.defects.iter().enumerate() {
            if d.detail.trim().is_empty() {
                return Err(format!("defects[{idx}] detail must not be empty"));
            }
            validate_evidence(&d.evidence, &format!("defects[{idx}]"))?;
        }
        for (idx, item) in self.check_items.iter().enumerate() {
            validate_verdict(&item.detection, &format!("check_items[{idx}].detection"))?;
            if let Some(dv) = &item.defect_verdict {
                validate_verdict(dv, &format!("check_items[{idx}].defect_verdict"))?;
            }
            for (bidx, bj) in item.branch_judgments.iter().enumerate() {
                if !is_branch_proposition_allowed_for_item(item.kind, bj.proposition) {
                    return Err(format!(
                        "check_items[{idx}].branch_judgments[{bidx}] proposition {} is not valid for {}",
                        bj.proposition.kind_str(),
                        item.kind.as_str()
                    ));
                }
                if bj.alternative_usi.trim().is_empty() {
                    return Err(format!(
                        "check_items[{idx}].branch_judgments[{bidx}] alternative_usi empty"
                    ));
                }
                validate_verdict(
                    &bj.verdict,
                    &format!("check_items[{idx}].branch_judgments[{bidx}]"),
                )?;
            }
        }
        for (idx, u) in self.undetermined.iter().enumerate() {
            if u.scope.trim().is_empty() || u.detail.trim().is_empty() {
                return Err(format!(
                    "undetermined[{idx}] needs non-empty scope and detail"
                ));
            }
        }
        let expected_summary = UndeterminedSummary::from_items(&self.undetermined);
        if self.undetermined_summary != expected_summary {
            return Err(format!(
                "undetermined_summary ({:?}) does not match recomputed summary ({:?})",
                self.undetermined_summary, expected_summary
            ));
        }
        if self.omitted_enumerations.any_omitted != (self.omitted_enumerations.count > 0) {
            return Err("omitted_enumerations.any_omitted inconsistent with count".to_string());
        }
        if self.omitted_enumerations.count != self.omitted_enumerations.entries.len() {
            return Err("omitted_enumerations.count != entries.len()".to_string());
        }
        if self.analysis_mode == RecordedAnalysisMode::Rigorous {
            let any_fast_omission = self
                .omitted_enumerations
                .entries
                .iter()
                .any(|e| e.omission_kind.is_fast_omission());
            if any_fast_omission {
                return Err("Rigorous mode must never emit Fast omission entries".to_string());
            }
        }
        if self.analysis_mode == RecordedAnalysisMode::Fast {
            if self.completeness_claimable {
                return Err("Fast mode must never set completeness_claimable=true".to_string());
            }
            if self.completeness == CompletenessVerdict::ProvenComplete {
                return Err("Fast mode must never report ProvenComplete".to_string());
            }
        }
        if self.analysis_mode == RecordedAnalysisMode::LegacyUnknown {
            if self.completeness_claimable {
                return Err(
                    "LegacyUnknown mode must never set completeness_claimable=true".to_string(),
                );
            }
            if self.completeness == CompletenessVerdict::ProvenComplete {
                return Err("LegacyUnknown mode must never report ProvenComplete".to_string());
            }
            let has_missing_reason = self
                .undetermined
                .iter()
                .any(|u| matches!(u.reason, UndeterminedReason::LegacyMetadataMissing { .. }));
            if !has_missing_reason {
                return Err(
                    "LegacyUnknown record must include LegacyMetadataMissing in undetermined"
                        .to_string(),
                );
            }
        }
        match self.completeness {
            CompletenessVerdict::ProvenComplete => {
                if self.analysis_mode != RecordedAnalysisMode::Rigorous {
                    return Err("ProvenComplete requires Rigorous mode".to_string());
                }
                if !self.completeness_claimable {
                    return Err("ProvenComplete requires completeness_claimable=true".to_string());
                }
                if !self.defects.is_empty() {
                    return Err("ProvenComplete must have empty defects".to_string());
                }
                if expected_summary.blocking_total > 0
                    || self.undetermined.iter().any(|u| u.blocks_completeness)
                {
                    return Err(
                        "ProvenComplete must have zero blocking undetermined items".to_string()
                    );
                }
                let required_slots = required_completeness_checks(self.line.len(), &self.ruleset);
                for (req_kind, req_scope) in required_slots {
                    let mut found_required = false;
                    for (idx, item) in self.check_items.iter().enumerate() {
                        if item.kind == req_kind && item.scope == req_scope {
                            if !item.required_for_completeness {
                                return Err(format!(
                                    "ProvenComplete requires check_items[{idx}] ({:?}, {:?}) to have required_for_completeness=true",
                                    req_kind, req_scope
                                ));
                            }
                            found_required = true;
                        }
                    }
                    if !found_required {
                        return Err(format!(
                            "ProvenComplete is missing required check ({:?}, {:?})",
                            req_kind, req_scope
                        ));
                    }
                }
                for (idx, item) in self.check_items.iter().enumerate() {
                    if !item.required_for_completeness {
                        continue;
                    }
                    if matches!(item.detection, PropositionVerdict::Undetermined(_)) {
                        return Err(format!(
                            "ProvenComplete requires check_items[{idx}].detection to be determined"
                        ));
                    }
                    let Some(PropositionVerdict::ConfirmedAbsent { evidence }) =
                        &item.defect_verdict
                    else {
                        return Err(format!(
                            "ProvenComplete requires check_items[{idx}] to be ConfirmedAbsent"
                        ));
                    };
                    if !evidence_satisfies_completeness_gate(evidence) {
                        return Err(format!(
                            "ProvenComplete check_items[{idx}] fails completeness gate"
                        ));
                    }
                    for (bidx, bj) in item.branch_judgments.iter().enumerate() {
                        if is_blocking_branch_proposition(bj.proposition) {
                            let PropositionVerdict::ConfirmedAbsent { evidence: bev } = &bj.verdict
                            else {
                                return Err(format!(
                                    "ProvenComplete requires check_items[{idx}].branch_judgments[{bidx}] to be ConfirmedAbsent"
                                ));
                            };
                            if !evidence_satisfies_completeness_gate(bev) {
                                return Err(format!(
                                    "ProvenComplete check_items[{idx}].branch_judgments[{bidx}] fails completeness gate"
                                ));
                            }
                        }
                    }
                }
            }
            CompletenessVerdict::ProvenIncomplete => {
                let aggregate = aggregate_work_completeness_for_work(
                    self.analysis_mode,
                    self.line.len(),
                    &self.ruleset,
                    &self.check_items,
                    &self.undetermined,
                );
                if aggregate.completeness != CompletenessVerdict::ProvenIncomplete {
                    return Err("ProvenIncomplete requires a confirmed defect with no blocking or missing checks".to_string());
                }
                if self.defects.is_empty() {
                    return Err("ProvenIncomplete requires at least one ProvenDefect".to_string());
                }
                let mut expected = aggregate.defects.iter().collect::<Vec<_>>();
                for defect in &self.defects {
                    if let Some(index) = expected.iter().position(|candidate| *candidate == defect)
                    {
                        expected.remove(index);
                    } else {
                        return Err(
                            "ProvenIncomplete defects must match the confirmed check items"
                                .to_string(),
                        );
                    }
                }
                if !expected.is_empty() {
                    return Err(
                        "ProvenIncomplete defects must match the confirmed check items".to_string(),
                    );
                }
                if self.completeness_claimable {
                    return Err(
                        "ProvenIncomplete must have completeness_claimable=false".to_string()
                    );
                }
            }
            CompletenessVerdict::Indeterminate => {
                if !self.defects.is_empty() {
                    return Err("Indeterminate must not have ProvenDefect entries".to_string());
                }
                if self.completeness_claimable {
                    return Err("Indeterminate must have completeness_claimable=false".to_string());
                }
                if self.analysis_mode != RecordedAnalysisMode::Fast && self.undetermined.is_empty()
                {
                    return Err(
                        "Indeterminate outside Fast mode requires non-empty undetermined"
                            .to_string(),
                    );
                }
            }
        }
        if let Some(structure) = &self.structure {
            structure.validate(self.line.len())?;
        }
        Ok(())
    }

    /// Conservatively convert a v1 [`AnalysisRecord`] into [`AnalysisRecordV2`].
    ///
    /// Missing `analysis_mode`, `ruleset`, and per-branch evidence are never
    /// promoted to `Rigorous` / `ProvenComplete`; `completeness_claimable` is
    /// always `false`.
    pub fn from_legacy_v1(v1: &AnalysisRecord) -> AnalysisRecordV2 {
        let legacy_outcome_str = match v1.outcome {
            SakuiOutcome::Complete => "complete",
            SakuiOutcome::Incomplete => "incomplete",
            SakuiOutcome::Unknown => "unknown",
        }
        .to_string();

        let mut missing_fields = vec![
            "analysis_mode".to_string(),
            "ruleset".to_string(),
            "branch_evidence".to_string(),
        ];
        if v1.outcome == SakuiOutcome::Incomplete {
            missing_fields.push("counterexample_witness".to_string());
        }

        let mut undetermined = vec![StructuredUndecidedItem {
            ply: None,
            alternative_usi: None,
            scope: "legacy_v1_migration".to_string(),
            reason: UndeterminedReason::LegacyMetadataMissing {
                missing_fields: missing_fields.clone(),
            },
            partial_lower_bound: None,
            partial_upper_bound: None,
            detail: format!(
                "migrated from v1 record (legacy outcome={legacy_outcome_str}) without mode, \
                 ruleset, or per-branch evidence; never promoted to rigorous completeness"
            ),
            blocks_completeness: true,
        }];

        for u in &v1.undecided {
            undetermined.push(StructuredUndecidedItem {
                ply: u.ply,
                alternative_usi: None,
                scope: u.scope.clone(),
                reason: UndeterminedReason::SearchIncomplete {
                    cause: SearchIncompleteCause::SolverReturnedUnknown,
                },
                partial_lower_bound: None,
                partial_upper_bound: None,
                detail: u.detail.clone(),
                blocks_completeness: true,
            });
        }

        let agg =
            aggregate_work_completeness(RecordedAnalysisMode::LegacyUnknown, &[], &undetermined);

        let mut budget_usage = BudgetUsage::default();
        for p in &v1.plies {
            if let Some(alt) = &p.facts.alt {
                budget_usage.fast_nodes_used = budget_usage
                    .fast_nodes_used
                    .saturating_add(alt.fast_nodes_used.unwrap_or(0));
                budget_usage.decider_nodes_used = budget_usage
                    .decider_nodes_used
                    .saturating_add(alt.decider_nodes_used.unwrap_or(0));
            }
        }

        AnalysisRecordV2 {
            schema_version: ANALYSIS_SCHEMA_VERSION_V2,
            work_id: v1.work_id.clone(),
            tool_commit: v1.tool_commit.clone(),
            analysis_mode: RecordedAnalysisMode::LegacyUnknown,
            ruleset: ConventionRuleset::DEFAULT,
            line: v1.line.clone(),
            outcome: v1.outcome,
            completeness: agg.completeness,
            completeness_claimable: agg.completeness_claimable,
            display_label: agg.display_label,
            defects: agg.defects,
            check_items: Vec::new(),
            undetermined: agg.undetermined,
            undetermined_summary: agg.undetermined_summary,
            omitted_enumerations: agg.omitted_enumerations,
            budget_usage,
            cache_telemetry: CacheReuseStats::default(),
            plies: v1.plies.clone(),
            causal_claims: v1.causal_claims.clone(),
            structure: v1.structure.clone(),
            counterfactuals: v1.counterfactuals.clone(),
            legacy_outcome: Some(legacy_outcome_str),
        }
    }

    /// Parse a v1 JSON record string and conservatively convert it into v2.
    pub fn from_legacy_v1_json(json: &str) -> Result<AnalysisRecordV2, String> {
        let v1 = parse_v1_record_json(json)?;
        Ok(Self::from_legacy_v1(&v1))
    }

    pub fn to_json(&self) -> String {
        let mut s = String::new();
        s.push_str("{\n");
        let _ = writeln!(s, "  \"schema_version\": {},", self.schema_version);
        let _ = writeln!(s, "  \"work_id\": {},", json_str(&self.work_id));
        let _ = writeln!(s, "  \"tool_commit\": {},", json_str(&self.tool_commit));
        let _ = writeln!(
            s,
            "  \"analysis_mode\": {},",
            json_str(self.analysis_mode.as_str())
        );
        let _ = writeln!(
            s,
            "  \"ruleset\": {{\"id\": {}, \"version\": {}, \"same_length_surplus_hand\": {}, \"variable_length_defence\": {}, \"author_intent\": {}}},",
            json_str(self.ruleset.id),
            json_str(self.ruleset.version),
            json_str(self.ruleset.same_length_surplus_hand.as_str()),
            json_str(self.ruleset.variable_length_defence.as_str()),
            json_str(self.ruleset.author_intent.as_str())
        );
        s.push_str("  \"line\": [");
        s.push_str(
            &self
                .line
                .iter()
                .map(|m| json_str(m))
                .collect::<Vec<_>>()
                .join(", "),
        );
        s.push_str("],\n");
        let outcome = match self.outcome {
            SakuiOutcome::Complete => "complete",
            SakuiOutcome::Incomplete => "incomplete",
            SakuiOutcome::Unknown => "unknown",
        };
        let _ = writeln!(s, "  \"outcome\": \"{}\",", outcome);
        let _ = writeln!(
            s,
            "  \"completeness\": {},",
            json_str(self.completeness.as_str())
        );
        let _ = writeln!(
            s,
            "  \"completeness_claimable\": {},",
            self.completeness_claimable
        );
        let _ = writeln!(s, "  \"display_label\": {},", json_str(&self.display_label));
        if let Some(ref lo) = self.legacy_outcome {
            let _ = writeln!(s, "  \"legacy_outcome\": {},", json_str(lo));
        }

        // defects
        s.push_str("  \"defects\": [");
        for (i, d) in self.defects.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            let ply_json = opt_usize_json(d.ply);
            let alt_json = opt_str_json(d.alternative_usi.as_deref());
            let _ = write!(
                s,
                "{{\"kind\": {}, \"ply\": {}, \"alternative\": {}, \"detail\": {}, \"evidence\": {}}}",
                json_str(d.kind.as_str()),
                ply_json,
                alt_json,
                json_str(&d.detail),
                evidence_to_json(&d.evidence)
            );
        }
        s.push_str("],\n");

        // check_items
        s.push_str("  \"check_items\": [");
        for (i, item) in self.check_items.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            let (scope_kind, scope_ply_json) = match item.scope {
                CheckScope::Work => ("work", "null".to_string()),
                CheckScope::Ply(p) => ("ply", p.to_string()),
            };
            let defect_json = match &item.defect_verdict {
                Some(v) => verdict_to_json(v),
                None => "null".to_string(),
            };
            let branches_json = item
                .branch_judgments
                .iter()
                .map(branch_judgment_to_json)
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write!(
                s,
                "{{\"kind\": {}, \"scope\": {}, \"ply\": {}, \"required_for_completeness\": {}, \"detection\": {}, \"defect_verdict\": {}, \"branch_judgments\": [{}]}}",
                json_str(item.kind.as_str()),
                json_str(scope_kind),
                scope_ply_json,
                item.required_for_completeness,
                verdict_to_json(&item.detection),
                defect_json,
                branches_json
            );
        }
        s.push_str("],\n");

        // undetermined
        s.push_str("  \"undetermined\": [");
        for (i, u) in self.undetermined.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            let _ = write!(
                s,
                "{{\"ply\": {}, \"alternative\": {}, \"scope\": {}, \"reason\": {}, \"partial_lower_bound\": {}, \"partial_upper_bound\": {}, \"detail\": {}, \"blocks_completeness\": {}}}",
                opt_usize_json(u.ply),
                opt_str_json(u.alternative_usi.as_deref()),
                json_str(&u.scope),
                reason_to_json(&u.reason),
                opt_usize_json(u.partial_lower_bound),
                opt_usize_json(u.partial_upper_bound),
                json_str(&u.detail),
                u.blocks_completeness
            );
        }
        s.push_str("],\n");

        // undetermined_summary
        let us = &self.undetermined_summary;
        let _ = writeln!(
            s,
            "  \"undetermined_summary\": {{\"total\": {}, \"blocking_total\": {}, \"budget_exhausted\": {}, \"time_limit_reached\": {}, \"enumeration_omitted\": {}, \"search_incomplete\": {}, \"boundary_open\": {}, \"independent_verification_pending\": {}, \"convention_policy_undetermined\": {}, \"legacy_metadata_missing\": {}}},",
            us.total,
            us.blocking_total,
            us.budget_exhausted,
            us.time_limit_reached,
            us.enumeration_omitted,
            us.search_incomplete,
            us.boundary_open,
            us.independent_verification_pending,
            us.convention_policy_undetermined,
            us.legacy_metadata_missing
        );

        // omitted_enumerations
        let oe = &self.omitted_enumerations;
        let entries_json = oe
            .entries
            .iter()
            .map(|e| {
                format!(
                    "{{\"ply\": {}, \"alternative\": {}, \"omission_kind\": {}}}",
                    opt_usize_json(e.ply),
                    opt_str_json(e.alternative_usi.as_deref()),
                    json_str(e.omission_kind.as_str())
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            s,
            "  \"omitted_enumerations\": {{\"any_omitted\": {}, \"count\": {}, \"entries\": [{}]}},",
            oe.any_omitted, oe.count, entries_json
        );

        // budget_usage
        let _ = writeln!(
            s,
            "  \"budget_usage\": {},",
            budget_usage_to_json(&self.budget_usage)
        );

        // cache_telemetry
        let ct = &self.cache_telemetry;
        let _ = writeln!(
            s,
            "  \"cache_telemetry\": {{\"lookups\": {}, \"hits\": {}, \"misses\": {}, \"commit_mismatch_skips\": {}, \"upper_bound_rejected_for_exact\": {}, \"fast_session_skips\": {}}},",
            ct.lookups,
            ct.hits,
            ct.misses,
            ct.commit_mismatch_skips,
            ct.upper_bound_rejected_for_exact,
            ct.fast_session_skips
        );

        // plies (reuse v1 PlyAnalysis layout)
        s.push_str("  \"plies\": [\n");
        for (i, p) in self.plies.iter().enumerate() {
            let f = &p.facts;
            s.push_str("    {\n");
            let _ = writeln!(s, "      \"ply\": {},", f.ply);
            let _ = writeln!(s, "      \"move\": {},", json_str(&f.mv));
            let _ = writeln!(s, "      \"defender\": {},", f.defender);
            let _ = writeln!(
                s,
                "      \"codes\": [{}],",
                f.codes
                    .iter()
                    .map(|c| json_str(c))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let _ = writeln!(
                s,
                "      \"equal_length_variations\": {},",
                opt_usize_json(f.equal_length_variations)
            );
            if let Some(n) = f.futile_interpositions {
                let _ = writeln!(s, "      \"futile_interpositions\": {},", n);
            }
            match &f.alt {
                Some(a) => {
                    let _ = write!(
                        s,
                        "      \"alt\": {{\"alternatives\": {}, \"mating_alternatives\": {}, \"unknown_alternatives\": {}, \"decided\": {}, \"fast_budget\": {}, \"decider_pool\": {}, \"fast_nodes_used\": {}, \"decider_nodes_used\": {}",
                        a.alternatives,
                        a.mating_alternatives,
                        a.unknown_alternatives,
                        a.decided,
                        opt_u64_json(a.fast_budget),
                        opt_u64_json(a.decider_pool),
                        opt_u64_json(a.fast_nodes_used),
                        opt_u64_json(a.decider_nodes_used),
                    );
                    if !a.discrepancies.is_empty() {
                        s.push_str(", \"discrepancies\": [");
                        s.push_str(
                            &a.discrepancies
                                .iter()
                                .map(|d| match &d.kind {
                                    Some(k) => format!(
                                        "{{\"alternative\": {}, \"fast\": {}, \"decider\": {}, \"kind\": {}}}",
                                        json_str(&d.alternative),
                                        json_str(&d.fast),
                                        json_str(&d.decider),
                                        json_str(k)
                                    ),
                                    None => format!(
                                        "{{\"alternative\": {}, \"fast\": {}, \"decider\": {}}}",
                                        json_str(&d.alternative),
                                        json_str(&d.fast),
                                        json_str(&d.decider)
                                    ),
                                })
                                .collect::<Vec<_>>()
                                .join(", "),
                        );
                        s.push(']');
                    }
                    s.push_str("},\n");
                }
                None => s.push_str("      \"alt\": null,\n"),
            }
            if !f.variations.is_empty() {
                s.push_str("      \"variations\": [");
                s.push_str(
                    &f.variations
                        .iter()
                        .map(|v| {
                            format!(
                                "{{\"alternative\": {}, \"line\": [{}], \"nominal_plies\": {}}}",
                                json_str(&v.alternative),
                                v.line
                                    .iter()
                                    .map(|m| json_str(m))
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                v.nominal_plies
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                s.push_str("],\n");
            }
            s.push_str("      \"interpretation\": [");
            s.push_str(
                &p.interpretation
                    .iter()
                    .map(|it| {
                        format!(
                            "{{\"name\": {}, \"observation\": {}}}",
                            json_str(&it.name),
                            json_str(&it.observation)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            s.push_str("]\n    }");
            if i + 1 < self.plies.len() {
                s.push(',');
            }
            s.push('\n');
        }
        s.push_str("  ],\n");

        // causal_claims
        s.push_str("  \"causal_claims\": [");
        s.push_str(
            &self
                .causal_claims
                .iter()
                .map(|c| {
                    format!(
                        "{{\"claim\": {}, \"plies\": [{}], \"backing\": \"{}\"}}",
                        json_str(&c.claim),
                        c.plies
                            .iter()
                            .map(|p| p.to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                        c.backing.as_str()
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
        s.push(']');

        if let Some(structure) = &self.structure {
            s.push_str(",\n  \"structure\": ");
            s.push_str(&structure.to_json());
        }
        if !self.counterfactuals.is_empty() {
            s.push_str(",\n  \"counterfactuals\": [");
            s.push_str(
                &self
                    .counterfactuals
                    .iter()
                    .map(|cf| cf.to_json())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            s.push(']');
        }
        s.push_str("\n}\n");
        s
    }
}

fn opt_usize_json(v: Option<usize>) -> String {
    v.map(|n| n.to_string())
        .unwrap_or_else(|| "null".to_string())
}

fn opt_u64_json(v: Option<u64>) -> String {
    v.map(|n| n.to_string())
        .unwrap_or_else(|| "null".to_string())
}

fn opt_str_json(v: Option<&str>) -> String {
    v.map(json_str).unwrap_or_else(|| "null".to_string())
}

fn budget_usage_to_json(u: &BudgetUsage) -> String {
    format!(
        "{{\"fast_nodes_used\": {}, \"decider_nodes_used\": {}, \"exact_leaves_used\": {}, \"exact_nodes_used\": {}, \"solver_nodes_used\": {}, \"elapsed_ms\": {}}}",
        u.fast_nodes_used,
        u.decider_nodes_used,
        u.exact_leaves_used,
        u.exact_nodes_used,
        u.solver_nodes_used,
        u.elapsed_ms
    )
}

fn reason_to_json(r: &UndeterminedReason) -> String {
    match r {
        UndeterminedReason::BudgetExhausted {
            resource,
            limit,
            used,
        } => format!(
            "{{\"kind\": \"budget_exhausted\", \"resource\": {}, \"limit\": {}, \"used\": {}}}",
            json_str(resource.as_str()),
            limit,
            used
        ),
        UndeterminedReason::TimeLimitReached {
            limit_ms,
            elapsed_ms,
        } => format!(
            "{{\"kind\": \"time_limit_reached\", \"limit_ms\": {}, \"elapsed_ms\": {}}}",
            limit_ms, elapsed_ms
        ),
        UndeterminedReason::EnumerationOmitted { omission_kind } => format!(
            "{{\"kind\": \"enumeration_omitted\", \"omission_kind\": {}}}",
            json_str(omission_kind.as_str())
        ),
        UndeterminedReason::SearchIncomplete { cause } => format!(
            "{{\"kind\": \"search_incomplete\", \"cause\": {}}}",
            json_str(cause.as_str())
        ),
        UndeterminedReason::BoundaryOpen {
            lower_bound,
            upper_bound,
            gap_detail,
        } => format!(
            "{{\"kind\": \"boundary_open\", \"lower_bound\": {}, \"upper_bound\": {}, \"gap_detail\": {}}}",
            opt_usize_json(*lower_bound),
            opt_usize_json(*upper_bound),
            json_str(gap_detail)
        ),
        UndeterminedReason::IndependentVerificationPending {
            backing_kind,
            detail,
        } => format!(
            "{{\"kind\": \"independent_verification_pending\", \"backing_kind\": {}, \"detail\": {}}}",
            json_str(backing_kind.as_str()),
            json_str(detail)
        ),
        UndeterminedReason::ConventionPolicyUndetermined { policy_name } => format!(
            "{{\"kind\": \"convention_policy_undetermined\", \"policy_name\": {}}}",
            json_str(policy_name)
        ),
        UndeterminedReason::LegacyMetadataMissing { missing_fields } => format!(
            "{{\"kind\": \"legacy_metadata_missing\", \"missing_fields\": [{}]}}",
            missing_fields
                .iter()
                .map(|f| json_str(f))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn pruning_proof_to_json(p: &SoundPruningProof) -> String {
    match p {
        SoundPruningProof::UpperBoundStrictlyBelowTarget {
            target_total,
            proven_bound_strict,
            proof_dag_nodes,
            proof_dag_cert_id,
        } => format!(
            "{{\"pruning_kind\": {}, \"target_total\": {}, \"proven_bound_strict\": {}, \"proof_dag_nodes\": {}, \"proof_dag_cert_id\": {}}}",
            json_str(p.kind_str()),
            target_total,
            proven_bound_strict,
            proof_dag_nodes,
            json_str(proof_dag_cert_id)
        ),
        SoundPruningProof::FloorAttained {
            floor,
            witness_line_usi,
        } => format!(
            "{{\"pruning_kind\": {}, \"floor\": {}, \"witness_line_usi\": [{}]}}",
            json_str(p.kind_str()),
            floor,
            witness_line_usi
                .iter()
                .map(|m| json_str(m))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        SoundPruningProof::FutileInterpositionDominated {
            capture_move_usi,
            witness_line_usi,
            shortened_composed_plies,
        } => format!(
            "{{\"pruning_kind\": {}, \"capture_move_usi\": {}, \"witness_line_usi\": [{}], \"shortened_composed_plies\": {}}}",
            json_str(p.kind_str()),
            json_str(capture_move_usi),
            witness_line_usi
                .iter()
                .map(|m| json_str(m))
                .collect::<Vec<_>>()
                .join(", "),
            shortened_composed_plies
        ),
        SoundPruningProof::TwoSidedBoundClosed {
            exact_composed_plies,
            upper_cert_id,
            lower_cert_id,
        } => format!(
            "{{\"pruning_kind\": {}, \"exact_composed_plies\": {}, \"upper_cert_id\": {}, \"lower_cert_id\": {}}}",
            json_str(p.kind_str()),
            exact_composed_plies,
            json_str(upper_cert_id),
            json_str(lower_cert_id)
        ),
        SoundPruningProof::UnboundedDisproofCertified { disproof_cert_id } => format!(
            "{{\"pruning_kind\": {}, \"disproof_cert_id\": {}}}",
            json_str(p.kind_str()),
            json_str(disproof_cert_id)
        ),
    }
}

fn artifact_to_json(a: &EvidenceArtifact) -> String {
    match a {
        EvidenceArtifact::WitnessLine {
            ply,
            alternative,
            line_usi,
            composed_plies,
        } => format!(
            "{{\"artifact_kind\": {}, \"ply\": {}, \"alternative\": {}, \"line_usi\": [{}], \"composed_plies\": {}}}",
            json_str(a.kind_str()),
            ply,
            opt_str_json(alternative.as_deref()),
            line_usi
                .iter()
                .map(|m| json_str(m))
                .collect::<Vec<_>>()
                .join(", "),
            composed_plies
        ),
        EvidenceArtifact::Counterexample {
            defect,
            ply,
            mv_usi,
            witness_line_usi,
            composed_bound,
        } => {
            let wjson = match witness_line_usi {
                Some(w) => format!(
                    "[{}]",
                    w.iter()
                        .map(|m| json_str(m))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                None => "null".to_string(),
            };
            format!(
                "{{\"artifact_kind\": {}, \"defect\": {}, \"ply\": {}, \"mv_usi\": {}, \"witness_line_usi\": {}, \"composed_bound\": {}}}",
                json_str(a.kind_str()),
                json_str(defect.as_str()),
                opt_usize_json(*ply),
                opt_str_json(mv_usi.as_deref()),
                wjson,
                opt_usize_json(*composed_bound)
            )
        }
        EvidenceArtifact::Certificate {
            cert_id,
            node_count,
            proven_bound_strict,
        } => format!(
            "{{\"artifact_kind\": {}, \"cert_id\": {}, \"node_count\": {}, \"proven_bound_strict\": {}}}",
            json_str(a.kind_str()),
            json_str(cert_id),
            node_count,
            opt_usize_json(*proven_bound_strict)
        ),
        EvidenceArtifact::SoundPruningProof(p) => format!(
            "{{\"artifact_kind\": {}, \"proof\": {}}}",
            json_str(a.kind_str()),
            pruning_proof_to_json(p)
        ),
        EvidenceArtifact::DeciderSummary {
            ply,
            checked_count,
            decider_mode,
        } => format!(
            "{{\"artifact_kind\": {}, \"ply\": {}, \"checked_count\": {}, \"decider_mode\": {}}}",
            json_str(a.kind_str()),
            opt_usize_json(*ply),
            checked_count,
            json_str(decider_mode)
        ),
    }
}

fn evidence_to_json(ev: &EvidenceRef) -> String {
    format!(
        "{{\"kind\": {}, \"independently_verified\": {}, \"artifact\": {}, \"provenance\": {{\"tool_commit\": {}, \"ruleset_label\": {}, \"mudaai_model\": {}}}}}",
        json_str(ev.kind.as_str()),
        ev.independently_verified,
        artifact_to_json(&ev.artifact),
        json_str(&ev.provenance.tool_commit),
        json_str(&ev.provenance.ruleset_label),
        json_str(&ev.provenance.mudaai_model)
    )
}

fn verdict_to_json(v: &PropositionVerdict) -> String {
    match v {
        PropositionVerdict::ConfirmedPresent { evidence }
        | PropositionVerdict::ConfirmedAbsent { evidence } => format!(
            "{{\"state\": {}, \"evidence\": {}}}",
            json_str(v.state_str()),
            evidence_to_json(evidence)
        ),
        PropositionVerdict::Undetermined(info) => format!(
            "{{\"state\": \"undetermined\", \"reason\": {}, \"partial_lower_bound\": {}, \"partial_upper_bound\": {}, \"detail\": {}}}",
            reason_to_json(&info.reason),
            opt_usize_json(info.partial_lower_bound),
            opt_usize_json(info.partial_upper_bound),
            json_str(&info.detail)
        ),
    }
}

fn branch_judgment_to_json(bj: &BranchJudgment) -> String {
    format!(
        "{{\"ply\": {}, \"defender\": {}, \"alternative\": {}, \"proposition\": {}, \"threshold\": {}, \"verdict\": {}, \"composed_length_bounds\": {{\"lower\": {}, \"upper\": {}}}, \"usage\": {}}}",
        bj.ply,
        bj.defender,
        json_str(&bj.alternative_usi),
        json_str(bj.proposition.kind_str()),
        opt_usize_json(bj.proposition.threshold()),
        verdict_to_json(&bj.verdict),
        opt_usize_json(bj.composed_length_bounds.lower),
        opt_usize_json(bj.composed_length_bounds.upper),
        budget_usage_to_json(&bj.usage)
    )
}

// ============================================================================
// Minimal std-only JSON parser for v1 -> v2 conservative migration
// ============================================================================

#[derive(Debug, Clone)]
enum JsonVal {
    Null,
    Bool(bool),
    Int(i64),
    Float,
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
}

impl JsonVal {
    fn as_obj(&self) -> Option<&[(String, JsonVal)]> {
        match self {
            Self::Obj(v) => Some(v),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&JsonVal> {
        self.as_obj()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Int(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        }
    }

    fn as_usize(&self) -> Option<usize> {
        self.as_u64().and_then(|n| usize::try_from(n).ok())
    }

    fn as_arr(&self) -> Option<&[JsonVal]> {
        match self {
            Self::Arr(v) => Some(v),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_val(&mut self) -> Result<JsonVal, String> {
        match self.peek() {
            Some(b'n') => self.parse_lit(b"null", JsonVal::Null),
            Some(b't') => self.parse_lit(b"true", JsonVal::Bool(true)),
            Some(b'f') => self.parse_lit(b"false", JsonVal::Bool(false)),
            Some(b'"') => Ok(JsonVal::Str(self.parse_str()?)),
            Some(b'[') => self.parse_arr(),
            Some(b'{') => self.parse_obj(),
            Some(b'-' | b'0'..=b'9') => self.parse_num(),
            Some(c) => Err(format!("unexpected byte '{}' at {}", c as char, self.pos)),
            None => Err("unexpected EOF".to_string()),
        }
    }

    fn parse_lit(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("invalid literal at {}", self.pos))
        }
    }

    fn parse_str(&mut self) -> Result<String, String> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(format!("expected '\"' at {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "unterminated escape".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'u' => {
                        let hex = std::str::from_utf8(
                            self.bytes
                                .get(self.pos..self.pos + 4)
                                .ok_or_else(|| "short unicode escape".to_string())?,
                        )
                        .map_err(|_| "invalid utf8 in escape".to_string())?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| "invalid hex in \\u escape".to_string())?;
                        self.pos += 4;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                    other => return Err(format!("unknown escape \\{}", other as char)),
                }
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "invalid utf8 in JSON string".to_string())?;
                let ch = rest
                    .chars()
                    .next()
                    .ok_or_else(|| "unterminated string".to_string())?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated string".to_string())
    }

    fn parse_num(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'0'..=b'9' => self.pos += 1,
                b'.' | b'e' | b'E' | b'+' | b'-' => {
                    is_float = true;
                    self.pos += 1;
                }
                _ => break,
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid utf8 number".to_string())?;
        if is_float {
            Ok(JsonVal::Float)
        } else {
            let n = slice
                .parse::<i64>()
                .map_err(|_| format!("invalid int {slice}"))?;
            Ok(JsonVal::Int(n))
        }
    }

    fn parse_arr(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Arr(items));
        }
        loop {
            items.push(self.parse_val()?);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at {}", self.pos)),
            }
        }
    }

    fn parse_obj(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Obj(entries));
        }
        loop {
            self.skip_ws();
            let k = self.parse_str()?;
            match self.peek() {
                Some(b':') => self.pos += 1,
                _ => return Err(format!("expected ':' at {}", self.pos)),
            }
            let v = self.parse_val()?;
            entries.push((k, v));
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Obj(entries));
                }
                _ => return Err(format!("expected ',' or '}}' at {}", self.pos)),
            }
        }
    }
}

fn parse_v1_record_json(input: &str) -> Result<AnalysisRecord, String> {
    let mut parser = JsonParser::new(input);
    let root = parser.parse_val()?;
    let schema_version = root
        .get("schema_version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing schema_version".to_string())? as u32;
    if schema_version != 1 {
        return Err(format!(
            "expected v1 record, got schema_version={schema_version}"
        ));
    }
    let work_id = root
        .get("work_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing work_id".to_string())?
        .to_string();
    let tool_commit_str = root
        .get("tool_commit")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing tool_commit".to_string())?
        .to_string();
    let line = root
        .get("line")
        .and_then(|v| v.as_arr())
        .ok_or_else(|| "missing line".to_string())?
        .iter()
        .map(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .ok_or_else(|| "line element must be string".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let outcome = match root.get("outcome").and_then(|v| v.as_str()) {
        Some("complete") => SakuiOutcome::Complete,
        Some("incomplete") => SakuiOutcome::Incomplete,
        Some("unknown") => SakuiOutcome::Unknown,
        other => return Err(format!("invalid outcome: {other:?}")),
    };
    let plies_arr = root
        .get("plies")
        .and_then(|v| v.as_arr())
        .ok_or_else(|| "missing plies".to_string())?;
    let mut plies = Vec::with_capacity(plies_arr.len());
    for p in plies_arr {
        let ply = p
            .get("ply")
            .and_then(|v| v.as_usize())
            .ok_or_else(|| "missing ply".to_string())?;
        let mv = p
            .get("move")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing move".to_string())?
            .to_string();
        let defender = p
            .get("defender")
            .and_then(|v| v.as_bool())
            .ok_or_else(|| "missing defender".to_string())?;
        let codes = p
            .get("codes")
            .and_then(|v| v.as_arr())
            .ok_or_else(|| "missing codes".to_string())?
            .iter()
            .filter_map(|c| c.as_str().map(|s| s.to_string()))
            .collect();
        let equal_length_variations = p.get("equal_length_variations").and_then(|v| v.as_usize());
        let futile_interpositions = p.get("futile_interpositions").and_then(|v| v.as_usize());
        let alt = match p.get("alt") {
            Some(a) if a.as_obj().is_some() => {
                let discrepancies = a
                    .get("discrepancies")
                    .and_then(|d| d.as_arr())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|d| {
                                Some(AltDiscrepancySummary {
                                    alternative: d.get("alternative")?.as_str()?.to_string(),
                                    fast: d.get("fast")?.as_str()?.to_string(),
                                    decider: d.get("decider")?.as_str()?.to_string(),
                                    kind: d
                                        .get("kind")
                                        .and_then(|k| k.as_str())
                                        .map(|s| s.to_string()),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some(AltSummary {
                    alternatives: a
                        .get("alternatives")
                        .and_then(|v| v.as_usize())
                        .ok_or_else(|| "missing alt.alternatives".to_string())?,
                    mating_alternatives: a
                        .get("mating_alternatives")
                        .and_then(|v| v.as_usize())
                        .ok_or_else(|| "missing alt.mating_alternatives".to_string())?,
                    unknown_alternatives: a
                        .get("unknown_alternatives")
                        .and_then(|v| v.as_usize())
                        .ok_or_else(|| "missing alt.unknown_alternatives".to_string())?,
                    decided: a
                        .get("decided")
                        .and_then(|v| v.as_bool())
                        .ok_or_else(|| "missing alt.decided".to_string())?,
                    fast_budget: a.get("fast_budget").and_then(|v| v.as_u64()),
                    decider_pool: a.get("decider_pool").and_then(|v| v.as_u64()),
                    fast_nodes_used: a.get("fast_nodes_used").and_then(|v| v.as_u64()),
                    decider_nodes_used: a.get("decider_nodes_used").and_then(|v| v.as_u64()),
                    discrepancies,
                })
            }
            _ => None,
        };
        let variations = p
            .get("variations")
            .and_then(|v| v.as_arr())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        let vline = v
                            .get("line")?
                            .as_arr()?
                            .iter()
                            .filter_map(|m| m.as_str().map(|s| s.to_string()))
                            .collect();
                        Some(VariationLine {
                            alternative: v.get("alternative")?.as_str()?.to_string(),
                            line: vline,
                            nominal_plies: v.get("nominal_plies")?.as_usize()?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let interpretation = p
            .get("interpretation")
            .and_then(|v| v.as_arr())
            .map(|arr| {
                arr.iter()
                    .filter_map(|it| {
                        Some(Interpretation {
                            name: it.get("name")?.as_str()?.to_string(),
                            observation: it.get("observation")?.as_str()?.to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        plies.push(PlyAnalysis {
            facts: PlyFacts {
                ply,
                mv,
                defender,
                codes,
                equal_length_variations,
                futile_interpositions,
                alt,
                variations,
            },
            interpretation,
        });
    }
    let causal_claims = root
        .get("causal_claims")
        .and_then(|v| v.as_arr())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let backing = match c.get("backing")?.as_str()? {
                        "decider_complete" => BackingKind::DeciderComplete,
                        "full_enumeration" => BackingKind::FullEnumeration,
                        "shortest_certified" => BackingKind::ShortestCertified,
                        "scan_fact" => BackingKind::ScanFact,
                        "certification_info" => BackingKind::CertificationInfo,
                        _ => return None,
                    };
                    let cplies = c
                        .get("plies")?
                        .as_arr()?
                        .iter()
                        .filter_map(|x| x.as_usize())
                        .collect();
                    Some(CausalClaim {
                        claim: c.get("claim")?.as_str()?.to_string(),
                        plies: cplies,
                        backing,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let undecided = root
        .get("undecided")
        .and_then(|v| v.as_arr())
        .map(|arr| {
            arr.iter()
                .filter_map(|u| {
                    Some(UndecidedItem {
                        ply: u.get("ply").and_then(|v| v.as_usize()),
                        scope: u.get("scope")?.as_str()?.to_string(),
                        detail: u.get("detail")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(AnalysisRecord {
        schema_version,
        work_id,
        tool_commit: tool_commit_str,
        line,
        outcome,
        plies,
        causal_claims,
        undecided,
        structure: None,
        counterfactuals: Vec::new(),
    })
}
