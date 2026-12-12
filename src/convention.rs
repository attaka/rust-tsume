//! Versioned composition convention rulesets and separated mate-length
//! reporting (REQ-003).
//!
//! This module is intentionally decoupled from search (`dfpn`, `tt_dfpn`,
//! `solver`, `shortest`): search proves mates under strict all-legal rules,
//! whereas composition evaluation interprets detection facts (such as
//! same-length surplus hand or variable-length defences) under an explicit,
//! versioned [`ConventionRuleset`].
//!
//! Key invariants (REQ-003 & cross-cutting design principles):
//! 1. Three length concepts are kept strictly separate:
//!    - [`LengthKind::StrictRedundant`] (`D_strict`): all legal defences,
//!      including futile interpositions.
//!    - [`LengthKind::MudaaiExcluded`]: operational length after removing
//!      futile interposition pairs from the verified line.
//!    - [`LengthKind::CompositionEvaluated`]: composition-evaluated length
//!      under a versioned [`ConventionRuleset`].
//! 2. Every length carries an explicit [`ClaimKind`], applied semantics/rule,
//!    certified [`LengthBounds`] (lower / upper), [`CertificationStatus`], and
//!    an optional [`CertificateRef`] pointing to the verifying certificate.
//!    Operational derivations are never promoted to certified bounds, and
//!    `LengthBreakdown::from_derived` is `pub(crate)` so external callers
//!    cannot forge certificate-backed measurements.
//! 3. Variable-length defence acceptance criteria (`変長`) remain undetermined
//!    by default ([`VariableLengthPolicy::Undetermined`]): undecided
//!    convention details are never silently elevated to a default specification.
//! 4. Main-line surplus hand (`本手順駒余り`, always `Defect::SurplusHand`) is
//!    kept distinct from same-length alternative surplus hand (`同手数駒余り`,
//!    governed by [`SameLengthSurplusPolicy`]).
//! 5. Composer intent is never asserted from the board alone
//!    ([`AuthorIntentPolicy::BoardOnlyNeverAssertsIntent`]).

use std::fmt;

/// Identifier of the strict all-legal semantics used for `D_strict`.
pub const STRICT_SEMANTICS_RULE: &str = "strict-all-legal@v1";

/// Identifier of completed bounded basic-model `(n, r)` minimax refinement
/// (`refine_nr_line` / `eval_nr_rec` / `exact_memo`), kept separate from
/// independent `verify_proof_dag_covering` certification.
pub const STRICT_REFINEMENT_RULE: &str = "bounded-nr-minimax-refinement@v1";

/// Identifier of the operational PV mudaai-filter derivation.
pub const MUDAAI_OPERATIONAL_RULE: &str = "mudaai-filter-pv@operational";

/// Policy for same-length alternative surplus attacker hand (`同手数駒余り`),
/// distinct from main-line surplus hand (`本手順駒余り`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SameLengthSurplusPolicy {
    /// Same-length alternative surplus mates are classified as a defect.
    Defect,
    /// Same-length alternative surplus mates are recorded as a convention note
    /// rather than a defect.
    AllowedNote,
    /// Policy is not decided; surfaced as an undetermined convention note.
    Undetermined,
}

impl SameLengthSurplusPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Defect => "defect",
            Self::AllowedNote => "allowed_note",
            Self::Undetermined => "undetermined",
        }
    }
}

/// Policy for variable-length defences (`変長`: a defender variation mating
/// longer than the main line).
///
/// Per REQ-003, the exact acceptance criteria for variable-length defences are
/// still undetermined, so [`ConventionRuleset::DEFAULT`] sets this to
/// [`VariableLengthPolicy::Undetermined`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableLengthPolicy {
    /// Acceptance criteria are undetermined (REQ-003 default).
    Undetermined,
    /// Any proven variable-length defence is classified as a defect.
    Defect,
    /// Variable-length defences are recorded as a note rather than a defect.
    AllowedNote,
}

impl VariableLengthPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Undetermined => "undetermined",
            Self::Defect => "defect",
            Self::AllowedNote => "allowed_note",
        }
    }
}

/// Policy governing claims about composer intent (`作者の意図`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorIntentPolicy {
    /// Composer intent is never asserted from the board position alone
    /// (REQ-003 invariant). Any derived line is an operational candidate.
    BoardOnlyNeverAssertsIntent,
}

impl AuthorIntentPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BoardOnlyNeverAssertsIntent => "board_only_never_asserts_intent",
        }
    }

    /// Whether this policy ever asserts composer intent from board alone.
    /// Always `false` under REQ-003.
    pub const fn asserts_intent(self) -> bool {
        match self {
            Self::BoardOnlyNeverAssertsIntent => false,
        }
    }
}

/// Policy governing attacker uniqueness `Unique_R(x)` across `P_star^A` (#222 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UniquenessPolicy {
    /// Default convention `R_0` (#222 §5, 2026-12-08):
    /// `Unique_{R_0}(x) <=> (N >= 3 && d(x) == 1) || (|C(x)/~_x| == 1)`,
    /// with `Extra_{R_0} == true`.
    /// Allows final-move yozume (`d(x) == 1`) for `N >= 3`, while disallowing
    /// it for 1-ply problems (`N == 1`).
    R0,
    /// Strict convention `R_strict` (legacy `R_0`):
    /// `Unique_{R_strict}(x) <=> |C(x)/~_x| == 1`.
    /// Treats final-move yozume as a defect at every length.
    RStrict,
}

impl UniquenessPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::R0 => "r0",
            Self::RStrict => "r_strict",
        }
    }

    /// Evaluate `Unique_R(x)` (#222 §5) given total mate length `total_plies`
    /// (`N`), remaining mate length `remaining_plies` (`d(x)`), and the number
    /// of `~_x`-equivalence classes of forced-mate checking moves
    /// `distinct_mate_classes` (`|C(x)/~_x|`).
    pub const fn is_unique(
        self,
        total_plies: usize,
        remaining_plies: usize,
        distinct_mate_classes: usize,
    ) -> bool {
        match self {
            Self::R0 => (total_plies >= 3 && remaining_plies == 1) || distinct_mate_classes == 1,
            Self::RStrict => distinct_mate_classes == 1,
        }
    }
}

/// Policy governing equal-length defender variations (`変同`,
/// `DefenderUniqueness::NotUnique`) under an explicit convention (#222 §5).
///
/// Under default convention `R_0` (`Extra_{R_0} == true`), equal-length
/// defender variations are recorded as a detection fact (`AllowedNote`) and do
/// not break completeness. An individual convention may opt into `Defect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonLimitedDefencePolicy {
    /// Record equal-length defender variations as a detection fact / note
    /// rather than a defect (`Extra_{R_0} == true`).
    AllowedNote,
    /// Classify proven equal-length defender variations as
    /// `Defect::NonLimitedDefence`.
    Defect,
}

impl NonLimitedDefencePolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AllowedNote => "allowed_note",
            Self::Defect => "defect",
        }
    }
}

/// Versioned composition convention ruleset, separated from search (REQ-003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConventionRuleset {
    /// Stable ruleset identifier.
    pub id: &'static str,
    /// Semantic version string of this convention ruleset.
    pub version: &'static str,
    /// How attacker uniqueness `Unique_R(x)` is evaluated (#222 §5).
    pub uniqueness: UniquenessPolicy,
    /// How equal-length defender variations (`変同`) are evaluated (#222 §5).
    pub non_limited_defence: NonLimitedDefencePolicy,
    /// How same-length alternative surplus hand (`同手数駒余り`) is evaluated.
    pub same_length_surplus_hand: SameLengthSurplusPolicy,
    /// How variable-length defence (`変長`) is evaluated.
    pub variable_length_defence: VariableLengthPolicy,
    /// Policy for composer-intent claims.
    pub author_intent: AuthorIntentPolicy,
}

impl ConventionRuleset {
    /// Default ruleset aligned with #222 §5 `R_0` (`Extra_{R_0} == true`):
    /// - Attacker uniqueness follows `R_0`: final-move yozume (`d(x) == 1`) is
    ///   allowed for `N >= 3` and disallowed for `N == 1`.
    /// - Equal-length defender variations (`変同`) and same-length alternative
    ///   surplus hand (`同手数駒余り`) are detection facts (`AllowedNote`), not
    ///   defects (`Extra_{R_0} == true`). Main-line surplus hand (`本手順駒余り`,
    ///   i.e., `V(x_0) != (N, 1)`) remains `Defect::SurplusHand`.
    /// - Variable-length defence criteria remain `Undetermined` (not promoted
    ///   to an arbitrary default).
    /// - Composer intent is never asserted from the board alone.
    pub const DEFAULT: Self = Self {
        id: "tsume-convention-default",
        version: "0.1.0-draft",
        uniqueness: UniquenessPolicy::R0,
        non_limited_defence: NonLimitedDefencePolicy::AllowedNote,
        same_length_surplus_hand: SameLengthSurplusPolicy::AllowedNote,
        variable_length_defence: VariableLengthPolicy::Undetermined,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
    };

    /// Strict attacker-uniqueness ruleset (`R_strict`, legacy `R_0`): identical
    /// to `DEFAULT` except that final-move yozume (`d(x) == 1`) is also
    /// classified as `Defect::SideSolution` for `N >= 3`.
    pub const STRICT: Self = Self {
        id: "tsume-convention-strict",
        version: "0.1.0-draft",
        uniqueness: UniquenessPolicy::RStrict,
        non_limited_defence: NonLimitedDefencePolicy::AllowedNote,
        same_length_surplus_hand: SameLengthSurplusPolicy::AllowedNote,
        variable_length_defence: VariableLengthPolicy::Undetermined,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
    };

    /// Individual ruleset (`Extra_R` opt-in) that additionally classifies
    /// equal-length defender variations (`変同`) and same-length alternative
    /// surplus hand (`同手数駒余り`) as defects.
    pub const STRICT_DEFENDER: Self = Self {
        id: "tsume-convention-strict-defender",
        version: "0.1.0-draft",
        uniqueness: UniquenessPolicy::R0,
        non_limited_defence: NonLimitedDefencePolicy::Defect,
        same_length_surplus_hand: SameLengthSurplusPolicy::Defect,
        variable_length_defence: VariableLengthPolicy::Undetermined,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
    };

    /// Alternate ruleset that records same-length alternative surplus hand
    /// (`同手数駒余り`) as a note rather than a defect, while keeping main-line
    /// surplus hand as a defect, variable-length criteria undetermined, and
    /// never asserting author intent from the board alone.
    pub const SURPLUS_ALLOWED_NOTE: Self = Self {
        id: "tsume-convention-surplus-note",
        version: "0.1.0-draft",
        uniqueness: UniquenessPolicy::R0,
        non_limited_defence: NonLimitedDefencePolicy::AllowedNote,
        same_length_surplus_hand: SameLengthSurplusPolicy::AllowedNote,
        variable_length_defence: VariableLengthPolicy::Undetermined,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
    };

    /// Canonical versioned label `<id>@<version>`.
    pub fn label(&self) -> String {
        format!("{}@{}", self.id, self.version)
    }

    /// True if any policy in this ruleset is still undetermined.
    pub const fn has_undetermined_policy(&self) -> bool {
        matches!(
            self.same_length_surplus_hand,
            SameLengthSurplusPolicy::Undetermined
        ) || matches!(
            self.variable_length_defence,
            VariableLengthPolicy::Undetermined
        )
    }
}

impl Default for ConventionRuleset {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl fmt::Display for ConventionRuleset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}@{} (uniqueness={}, non_limited_defence={}, same_length_surplus={}, variable_length={}, author_intent={})",
            self.id,
            self.version,
            self.uniqueness.as_str(),
            self.non_limited_defence.as_str(),
            self.same_length_surplus_hand.as_str(),
            self.variable_length_defence.as_str(),
            self.author_intent.as_str(),
        )
    }
}

/// Which of the separated REQ-003 length definitions a [`LengthMeasurement`]
/// represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LengthKind {
    /// Strict redundant length under all legal evasions (`D_strict`), backed by
    /// the independently verified covering `ProofDag`.
    StrictRedundant,
    /// Strict basic-model `(n, r)` refined bound from `exact_memo`, reported
    /// separately from the independently verified covering `ProofDag` bound
    /// and never marked independently certified without re-certification.
    StrictRefined,
    /// Mudaai-excluded length (futile interposition pairs removed).
    MudaaiExcluded,
    /// Composition-evaluated length under a versioned [`ConventionRuleset`].
    CompositionEvaluated,
}

impl LengthKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StrictRedundant => "strict_redundant",
            Self::StrictRefined => "strict_refined",
            Self::MudaaiExcluded => "mudaai_excluded",
            Self::CompositionEvaluated => "composition_evaluated",
        }
    }
}

/// Explicit mathematical/operational claim type attached to a length record
/// (cross-cutting principle: include claim kind in every result).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimKind {
    /// Exact strict forced-mate length (lower == upper independently proved).
    StrictMateExact,
    /// Strict forced-mate upper bound backed solely by an independently
    /// verified covering `ProofDag` (`CertificateRef::certified_upper_bound`).
    StrictMateUpperBound,
    /// Strict forced-mate bound established by completed bounded `(n, r)`
    /// minimax refinement (`exact_memo`), kept separate from independent
    /// `ProofDag` certification (`RefinedNotIndependentlyCertified`).
    StrictRefinedBound,
    /// Operational PV mudaai-filtered length (not independently certified).
    OperationalMudaaiLength,
    /// Operational composition-evaluated candidate length under a convention
    /// ruleset (not independently certified).
    CompositionEvaluatedCandidate,
    /// No claim established.
    Unknown,
}

impl ClaimKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StrictMateExact => "strict_mate_exact",
            Self::StrictMateUpperBound => "strict_mate_upper_bound",
            Self::StrictRefinedBound => "strict_refined_bound",
            Self::OperationalMudaaiLength => "operational_mudaai_length",
            Self::CompositionEvaluatedCandidate => "composition_evaluated_candidate",
            Self::Unknown => "unknown",
        }
    }
}

/// Reference to the independent certificate metadata attached to a certified
/// strict measurement.
///
/// Records the independently verified covering `ProofDag` (`verify_proof_dag_covering`),
/// its node count (certificate identification metadata, not a ply bound), and
/// the machine-readable upper bound [`CertificateRef::certified_upper_bound`]
/// directly certified by `verifier`. Any tighter value produced solely by
/// bounded `(n, r)` refinement (`exact_memo`) is NOT attributed to this
/// `CertificateRef` and is reported separately in
/// [`LengthBreakdown::strict_refined`] with
/// [`CertificationStatus::RefinedNotIndependentlyCertified`].
///
/// `#[non_exhaustive]` prevents external crates from forging a `CertificateRef`
/// via struct-literal construction.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CertificateRef {
    /// Independent verifier that accepted the certificate.
    pub verifier: &'static str,
    /// Number of nodes in the verified covering `ProofDag` (certificate
    /// identification metadata, not a mate-length bound).
    pub proof_dag_nodes: usize,
    /// Strict forced-mate upper bound directly certified by `verifier`.
    pub certified_upper_bound: usize,
}

impl CertificateRef {
    pub(crate) const fn covering_proof_dag(
        proof_dag_nodes: usize,
        certified_upper_bound: usize,
    ) -> Self {
        Self {
            verifier: "verify_proof_dag_covering",
            proof_dag_nodes,
            certified_upper_bound,
        }
    }

    /// Machine-readable strict forced-mate upper bound directly certified by
    /// `verifier`.
    pub const fn certified_upper_bound(&self) -> usize {
        self.certified_upper_bound
    }
}

impl fmt::Display for CertificateRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}(nodes={}, upper_bound={})",
            self.verifier, self.proof_dag_nodes, self.certified_upper_bound
        )
    }
}

/// Certified lower and upper bounds on a mate length (`None` = uncertified /
/// unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LengthBounds {
    pub lower: Option<usize>,
    pub upper: Option<usize>,
}

impl LengthBounds {
    /// Both lower and upper bounds proven equal to `n`.
    pub const fn exact(n: usize) -> Self {
        Self {
            lower: Some(n),
            upper: Some(n),
        }
    }

    /// Only an upper bound `n` is certified; the lower bound is not certified.
    pub const fn upper_only(n: usize) -> Self {
        Self {
            lower: None,
            upper: Some(n),
        }
    }

    /// Neither bound is certified.
    pub const fn unknown() -> Self {
        Self {
            lower: None,
            upper: None,
        }
    }

    /// True iff both bounds are present and equal.
    pub const fn is_exact(self) -> bool {
        matches!((self.lower, self.upper), (Some(l), Some(u)) if l == u)
    }
}

impl fmt::Display for LengthBounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.lower, self.upper) {
            (Some(l), Some(u)) => write!(f, "[{l}, {u}]"),
            (Some(l), None) => write!(f, "[{l}, ?]"),
            (None, Some(u)) => write!(f, "[?, {u}]"),
            (None, None) => write!(f, "[?, ?]"),
        }
    }
}

/// Independent certification status of a [`LengthMeasurement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificationStatus {
    /// Both lower and upper bounds are independently certified equal.
    CertifiedExact,
    /// The upper bound is independently certified (e.g., via a verified
    /// covering `ProofDag`), while the lower bound is not independently
    /// certified equal.
    CertifiedUpperBound,
    /// Bound established by completed bounded `(n, r)` minimax refinement
    /// (`exact_memo`), NOT independently certified via a covering `ProofDag`.
    RefinedNotIndependentlyCertified,
    /// Operational derivation only; not independently certified.
    Uncertified,
    /// Value could not be determined (e.g. no mate proven).
    Unknown,
}

impl CertificationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CertifiedExact => "certified_exact",
            Self::CertifiedUpperBound => "certified_upper_bound",
            Self::RefinedNotIndependentlyCertified => "refined_not_independently_certified",
            Self::Uncertified => "uncertified",
            Self::Unknown => "unknown",
        }
    }

    /// True iff at least an upper bound is backed by independent certification.
    pub const fn is_certified(self) -> bool {
        matches!(self, Self::CertifiedExact | Self::CertifiedUpperBound)
    }
}

/// Reason explaining why a composition-convention candidate line is not
/// certified or remains undetermined (Issue #233 Stage 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateStatusReason {
    /// Basic-model `(n, r)` refinement completed (`value_refined == true`) and
    /// `mudaai::filter_pv` post-hoc shortened the `exact_memo`-reconstructed
    /// strict-model representative PV (`dropped > 0`); no
    /// composition-convention `(n, r)` candidate comparison was performed.
    PostHocShortenedOnly,
    /// Basic-model `(n, r)` refinement did not complete within budget
    /// (`value_refined == false`) and `mudaai::filter_pv` post-hoc shortened
    /// the covering-proof `ProofDag` fallback representative PV
    /// (`dropped > 0`).
    RefinementIncompleteAndPostHocShortened,
    /// Basic-model `(n, r)` refinement did not complete within budget
    /// (`value_refined == false`) and `mudaai::filter_pv` removed no pairs
    /// (`dropped == 0`) from the covering-proof `ProofDag` fallback
    /// representative PV.
    RefinementIncomplete,
    /// Basic-model `(n, r)` refinement completed (`value_refined == true`) with
    /// `dropped == 0` on the `exact_memo`-reconstructed strict-model
    /// representative PV, but composition-convention `(n, r)` candidate
    /// comparison was not performed (Stage 1 separation only).
    ConventionComparisonNotPerformed,
    /// Reserved for Stage 2 when convention-level candidate comparison runs out
    /// of budget.
    BudgetExhausted,
    /// Reserved for Stage 2 when the composition evaluation convention or
    /// futile-interposition classification is undetermined.
    ConventionUndetermined,
}

impl CandidateStatusReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PostHocShortenedOnly => "post_hoc_shortened_only",
            Self::RefinementIncompleteAndPostHocShortened => {
                "refinement_incomplete_and_post_hoc_shortened"
            }
            Self::RefinementIncomplete => "refinement_incomplete",
            Self::ConventionComparisonNotPerformed => "convention_comparison_not_performed",
            Self::BudgetExhausted => "budget_exhausted",
            Self::ConventionUndetermined => "convention_undetermined",
        }
    }
}

impl fmt::Display for CandidateStatusReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Certification status of the composition-convention candidate (`line`)
/// separated from the proven strict forced-mate upper bound
/// (`bound` / `proven_bound_strict`) and the strict-model representative line
/// (`strict_line`) (Issue #233 Stage 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateStatus {
    /// Operational candidate only (e.g., post-hoc `filter_pv` shortened line
    /// derived from either the `exact_memo`-reconstructed strict-model
    /// representative PV or the covering `ProofDag` fallback PV); NOT a
    /// certification of the convention-optimal value or optimal move set.
    NotCertified(CandidateStatusReason),
    /// Convention-optimal value and optimal candidate range certified under
    /// the applied composition evaluation convention (never produced in Stage 1).
    Certified,
    /// Convention-level candidate comparison could not close (reserved for
    /// Stage 2).
    Undetermined(CandidateStatusReason),
}

impl CandidateStatus {
    /// Deterministically classify the Stage 1 candidate status from existing
    /// `value_refined` and `dropped` counts without additional search.
    pub const fn from_stage1_derivation(value_refined: bool, dropped_pairs: usize) -> Self {
        match (value_refined, dropped_pairs > 0) {
            (true, true) => Self::NotCertified(CandidateStatusReason::PostHocShortenedOnly),
            (false, true) => {
                Self::NotCertified(CandidateStatusReason::RefinementIncompleteAndPostHocShortened)
            }
            (true, false) => {
                Self::NotCertified(CandidateStatusReason::ConventionComparisonNotPerformed)
            }
            (false, false) => Self::NotCertified(CandidateStatusReason::RefinementIncomplete),
        }
    }

    pub const fn kind_str(self) -> &'static str {
        match self {
            Self::NotCertified(_) => "not_certified",
            Self::Certified => "certified",
            Self::Undetermined(_) => "undetermined",
        }
    }

    pub const fn reason(self) -> Option<CandidateStatusReason> {
        match self {
            Self::NotCertified(r) | Self::Undetermined(r) => Some(r),
            Self::Certified => None,
        }
    }

    /// True iff the convention-optimal value and candidate range are certified.
    pub const fn is_certified(self) -> bool {
        matches!(self, Self::Certified)
    }
}

impl fmt::Display for CandidateStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotCertified(r) => write!(f, "not_certified (reason={r})"),
            Self::Certified => f.write_str("certified"),
            Self::Undetermined(r) => write!(f, "undetermined (reason={r})"),
        }
    }
}

/// One length measurement with its claim kind, semantics/rule, operational
/// observation, certified bounds, certification status, and certificate
/// reference (REQ-003).
///
/// `#[non_exhaustive]` prevents external crates from forging certified
/// measurements via struct-literal construction.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LengthMeasurement {
    /// Which of the three separated lengths this record describes.
    pub kind: LengthKind,
    /// Claim kind asserted by this measurement.
    pub claim_kind: ClaimKind,
    /// Applied semantics or versioned convention ruleset identifier.
    pub applied_rule: String,
    /// Operational observed ply count, when a line/bound was produced.
    /// `observed` is *not* by itself a certification; consult `bounds` and
    /// `certification`.
    pub observed: Option<usize>,
    /// Independently certified lower/upper bounds.
    pub bounds: LengthBounds,
    /// Certification status of this measurement.
    pub certification: CertificationStatus,
    /// Reference to the independent proof certificate, when certified.
    pub certificate_ref: Option<CertificateRef>,
}

impl LengthMeasurement {
    /// Machine-checkable certification invariant:
    /// - When [`CertificationStatus::is_certified`] is `true`, `observed` and
    ///   `bounds.upper` must both equal `certificate_ref.certified_upper_bound`
    ///   with `proof_dag_nodes > 0`.
    /// - Otherwise, `certificate_ref` must be `None` and `bounds` must be
    ///   [`LengthBounds::unknown`].
    pub fn certification_invariant_holds(&self) -> bool {
        if self.certification.is_certified() {
            match (self.observed, self.bounds.upper, self.certificate_ref) {
                (Some(obs), Some(ub), Some(cert)) => {
                    obs == ub && cert.proof_dag_nodes > 0 && cert.certified_upper_bound == ub
                }
                _ => false,
            }
        } else {
            self.certificate_ref.is_none() && self.bounds == LengthBounds::unknown()
        }
    }
}

impl fmt::Display for LengthMeasurement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let obs = match self.observed {
            Some(v) => v.to_string(),
            None => "none".to_string(),
        };
        let cert = match self.certificate_ref {
            Some(c) => c.to_string(),
            None => "none".to_string(),
        };
        write!(
            f,
            "observed={obs} bounds={} status={} claim={} rule={} cert={cert}",
            self.bounds,
            self.certification.as_str(),
            self.claim_kind.as_str(),
            self.applied_rule,
        )
    }
}

/// Explicit separation of strict redundant length, optional refined strict
/// bound, mudaai-excluded length, and composition-evaluated length (REQ-003).
///
/// `#[non_exhaustive]` prevents external crates from forging a
/// `LengthBreakdown` via struct-literal construction.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LengthBreakdown {
    /// Independently certified strict redundant length under all legal evasions
    /// (`D_strict`), backed by the covering `ProofDag` upper bound `U`.
    pub strict: LengthMeasurement,
    /// Optional strict bound established by completed bounded `(n, r)` minimax
    /// refinement (`exact_memo`), reported separately with
    /// [`CertificationStatus::RefinedNotIndependentlyCertified`] so it is never
    /// conflated with independent `ProofDag` certification (`U`).
    pub strict_refined: Option<LengthMeasurement>,
    /// Operational length after removing futile interposition pairs.
    pub mudaai_excluded: LengthMeasurement,
    /// Composition-evaluated length under the applied [`ConventionRuleset`].
    pub composition_evaluated: LengthMeasurement,
}

impl LengthBreakdown {
    /// Iterate over every length measurement present in this breakdown.
    pub fn measurements(&self) -> impl Iterator<Item = &LengthMeasurement> {
        std::iter::once(&self.strict)
            .chain(self.strict_refined.iter())
            .chain(std::iter::once(&self.mudaai_excluded))
            .chain(std::iter::once(&self.composition_evaluated))
    }

    /// True iff every measurement in this breakdown satisfies
    /// [`LengthMeasurement::certification_invariant_holds`].
    pub fn certification_invariants_hold(&self) -> bool {
        self.measurements()
            .all(LengthMeasurement::certification_invariant_holds)
    }

    /// True iff completed `(n, r)` refinement strictly tightened the covering
    /// `ProofDag` bound (`V < U`).
    pub fn is_refinement_tightened(&self) -> bool {
        matches!(
            (
                self.strict.bounds.upper,
                self.strict_refined.as_ref().and_then(|m| m.observed)
            ),
            (Some(u), Some(v)) if v < u
        )
    }

    /// Construct a separated breakdown for a proven mate whose covering
    /// `ProofDag` was independently verified (`cert_ref`) at upper bound
    /// `covering_upper_bound` (`U = vp.upper_bound`), with optional completed
    /// `(n, r)` minimax refinement bound `refined_plies` (`V = value.plies`).
    ///
    /// Crate-private (`pub(crate)`) so external callers cannot forge a
    /// certificate-backed `LengthBreakdown` from raw integers.
    ///
    /// Soundness:
    /// - `strict` ALWAYS carries `covering_upper_bound` (`U`), matching
    ///   `cert_ref.certified_upper_bound`. It is marked `CertifiedExact` only
    ///   when `U` itself satisfies a mathematically sound root lower bound
    ///   (`U == 1 && root_is_attacker_not_mated` or `U == 0 && !root_is_attacker_not_mated`),
    ///   and otherwise stays `CertifiedUpperBound`.
    /// - When `refined_plies` is `Some(v)`, `strict_refined` records `v` as
    ///   `RefinedNotIndependentlyCertified` (`certificate_ref: None`,
    ///   `bounds: unknown`) — never promoting `v < U` to an independently
    ///   certified bound without independent re-certification.
    /// - If `cert_ref.certified_upper_bound != covering_upper_bound`,
    ///   `cert_ref.proof_dag_nodes == 0`, or `(covering_upper_bound == 0 &&
    ///   root_is_attacker_not_mated)`, the entire breakdown degrades
    ///   defensively to [`LengthBreakdown::unknown`].
    /// - If `mudaai_len > effective_strict_bound` (where `effective_strict_bound =
    ///   min(U, V)`), the operational lengths degrade defensively to `Unknown`.
    pub(crate) fn from_derived(
        covering_upper_bound: usize,
        refined_plies: Option<usize>,
        mudaai_len: usize,
        root_is_attacker_not_mated: bool,
        cert_ref: CertificateRef,
        ruleset: &ConventionRuleset,
    ) -> Self {
        // Contradictory, empty-certificate, or mismatched-bound inputs must
        // never certify a bound.
        if (covering_upper_bound == 0 && root_is_attacker_not_mated)
            || cert_ref.proof_dag_nodes == 0
            || cert_ref.certified_upper_bound != covering_upper_bound
        {
            return Self::unknown(ruleset);
        }
        let is_exact_strict = (covering_upper_bound == 1 && root_is_attacker_not_mated)
            || (covering_upper_bound == 0 && !root_is_attacker_not_mated);
        let (strict_bounds, strict_cert, strict_claim) = if is_exact_strict {
            (
                LengthBounds::exact(covering_upper_bound),
                CertificationStatus::CertifiedExact,
                ClaimKind::StrictMateExact,
            )
        } else {
            (
                LengthBounds::upper_only(covering_upper_bound),
                CertificationStatus::CertifiedUpperBound,
                ClaimKind::StrictMateUpperBound,
            )
        };
        let (strict_refined, effective_strict_bound) = match refined_plies {
            None => (None, covering_upper_bound),
            Some(v) if v <= covering_upper_bound && !(v == 0 && root_is_attacker_not_mated) => (
                Some(LengthMeasurement {
                    kind: LengthKind::StrictRefined,
                    claim_kind: ClaimKind::StrictRefinedBound,
                    applied_rule: STRICT_REFINEMENT_RULE.to_string(),
                    observed: Some(v),
                    bounds: LengthBounds::unknown(),
                    certification: CertificationStatus::RefinedNotIndependentlyCertified,
                    certificate_ref: None,
                }),
                covering_upper_bound.min(v),
            ),
            Some(_) => (
                Some(LengthMeasurement {
                    kind: LengthKind::StrictRefined,
                    claim_kind: ClaimKind::Unknown,
                    applied_rule: STRICT_REFINEMENT_RULE.to_string(),
                    observed: None,
                    bounds: LengthBounds::unknown(),
                    certification: CertificationStatus::Unknown,
                    certificate_ref: None,
                }),
                covering_upper_bound,
            ),
        };
        let (mudaai_excluded, composition_evaluated) = if mudaai_len <= effective_strict_bound {
            (
                LengthMeasurement {
                    kind: LengthKind::MudaaiExcluded,
                    claim_kind: ClaimKind::OperationalMudaaiLength,
                    applied_rule: MUDAAI_OPERATIONAL_RULE.to_string(),
                    observed: Some(mudaai_len),
                    bounds: LengthBounds::unknown(),
                    certification: CertificationStatus::Uncertified,
                    certificate_ref: None,
                },
                LengthMeasurement {
                    kind: LengthKind::CompositionEvaluated,
                    claim_kind: ClaimKind::CompositionEvaluatedCandidate,
                    applied_rule: ruleset.label(),
                    observed: Some(mudaai_len),
                    bounds: LengthBounds::unknown(),
                    certification: CertificationStatus::Uncertified,
                    certificate_ref: None,
                },
            )
        } else {
            (
                LengthMeasurement {
                    kind: LengthKind::MudaaiExcluded,
                    claim_kind: ClaimKind::Unknown,
                    applied_rule: MUDAAI_OPERATIONAL_RULE.to_string(),
                    observed: None,
                    bounds: LengthBounds::unknown(),
                    certification: CertificationStatus::Unknown,
                    certificate_ref: None,
                },
                LengthMeasurement {
                    kind: LengthKind::CompositionEvaluated,
                    claim_kind: ClaimKind::Unknown,
                    applied_rule: ruleset.label(),
                    observed: None,
                    bounds: LengthBounds::unknown(),
                    certification: CertificationStatus::Unknown,
                    certificate_ref: None,
                },
            )
        };
        Self {
            strict: LengthMeasurement {
                kind: LengthKind::StrictRedundant,
                claim_kind: strict_claim,
                applied_rule: STRICT_SEMANTICS_RULE.to_string(),
                observed: Some(covering_upper_bound),
                bounds: strict_bounds,
                certification: strict_cert,
                certificate_ref: Some(cert_ref),
            },
            strict_refined,
            mudaai_excluded,
            composition_evaluated,
        }
    }

    /// Construct an all-`Unknown` breakdown when no mate was proven.
    pub fn unknown(ruleset: &ConventionRuleset) -> Self {
        Self {
            strict: LengthMeasurement {
                kind: LengthKind::StrictRedundant,
                claim_kind: ClaimKind::Unknown,
                applied_rule: STRICT_SEMANTICS_RULE.to_string(),
                observed: None,
                bounds: LengthBounds::unknown(),
                certification: CertificationStatus::Unknown,
                certificate_ref: None,
            },
            strict_refined: None,
            mudaai_excluded: LengthMeasurement {
                kind: LengthKind::MudaaiExcluded,
                claim_kind: ClaimKind::Unknown,
                applied_rule: MUDAAI_OPERATIONAL_RULE.to_string(),
                observed: None,
                bounds: LengthBounds::unknown(),
                certification: CertificationStatus::Unknown,
                certificate_ref: None,
            },
            composition_evaluated: LengthMeasurement {
                kind: LengthKind::CompositionEvaluated,
                claim_kind: ClaimKind::Unknown,
                applied_rule: ruleset.label(),
                observed: None,
                bounds: LengthBounds::unknown(),
                certification: CertificationStatus::Unknown,
                certificate_ref: None,
            },
        }
    }
}

/// Explicit non-defect notes produced when evaluating detection facts under a
/// [`ConventionRuleset`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConventionNote {
    /// The applied ruleset leaves same-length alternative surplus hand
    /// (`同手数駒余り`) criteria undetermined.
    SameLengthSurplusPolicyUndetermined,
    /// The applied ruleset specifies a policy for same-length alternative
    /// surplus hand (`同手数駒余り`), but dedicated same-length alternative
    /// surplus checking is not yet implemented, so absence is not claimed.
    SameLengthSurplusNotChecked,
    /// The applied ruleset leaves variable-length defence (`変長`) criteria
    /// undetermined (REQ-003 default).
    VariableLengthPolicyUndetermined,
    /// The applied ruleset specifies a variable-length policy, but full-domain
    /// variable-length checking is not yet implemented, so absence of
    /// variable-length defences is not claimed.
    VariableLengthNotChecked,
    /// Composer intent (`作者の意図`) is never asserted from the board alone.
    AuthorIntentNotAssertedFromBoard,
}

impl ConventionNote {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SameLengthSurplusPolicyUndetermined => "same_length_surplus_policy_undetermined",
            Self::SameLengthSurplusNotChecked => "same_length_surplus_not_checked",
            Self::VariableLengthPolicyUndetermined => "variable_length_policy_undetermined",
            Self::VariableLengthNotChecked => "variable_length_not_checked",
            Self::AuthorIntentNotAssertedFromBoard => "author_intent_not_asserted_from_board",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ruleset_is_versioned_and_conservative() {
        let r = ConventionRuleset::DEFAULT;
        assert_eq!(r.id, "tsume-convention-default");
        assert_eq!(r.version, "0.1.0-draft");
        assert_eq!(r.label(), "tsume-convention-default@0.1.0-draft");
        assert_eq!(r.uniqueness, UniquenessPolicy::R0);
        assert_eq!(r.non_limited_defence, NonLimitedDefencePolicy::AllowedNote);
        assert_eq!(
            r.same_length_surplus_hand,
            SameLengthSurplusPolicy::AllowedNote
        );
        assert_eq!(
            r.variable_length_defence,
            VariableLengthPolicy::Undetermined
        );
        assert_eq!(
            r.author_intent,
            AuthorIntentPolicy::BoardOnlyNeverAssertsIntent
        );
        assert!(!r.author_intent.asserts_intent());
        assert!(r.has_undetermined_policy());
    }

    #[test]
    fn length_breakdown_separates_strict_mudaai_and_composition_eval() {
        let r = ConventionRuleset::DEFAULT;
        let cert = CertificateRef::covering_proof_dag(42, 9);
        let b = LengthBreakdown::from_derived(9, None, 3, true, cert, &r);

        assert_eq!(b.strict.kind, LengthKind::StrictRedundant);
        assert_eq!(b.strict.claim_kind, ClaimKind::StrictMateUpperBound);
        assert_eq!(b.strict.observed, Some(9));
        assert_eq!(b.strict.bounds, LengthBounds::upper_only(9));
        assert_eq!(
            b.strict.certification,
            CertificationStatus::CertifiedUpperBound
        );
        assert_eq!(b.strict.certificate_ref, Some(cert));
        assert_eq!(cert.certified_upper_bound(), 9);
        assert_eq!(b.strict.applied_rule, STRICT_SEMANTICS_RULE);
        assert_eq!(b.strict_refined, None);
        assert!(!b.is_refinement_tightened());
        assert!(b.certification_invariants_hold());

        assert_eq!(b.mudaai_excluded.kind, LengthKind::MudaaiExcluded);
        assert_eq!(
            b.mudaai_excluded.claim_kind,
            ClaimKind::OperationalMudaaiLength
        );
        assert_eq!(b.mudaai_excluded.observed, Some(3));
        assert_eq!(b.mudaai_excluded.bounds, LengthBounds::unknown());
        assert_eq!(
            b.mudaai_excluded.certification,
            CertificationStatus::Uncertified
        );
        assert_eq!(b.mudaai_excluded.certificate_ref, None);

        assert_eq!(
            b.composition_evaluated.kind,
            LengthKind::CompositionEvaluated
        );
        assert_eq!(
            b.composition_evaluated.claim_kind,
            ClaimKind::CompositionEvaluatedCandidate
        );
        assert_eq!(b.composition_evaluated.observed, Some(3));
        assert_eq!(b.composition_evaluated.bounds, LengthBounds::unknown());
        assert_eq!(
            b.composition_evaluated.certification,
            CertificationStatus::Uncertified
        );
        assert_eq!(b.composition_evaluated.certificate_ref, None);
        assert_eq!(b.composition_evaluated.applied_rule, r.label());
    }

    #[test]
    fn exactness_and_refinement_separation_guards() {
        let cert1 = CertificateRef::covering_proof_dag(2, 1);
        // 1-ply mate from an unmated attacker-to-move root -> CertifiedExact.
        let b1 =
            LengthBreakdown::from_derived(1, None, 1, true, cert1, &ConventionRuleset::DEFAULT);
        assert_eq!(b1.strict.bounds, LengthBounds::exact(1));
        assert_eq!(b1.strict.certification, CertificationStatus::CertifiedExact);
        assert_eq!(b1.strict.claim_kind, ClaimKind::StrictMateExact);
        assert!(b1.certification_invariants_hold());

        // If root_is_attacker_not_mated is false, bound=1 is NOT promoted to CertifiedExact.
        let b1_mated =
            LengthBreakdown::from_derived(1, None, 1, false, cert1, &ConventionRuleset::DEFAULT);
        assert_eq!(b1_mated.strict.bounds, LengthBounds::upper_only(1));
        assert_eq!(
            b1_mated.strict.certification,
            CertificationStatus::CertifiedUpperBound
        );

        // Tightening U=3 -> V=1 on an unmated root MUST NOT promote strict to CertifiedExact.
        let cert3 = CertificateRef::covering_proof_dag(10, 3);
        let b_tight1 =
            LengthBreakdown::from_derived(3, Some(1), 1, true, cert3, &ConventionRuleset::DEFAULT);
        assert_eq!(b_tight1.strict.bounds, LengthBounds::upper_only(3));
        assert_eq!(
            b_tight1.strict.certification,
            CertificationStatus::CertifiedUpperBound
        );
        assert_eq!(b_tight1.strict.certificate_ref, Some(cert3));
        let ref1 = b_tight1.strict_refined.as_ref().unwrap();
        assert_eq!(ref1.observed, Some(1));
        assert_eq!(
            ref1.certification,
            CertificationStatus::RefinedNotIndependentlyCertified
        );
        assert!(!ref1.certification.is_certified());
        assert_eq!(ref1.certificate_ref, None);
        assert!(b_tight1.is_refinement_tightened());
        assert!(b_tight1.certification_invariants_hold());

        // Contradictory bound=0 on an unmated attacker root degrades to Unknown
        // (never certifies `<= 0`).
        let cert0 = CertificateRef::covering_proof_dag(2, 0);
        let b0_unmated =
            LengthBreakdown::from_derived(0, None, 0, true, cert0, &ConventionRuleset::DEFAULT);
        assert_eq!(b0_unmated.strict.observed, None);
        assert_eq!(b0_unmated.strict.bounds, LengthBounds::unknown());
        assert_eq!(
            b0_unmated.strict.certification,
            CertificationStatus::Unknown
        );
        assert_eq!(b0_unmated.strict.certificate_ref, None);

        // Empty certificate (0 nodes) also degrades to Unknown.
        let zero_cert = CertificateRef::covering_proof_dag(0, 1);
        let b_empty =
            LengthBreakdown::from_derived(1, None, 1, true, zero_cert, &ConventionRuleset::DEFAULT);
        assert_eq!(b_empty.strict.certification, CertificationStatus::Unknown);
        assert_eq!(b_empty.strict.certificate_ref, None);

        // Mismatched CertificateRef upper_bound vs covering_upper_bound degrades to Unknown.
        let mismatched_cert = CertificateRef::covering_proof_dag(5, 9);
        let b_mismatch = LengthBreakdown::from_derived(
            5,
            Some(5),
            3,
            true,
            mismatched_cert,
            &ConventionRuleset::DEFAULT,
        );
        assert_eq!(
            b_mismatch.strict.certification,
            CertificationStatus::Unknown
        );
        assert_eq!(b_mismatch.strict.certificate_ref, None);
        assert_eq!(b_mismatch.strict_refined, None);
        assert!(b_mismatch.certification_invariants_hold());

        // Out-of-range refined_plies (V > U) degrades strict_refined defensively to Unknown.
        let cert5 = CertificateRef::covering_proof_dag(8, 5);
        let b_bad_ref =
            LengthBreakdown::from_derived(5, Some(7), 3, true, cert5, &ConventionRuleset::DEFAULT);
        let bad_ref = b_bad_ref.strict_refined.as_ref().unwrap();
        assert_eq!(bad_ref.observed, None);
        assert_eq!(bad_ref.certification, CertificationStatus::Unknown);
        assert!(b_bad_ref.certification_invariants_hold());

        // Inconsistent mudaai_len > effective_strict_bound degrades operational lengths to Unknown.
        let bad =
            LengthBreakdown::from_derived(5, Some(3), 4, true, cert5, &ConventionRuleset::DEFAULT);
        assert_eq!(bad.mudaai_excluded.observed, None);
        assert_eq!(
            bad.mudaai_excluded.certification,
            CertificationStatus::Unknown
        );
        assert_eq!(bad.composition_evaluated.observed, None);
        assert_eq!(
            bad.composition_evaluated.certification,
            CertificationStatus::Unknown
        );
        assert!(bad.certification_invariants_hold());
    }

    #[test]
    fn candidate_status_stage1_derivation_distinguishes_all_four_cases() {
        let cases = [
            (
                true,
                2usize,
                CandidateStatusReason::PostHocShortenedOnly,
                "not_certified (reason=post_hoc_shortened_only)",
            ),
            (
                false,
                1usize,
                CandidateStatusReason::RefinementIncompleteAndPostHocShortened,
                "not_certified (reason=refinement_incomplete_and_post_hoc_shortened)",
            ),
            (
                true,
                0usize,
                CandidateStatusReason::ConventionComparisonNotPerformed,
                "not_certified (reason=convention_comparison_not_performed)",
            ),
            (
                false,
                0usize,
                CandidateStatusReason::RefinementIncomplete,
                "not_certified (reason=refinement_incomplete)",
            ),
        ];

        for (value_refined, dropped, expected_reason, expected_display) in cases {
            let status = CandidateStatus::from_stage1_derivation(value_refined, dropped);
            assert_eq!(status, CandidateStatus::NotCertified(expected_reason));
            assert!(!status.is_certified());
            assert_eq!(status.kind_str(), "not_certified");
            assert_eq!(status.reason(), Some(expected_reason));
            assert_eq!(status.to_string(), expected_display);
        }

        assert!(CandidateStatus::Certified.is_certified());
        assert_eq!(CandidateStatus::Certified.kind_str(), "certified");
        assert_eq!(CandidateStatus::Certified.reason(), None);
        assert_eq!(CandidateStatus::Certified.to_string(), "certified");

        let und = CandidateStatus::Undetermined(CandidateStatusReason::BudgetExhausted);
        assert!(!und.is_certified());
        assert_eq!(und.kind_str(), "undetermined");
        assert_eq!(und.reason(), Some(CandidateStatusReason::BudgetExhausted));
        assert_eq!(und.to_string(), "undetermined (reason=budget_exhausted)");

        let und_conv = CandidateStatus::Undetermined(CandidateStatusReason::ConventionUndetermined);
        assert_eq!(
            und_conv.to_string(),
            "undetermined (reason=convention_undetermined)"
        );
    }
}
