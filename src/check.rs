//! Independent composition-completeness check, separated from solving
//! (REQ-001), with a conservative completeness classification (REQ-005) and
//! versioned convention rulesets + separated mate-length reporting (REQ-003).
//!
//! `solve` answers "is there a mate, and how long?"; `check` answers
//! "is this a complete, defect-free work?". The two are deliberately kept
//! in separate types so a bounded or incomplete completeness assessment can
//! never be confused with the (already certified) solve result.

use crate::board::{Board, Move};
pub use crate::convention::{CandidateStatus, CandidateStatusReason};
use crate::convention::{
    CertificateRef, ConventionNote, ConventionRuleset, LengthBreakdown, NonLimitedDefencePolicy,
    SameLengthSurplusPolicy, UniquenessPolicy, VariableLengthPolicy,
};
use crate::derive::{derive_sakui, SakuiFlags, SakuiOutcome as DeriveOutcome};
use crate::movegen::is_mated;
use crate::sakui::DefenderUniqueness;
use std::fmt::Write as _;

/// Three-valued mate outcome preserved independently of completeness
/// classification so proven `NoMate` is never conflated with `Unknown`
/// (resource/budget exhaustion).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MateStatus {
    /// A forced mate was proven and independently verified by covering `ProofDag`.
    ProvenMate,
    /// Search concluded no mate exists (disproof).
    NoMate,
    /// Mate status could not be established within the resource budget.
    Unknown,
}

impl MateStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProvenMate => "proven_mate",
            Self::NoMate => "no_mate",
            Self::Unknown => "unknown",
        }
    }
}

/// Completeness status of a position treated as a composed mate problem.
///
/// Soundness contract (REQ-005):
/// - [`Completeness::Complete`] requires *full-domain* verification to have
///   finished with no defect. The current engine checks alternatives under a
///   budget, so this variant is not produced until an unbounded checker
///   exists.
/// - [`Completeness::Incomplete`] requires at least one *proven* defect; it
///   may be reported even when other parts remain unverified.
/// - [`Completeness::Unknown`] means no solution was proven, so completeness
///   cannot be assessed (it is never a claim of defect-freeness).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completeness {
    /// Full-domain verification finished with no defect.
    Complete,
    /// The solution holds and no defect was proven, but full-domain
    /// completeness is not established (alternative checking is bounded and
    /// convention criteria such as variable-length defences remain
    /// undetermined/unchecked).
    CompleteWithNotes,
    /// At least one defect was proven.
    Incomplete,
    /// No solution was proven (mate not established).
    Unknown,
}

/// A proven deviation from an ideal unique, economical composition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Defect {
    /// Another attacker line also mates within the nominal length (余詰).
    SideSolution,
    /// A defender variation continues to mate at *equal* length (非限定).
    ///
    /// Note: only an alternative defence that mates in exactly the chosen
    /// defence's continuation length is a defect. A defence that mates
    /// *shorter* is a normal variation and is reported separately via
    /// [`CheckResult::variations`], not as a defect.
    NonLimitedDefence,
    /// The attacker still holds pieces at the mating leaf on the main line
    /// (`本手順駒余り`). Kept distinct from same-length alternative surplus
    /// hand (`同手数駒余り`), which is governed by
    /// [`ConventionRuleset::same_length_surplus_hand`].
    SurplusHand,
}

/// The solve result, reported independently of the completeness assessment.
///
/// # Source Compatibility (Breaking API Change — Issue #233 Stage 1)
///
/// Adding the public fields [`Solution::strict_line`] and
/// [`Solution::candidate_status`] to this non-`#[non_exhaustive]` struct (plus
/// [`crate::derive::SakuiDerivation::covering_upper_bound`],
/// [`CertificateRef::certified_upper_bound`], and
/// [`LengthBreakdown::strict_refined`] in the breakdown types) is a
/// **source-breaking public API change** for external callers that construct
/// `Solution { ... }` via struct literals or destructure all fields
/// exhaustively without `..`. Callers that only read pre-existing fields
/// (`line`, `nominal_len`, `nominal_certified`, `proven_bound_strict`,
/// `lengths`, `author_intent_asserted`) or match with `..` remain
/// source-compatible.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    /// Operational shortened candidate line after post-hoc `mudaai::filter_pv`
    /// on `strict_line` (kept for compatibility; not a certified
    /// convention-optimal line).
    pub line: Vec<Move>,
    /// Strict-model representative line (single PV) prior to `mudaai::filter_pv`.
    ///
    /// This single representative line is **not** a standalone forced-mate proof
    /// (proving forced mate requires covering every legal defender reply); the
    /// independently verified covering `ProofDag` upper bound `U` is carried by
    /// [`LengthBreakdown::strict`] and [`CertificateRef::certified_upper_bound`]
    /// (accessible via [`Solution::certified_upper_bound_strict`]), while the
    /// tightened minimax value `min(U, V)` is carried by
    /// [`Solution::proven_bound_strict`] (and `V`, when refined, by
    /// [`LengthBreakdown::strict_refined`] / [`Solution::refined_bound_strict`]).
    ///
    /// Provenance depends on refinement: reconstructed from `exact_memo` when
    /// bounded basic-model `(n, r)` refinement completed
    /// (`SakuiDerivation::value_refined == true`), or extracted as a
    /// representative path from the verified covering `ProofDag` on fallback
    /// (`value_refined == false`), where `strict_line.len()` does not certify
    /// an exact strict shortest mate length.
    pub strict_line: Vec<Move>,
    /// Certification status of the operational candidate (`line`) under
    /// composition evaluation conventions, kept separate from the proven strict
    /// forced-mate upper bound (`proven_bound_strict` / `lengths.strict`) and
    /// the strict-model representative line (`strict_line`).
    pub candidate_status: CandidateStatus,
    /// Operational shortened candidate length (`== line.len()`). This is an
    /// operational derivation (not certified); reported as
    /// `nominal_certified=uncertified` at the CLI.
    pub nominal_len: usize,
    /// Whether [`Solution::nominal_len`] is certified, derived directly from
    /// [`LengthBreakdown::composition_evaluated`]. Always `false` for the
    /// current operational derivation (C2 naming: `nominal_certified`).
    pub nominal_certified: bool,
    /// Proven forced-mate upper bound under strict (all-legal, mudaai-allowing)
    /// rules, mirroring [`crate::derive::SakuiDerivation::bound`]
    /// (`covering_upper_bound.min(value.plies)`) and distinct from the single
    /// representative PV in [`Solution::strict_line`] (C2 name:
    /// `proven_bound_strict`).
    ///
    /// Certification attribution is split mechanically in [`Solution::lengths`]:
    /// - [`LengthBreakdown::strict`] (and [`CertificateRef::certified_upper_bound`])
    ///   ALWAYS records the independently verified covering `ProofDag` upper
    ///   bound `U = covering_upper_bound` (`verify_proof_dag_covering`).
    /// - When bounded `(n, r)` minimax refinement completed
    ///   (`value_refined == true`), [`LengthBreakdown::strict_refined`] records
    ///   `V = value.plies` separately as
    ///   [`crate::convention::CertificationStatus::RefinedNotIndependentlyCertified`]
    ///   (`certificate_ref: None`). When `V < U`, `proven_bound_strict == V`
    ///   while `lengths.strict` remains `U`, ensuring an uncertified refined
    ///   value is never attributed to the covering `ProofDag` certificate.
    ///
    /// May exceed `nominal_len` when futile interpositions lengthen the strict
    /// value (REQ-003: report both separately).
    pub proven_bound_strict: usize,
    /// Separated strict (`U`), optional refined strict (`V`), mudaai-excluded,
    /// and composition-evaluated lengths with explicit claim kinds, bounds,
    /// certification status, applied rules, and certificate references
    /// (REQ-003).
    pub lengths: LengthBreakdown,
    /// Whether composer intent (`作者の意図`) is asserted, derived directly
    /// from [`ConventionRuleset::author_intent`]. Always `false` for
    /// board-only derivation (REQ-003).
    pub author_intent_asserted: bool,
}

impl Solution {
    /// Strict forced-mate upper bound `U` directly certified by the
    /// independent proof certificate (`CertificateRef::certified_upper_bound`).
    pub fn certified_upper_bound_strict(&self) -> Option<usize> {
        self.lengths
            .strict
            .certificate_ref
            .map(|cert| cert.certified_upper_bound)
    }

    /// Strict forced-mate bound `V` established by completed bounded `(n, r)`
    /// minimax refinement (`exact_memo`), when refinement completed.
    pub fn refined_bound_strict(&self) -> Option<usize> {
        self.lengths
            .strict_refined
            .as_ref()
            .and_then(|m| m.observed)
    }
}

/// What the check could *not* verify, surfaced explicitly (REQ-005: unverified
/// ranges must be visible and never silently treated as defect-free).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Unverified {
    /// Value of `SakuiReport::holds`, or `None` when no report exists (no
    /// solution was proven). `Some(false)` means the line is not `Complete`:
    /// either a defect is proven (see [`CheckResult::defects`]) or the check
    /// was undecided within budget. It is never a claim of defect-freeness.
    pub report_holds: Option<bool>,
    /// Total alternative moves whose mate / non-mate status could not be
    /// proven (sum of `AltCheck::unknown_alternatives`).
    pub unknown_alternatives: usize,
    /// True when the equal-length variation check did not finish within
    /// `alt_budget` (`SakuiFlags::defender_uniqueness == Undetermined`). In
    /// that case the absence of [`Defect::NonLimitedDefence`] is not proven.
    pub defender_uniqueness_undetermined: bool,
    /// True when bounded `(n, r)` refinement did not complete within budget
    /// (`SakuiFlags::surplus_undetermined`). In that case neither the presence
    /// nor the absence of [`Defect::SurplusHand`] is established (#222 §5).
    pub surplus_undetermined: bool,
    /// True when `P_star^A` enumeration or unbounded `C(x)` verification left
    /// at least one required attacker state undecided under the applied
    /// `UniquenessPolicy` and §5 proof boundary.
    pub yozume_undetermined: bool,
    /// True when the applied [`ConventionRuleset`] contains at least one
    /// undetermined policy (such as `variable_length_defence == Undetermined`).
    pub convention_policy_undetermined: bool,
}

/// A completed check: the solution and the completeness assessment are
/// separate fields so they can be reported independently (REQ-001), and the
/// versioned [`ConventionRuleset`] applied to composition evaluation is
/// recorded explicitly (REQ-003).
///
/// # Source Compatibility (Breaking API Change — Issue #233 Stage 1)
///
/// Adding the public field [`CheckResult::candidate_status`] to this
/// non-`#[non_exhaustive]` struct (alongside [`Solution`] /
/// [`crate::derive::SakuiDerivation`] / [`crate::convention`] Stage 1
/// additions) is a **source-breaking public API change** for external callers
/// that construct `CheckResult { ... }` via struct literals or destructure all
/// fields exhaustively without `..`. Callers that only read pre-existing fields
/// (`mate_status`, `solution`, `completeness`, `defects`, `variations`,
/// `non_limited_defence`, `final_move_yozume`, `unverified`, `ruleset`,
/// `convention_notes`) or match with `..` remain source-compatible.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckResult {
    /// Three-valued mate outcome (`ProvenMate` / `NoMate` / `Unknown`),
    /// preserved separately from completeness so disproof and timeout are
    /// never conflated.
    pub mate_status: MateStatus,
    /// Solve result, when a mate was proven.
    pub solution: Option<Solution>,
    /// Certification status of the composition-convention candidate (`Some` iff
    /// a mate was proven; mirrors `solution.candidate_status`).
    pub candidate_status: Option<CandidateStatus>,
    /// Completeness assessment.
    pub completeness: Completeness,
    /// Proven defects (non-empty iff `completeness == Incomplete`).
    pub defects: Vec<Defect>,
    /// Defender variations: some alternative defence also mates within the
    /// nominal remaining length (of any length). This is a *detection fact*,
    /// reported separately from defect evaluation (REQ-005 / #222 §5).
    pub variations: bool,
    /// Equal-length defender variation (`変同`, `DefenderUniqueness::NotUnique`):
    /// a *detection fact* separated from defect evaluation (#222 §5). Allowed
    /// under `R_0` (`Extra_{R_0} == true`), and classified as
    /// [`Defect::NonLimitedDefence`] only when the applied ruleset sets
    /// `NonLimitedDefencePolicy::Defect` (e.g., `ConventionRuleset::STRICT_DEFENDER`).
    pub non_limited_defence: bool,
    /// Final-move yozume (`d(x) == 1` with `|C(x)/~_x| >= 2`): a *detection
    /// fact* separated from defect evaluation (#222 §3・§5). Allowed under
    /// `R_0` for `N >= 3`, and classified as [`Defect::SideSolution`] under
    /// `R_strict` (or when `N == 1`).
    pub final_move_yozume: bool,
    /// Explicit record of unverified ranges (REQ-005).
    pub unverified: Unverified,
    /// Versioned convention ruleset applied to composition evaluation (REQ-003).
    pub ruleset: ConventionRuleset,
    /// Explicit convention notes (non-defect policy observations, undetermined
    /// convention criteria, unchecked convention domains, and the board-only
    /// author-intent disclaimer).
    pub convention_notes: Vec<ConventionNote>,
}

fn ruleset_notes(ruleset: &ConventionRuleset) -> Vec<ConventionNote> {
    let mut notes = Vec::new();
    match ruleset.same_length_surplus_hand {
        SameLengthSurplusPolicy::Undetermined => {
            notes.push(ConventionNote::SameLengthSurplusPolicyUndetermined);
        }
        SameLengthSurplusPolicy::Defect | SameLengthSurplusPolicy::AllowedNote => {
            notes.push(ConventionNote::SameLengthSurplusNotChecked);
        }
    }
    match ruleset.variable_length_defence {
        VariableLengthPolicy::Undetermined => {
            notes.push(ConventionNote::VariableLengthPolicyUndetermined);
        }
        VariableLengthPolicy::Defect | VariableLengthPolicy::AllowedNote => {
            notes.push(ConventionNote::VariableLengthNotChecked);
        }
    }
    notes.push(ConventionNote::AuthorIntentNotAssertedFromBoard);
    notes
}

/// Classify proven derivation flags into defects and convention notes under an
/// explicit, versioned [`ConventionRuleset`] (REQ-003 / REQ-005).
///
/// - `NonLimitedDefence` is decided by [`SakuiFlags::defender_uniqueness`],
///   not by [`SakuiFlags::variations`]: `variations` also counts *shorter*
///   defender alternatives, which are normal composition variations.
/// - `flags.surplus` is main-line surplus hand (`本手順駒余り`), which is
///   always [`Defect::SurplusHand`]. Same-length alternative surplus hand
///   (`同手数駒余り`, governed by `ruleset.same_length_surplus_hand`) is
///   tracked separately via [`ConventionNote`] until dedicated checking exists.
pub fn classify_defects_with_ruleset(
    flags: &SakuiFlags,
    ruleset: &ConventionRuleset,
) -> (Vec<Defect>, Vec<ConventionNote>) {
    let mut defects = Vec::new();
    let side_solution_defect = match ruleset.uniqueness {
        UniquenessPolicy::R0 => flags.tsumekawari,
        UniquenessPolicy::RStrict => flags.tsumekawari || flags.final_move_yozume,
    };
    if side_solution_defect {
        defects.push(Defect::SideSolution);
    }
    if flags.defender_uniqueness == DefenderUniqueness::NotUnique
        && ruleset.non_limited_defence == NonLimitedDefencePolicy::Defect
    {
        defects.push(Defect::NonLimitedDefence);
    }
    if flags.surplus && !flags.surplus_undetermined {
        defects.push(Defect::SurplusHand);
    }
    let notes = ruleset_notes(ruleset);
    (defects, notes)
}

/// True when `ruleset` classifies an extra condition (`Extra_R`: equal-length
/// defender variation, same-length alternative surplus hand, or variable-length
/// defence) as a defect, and that condition is either undetermined or not yet
/// checked by the current engine (PR #229 review #2 P1).
///
/// Under default `R_0` (`ConventionRuleset::DEFAULT`) and `R_strict`
/// (`ConventionRuleset::STRICT`), none of these extra conditions are defects,
/// so this returns `false` and leaves `R_0` / `R_strict` completeness
/// unchanged.
pub const fn extra_conditions_undetermined(
    ruleset: &ConventionRuleset,
    defender_uniqueness: DefenderUniqueness,
) -> bool {
    let non_limited_undetermined =
        matches!(ruleset.non_limited_defence, NonLimitedDefencePolicy::Defect)
            && matches!(defender_uniqueness, DefenderUniqueness::Undetermined);
    let same_length_surplus_unchecked = matches!(
        ruleset.same_length_surplus_hand,
        SameLengthSurplusPolicy::Defect
    );
    let variable_length_unchecked = matches!(
        ruleset.variable_length_defence,
        VariableLengthPolicy::Defect
    );
    non_limited_undetermined || same_length_surplus_unchecked || variable_length_unchecked
}

/// Compute [`Completeness`] from already-evaluated ruleset defects and
/// ruleset-specific undetermined flags (#222 §5 / PR #229 P1-3).
pub fn classify_completeness(
    defects: &[Defect],
    yozume_undetermined: bool,
    surplus_undetermined: bool,
) -> Completeness {
    classify_completeness_with_extra(defects, yozume_undetermined, surplus_undetermined, false)
}

/// Compute [`Completeness`] from already-evaluated ruleset defects, core
/// `#222 §5` undetermined flags (`yozume_undetermined`, `surplus_undetermined`),
/// and ruleset-required extra-condition undetermined/unchecked state
/// (`extra_undetermined`, e.g., `ConventionRuleset::STRICT_DEFENDER`).
pub fn classify_completeness_with_extra(
    defects: &[Defect],
    yozume_undetermined: bool,
    surplus_undetermined: bool,
    extra_undetermined: bool,
) -> Completeness {
    if !defects.is_empty() {
        Completeness::Incomplete
    } else if yozume_undetermined || surplus_undetermined || extra_undetermined {
        Completeness::Unknown
    } else {
        Completeness::CompleteWithNotes
    }
}

#[cfg(test)]
fn classify_defects(flags: &SakuiFlags) -> Vec<Defect> {
    classify_defects_with_ruleset(flags, &ConventionRuleset::DEFAULT).0
}

/// Check the completeness of a position under [`ConventionRuleset::DEFAULT`].
///
/// This reuses the proven strict forced-mate upper bound, strict-model representative
/// line, operational shortened candidate line, and alternative verdicts
/// ([`crate::derive::derive_sakui`]) and reclassifies them under the
/// completeness contract above. The solve result and the completeness
/// assessment are returned separately.
pub fn check_composition(board: &Board, node_limit: u64, alt_budget: u64) -> CheckResult {
    check_composition_with_ruleset(board, node_limit, alt_budget, &ConventionRuleset::DEFAULT)
}

/// Check the completeness of a position under an explicit, versioned
/// [`ConventionRuleset`] separated from search (REQ-003).
pub fn check_composition_with_ruleset(
    board: &Board,
    node_limit: u64,
    alt_budget: u64,
    ruleset: &ConventionRuleset,
) -> CheckResult {
    classify_check_outcome(board, derive_sakui(board, node_limit, alt_budget), ruleset)
}

/// Classify a [`DeriveOutcome`] for `board` under an explicit, versioned
/// [`ConventionRuleset`] into a [`CheckResult`].
///
/// [`check_composition_with_ruleset`] delegates directly to this function
/// without duplicating any classification logic.
pub fn classify_check_outcome(
    board: &Board,
    outcome: DeriveOutcome,
    ruleset: &ConventionRuleset,
) -> CheckResult {
    match outcome {
        DeriveOutcome::NoMate => CheckResult {
            mate_status: MateStatus::NoMate,
            solution: None,
            candidate_status: None,
            completeness: Completeness::Unknown,
            defects: Vec::new(),
            variations: false,
            non_limited_defence: false,
            final_move_yozume: false,
            unverified: Unverified {
                convention_policy_undetermined: ruleset.has_undetermined_policy(),
                ..Unverified::default()
            },
            ruleset: *ruleset,
            convention_notes: ruleset_notes(ruleset),
        },
        DeriveOutcome::Unknown => CheckResult {
            mate_status: MateStatus::Unknown,
            solution: None,
            candidate_status: None,
            completeness: Completeness::Unknown,
            defects: Vec::new(),
            variations: false,
            non_limited_defence: false,
            final_move_yozume: false,
            unverified: Unverified {
                convention_policy_undetermined: ruleset.has_undetermined_policy(),
                ..Unverified::default()
            },
            ruleset: *ruleset,
            convention_notes: ruleset_notes(ruleset),
        },
        DeriveOutcome::Derived(d) => {
            let nominal_len = d.line.len();
            let (defects, convention_notes) = classify_defects_with_ruleset(&d.flags, ruleset);
            let yozume_undetermined = d
                .yozume
                .is_undetermined_under(nominal_len, ruleset.uniqueness);
            let extra_undetermined =
                extra_conditions_undetermined(ruleset, d.flags.defender_uniqueness);
            let completeness = classify_completeness_with_extra(
                &defects,
                yozume_undetermined,
                d.flags.surplus_undetermined,
                extra_undetermined,
            );
            let unknown_alternatives: usize = d
                .report
                .defences
                .iter()
                .chain(&d.report.attackers)
                .map(|a| a.unknown_alternatives)
                .sum();
            let root_is_attacker_not_mated = !is_mated(board);
            // Attribute independent ProofDag certification strictly to
            // `d.covering_upper_bound` (`U = vp.upper_bound`); when bounded
            // `(n, r)` refinement completed (`d.value_refined`), `d.value.plies`
            // (`V`) is carried separately in `lengths.strict_refined` as
            // `RefinedNotIndependentlyCertified`.
            let cert_ref =
                CertificateRef::covering_proof_dag(d.proof_dag_nodes, d.covering_upper_bound);
            let refined_plies = d.value_refined.then_some(d.value.plies);
            let lengths = LengthBreakdown::from_derived(
                d.covering_upper_bound,
                refined_plies,
                nominal_len,
                root_is_attacker_not_mated,
                cert_ref,
                ruleset,
            );
            let nominal_certified = lengths.composition_evaluated.certification.is_certified();
            let candidate_status = d.candidate_status;
            CheckResult {
                mate_status: MateStatus::ProvenMate,
                solution: Some(Solution {
                    nominal_len,
                    nominal_certified,
                    line: d.line,
                    strict_line: d.strict_line,
                    candidate_status,
                    proven_bound_strict: d.bound,
                    lengths,
                    author_intent_asserted: ruleset.author_intent.asserts_intent(),
                }),
                candidate_status: Some(candidate_status),
                completeness,
                defects,
                variations: d.flags.variations,
                non_limited_defence: d.flags.defender_uniqueness == DefenderUniqueness::NotUnique,
                final_move_yozume: d.flags.final_move_yozume,
                unverified: Unverified {
                    report_holds: Some(d.report.holds),
                    unknown_alternatives,
                    defender_uniqueness_undetermined: d.flags.defender_uniqueness
                        == DefenderUniqueness::Undetermined,
                    surplus_undetermined: d.flags.surplus_undetermined,
                    yozume_undetermined,
                    convention_policy_undetermined: ruleset.has_undetermined_policy(),
                },
                ruleset: *ruleset,
                convention_notes,
            }
        }
    }
}

/// Format a [`CheckResult`] for CLI `--check` output, keeping the
/// independently certified covering `ProofDag` bound (`lengths.strict`), any
/// separately reported `(n, r)` refinement bound (`lengths.strict_refined`),
/// the operational candidate (`[convention_candidate]`), candidate certification
/// (`[candidate_certification]`), and completeness (`[completeness]`) strictly
/// separated.
pub fn format_check_report(r: &CheckResult) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "ruleset: {}", r.ruleset);
    let _ = writeln!(out, "mate_status: {}", r.mate_status.as_str());
    match &r.solution {
        Some(sol) => {
            let strict_usi: Vec<String> = sol.strict_line.iter().map(|m| m.to_usi()).collect();
            let usi: Vec<String> = sol.line.iter().map(|m| m.to_usi()).collect();
            let certified = if sol.nominal_certified {
                "certified"
            } else {
                "uncertified"
            };

            let strict_cert_note = match &sol.lengths.strict.certificate_ref {
                Some(cert_ref) => format!(
                    "{}, cert={cert_ref}",
                    sol.lengths.strict.certification.as_str()
                ),
                None => sol.lengths.strict.certification.as_str().to_string(),
            };
            let _ = writeln!(out, "[mate_proof]");
            match sol.lengths.strict.bounds.upper {
                Some(u) => {
                    let _ = writeln!(out, "mate_bound_strict: <= {u} plies ({strict_cert_note})");
                }
                None => {
                    let _ = writeln!(out, "mate_bound_strict: unknown ({strict_cert_note})");
                }
            }
            if let Some(ref refined) = sol.lengths.strict_refined {
                match refined.observed {
                    Some(v) => {
                        let _ = writeln!(
                            out,
                            "mate_bound_strict_refined: <= {v} plies ({}, rule={})",
                            refined.certification.as_str(),
                            refined.applied_rule
                        );
                    }
                    None => {
                        let _ = writeln!(
                            out,
                            "mate_bound_strict_refined: unknown ({}, rule={})",
                            refined.certification.as_str(),
                            refined.applied_rule
                        );
                    }
                }
            }
            let _ = writeln!(
                out,
                "strict_representative_line: strict-model representative line ({} plies; not a standalone forced-mate proof): {}",
                sol.strict_line.len(),
                strict_usi.join(" ")
            );
            let _ = writeln!(out, "length.strict: {}", sol.lengths.strict);
            if let Some(ref refined) = sol.lengths.strict_refined {
                let _ = writeln!(out, "length.strict_refined: {refined}");
            }

            let _ = writeln!(out, "[convention_candidate]");
            if sol.line.len() < sol.strict_line.len() {
                let _ = writeln!(
                    out,
                    "candidate_line: operational shortened line (candidate, status={}): {} plies: {}",
                    sol.candidate_status.kind_str(),
                    sol.nominal_len,
                    usi.join(" ")
                );
            } else {
                let _ = writeln!(
                    out,
                    "candidate_line: operational candidate line (status={}): {} plies: {}",
                    sol.candidate_status.kind_str(),
                    sol.nominal_len,
                    usi.join(" ")
                );
            }
            let _ = writeln!(
                out,
                "solution: nominal mate in {}: {} (proven_bound_strict={}, nominal_certified={})",
                sol.nominal_len,
                usi.join(" "),
                sol.proven_bound_strict,
                certified
            );
            let _ = writeln!(
                out,
                "length.mudaai_excluded: {}",
                sol.lengths.mudaai_excluded
            );
            let _ = writeln!(
                out,
                "length.composition_evaluated: {}",
                sol.lengths.composition_evaluated
            );
            let _ = writeln!(
                out,
                "author_intent_asserted: {}",
                sol.author_intent_asserted
            );

            let _ = writeln!(out, "[candidate_certification]");
            let _ = writeln!(out, "candidate_status: {}", sol.candidate_status);
        }
        None => {
            let unknown = LengthBreakdown::unknown(&r.ruleset);
            let none_label = match r.mate_status {
                MateStatus::NoMate => "none (no mate)",
                MateStatus::Unknown | MateStatus::ProvenMate => "none (unknown)",
            };

            let _ = writeln!(out, "[mate_proof]");
            let _ = writeln!(out, "mate_bound_strict: {none_label}");
            let _ = writeln!(out, "strict_representative_line: {none_label}");
            let _ = writeln!(out, "length.strict: {}", unknown.strict);

            let _ = writeln!(out, "[convention_candidate]");
            let _ = writeln!(out, "candidate_line: {none_label}");
            let _ = writeln!(out, "solution: {none_label}");
            let _ = writeln!(out, "length.mudaai_excluded: {}", unknown.mudaai_excluded);
            let _ = writeln!(
                out,
                "length.composition_evaluated: {}",
                unknown.composition_evaluated
            );
            let _ = writeln!(out, "author_intent_asserted: false");

            let _ = writeln!(out, "[candidate_certification]");
            match r.mate_status {
                MateStatus::NoMate => {
                    let _ = writeln!(out, "candidate_status: none (no mate)");
                }
                MateStatus::Unknown | MateStatus::ProvenMate => {
                    let _ = writeln!(out, "candidate_status: undetermined (mate_unknown)");
                }
            }
        }
    }
    let _ = writeln!(out, "[completeness]");
    let _ = writeln!(out, "completeness: {:?}", r.completeness);
    if r.defects.is_empty() {
        let _ = writeln!(out, "defects: none");
    } else {
        let ds: Vec<String> = r.defects.iter().map(|d| format!("{d:?}")).collect();
        let _ = writeln!(out, "defects: {}", ds.join(", "));
    }
    if r.convention_notes.is_empty() {
        let _ = writeln!(out, "convention_notes: none");
    } else {
        let ns: Vec<&str> = r.convention_notes.iter().map(|n| n.as_str()).collect();
        let _ = writeln!(out, "convention_notes: {}", ns.join(", "));
    }
    let _ = writeln!(out, "variations: {}", r.variations);
    let holds = match r.unverified.report_holds {
        Some(true) => "true",
        Some(false) => "false",
        None => "none",
    };
    let _ = writeln!(
        out,
        "unverified: report_holds={} unknown_alternatives={} defender_unique_undetermined={} convention_policy_undetermined={} surplus_undetermined={}",
        holds,
        r.unverified.unknown_alternatives,
        r.unverified.defender_uniqueness_undetermined,
        r.unverified.convention_policy_undetermined,
        r.unverified.surplus_undetermined
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(variations: bool, defender_uniqueness: DefenderUniqueness) -> SakuiFlags {
        SakuiFlags {
            unique: true,
            defender_uniqueness,
            strict_unique: defender_uniqueness == DefenderUniqueness::Unique,
            tsumekawari: false,
            final_move_yozume: false,
            yozume_undetermined: false,
            variations,
            surplus: false,
            surplus_undetermined: false,
        }
    }

    // z082-type regression: the composed line has shorter defender variations
    // (`variations == true`) but no equal-length one, so it is not a defect.
    #[test]
    fn short_variations_are_not_non_limited() {
        let f = flags(true, DefenderUniqueness::Unique);
        assert!(classify_defects(&f).is_empty());
    }

    // Under #222 §5 `R_0` (`Extra_{R_0} == true`), equal-length defender
    // variation (`変同`) is a detection fact, not a defect; under an individual
    // ruleset opting into `NonLimitedDefencePolicy::Defect` (`STRICT_DEFENDER`),
    // it is classified as `Defect::NonLimitedDefence`.
    #[test]
    fn equal_length_variation_is_non_limited() {
        let f = flags(false, DefenderUniqueness::NotUnique);
        assert!(classify_defects(&f).is_empty());
        let (strict_defects, _) =
            classify_defects_with_ruleset(&f, &ConventionRuleset::STRICT_DEFENDER);
        assert_eq!(strict_defects, vec![Defect::NonLimitedDefence]);
    }

    // Unproven uniqueness must not be reported as a defect.
    #[test]
    fn undetermined_uniqueness_is_not_a_defect() {
        let f = flags(true, DefenderUniqueness::Undetermined);
        assert!(classify_defects(&f).is_empty());
    }

    // Unrefined / undetermined surplus must never emit Defect::SurplusHand.
    #[test]
    fn undetermined_surplus_is_not_a_defect() {
        let mut f = flags(false, DefenderUniqueness::Unique);
        f.surplus = true;
        f.surplus_undetermined = true;
        assert!(classify_defects(&f).is_empty());
    }

    #[test]
    fn mainline_surplus_is_always_defect_and_same_length_surplus_is_tracked_separately() {
        let mut f = flags(false, DefenderUniqueness::Unique);
        f.surplus = true;

        let (defects_default, notes_default) =
            classify_defects_with_ruleset(&f, &ConventionRuleset::DEFAULT);
        assert_eq!(defects_default, vec![Defect::SurplusHand]);
        assert!(notes_default.contains(&ConventionNote::SameLengthSurplusNotChecked));
        assert!(notes_default.contains(&ConventionNote::VariableLengthPolicyUndetermined));
        assert!(notes_default.contains(&ConventionNote::AuthorIntentNotAssertedFromBoard));

        // Even under SURPLUS_ALLOWED_NOTE (which governs 同手数駒余り),
        // main-line surplus hand (本手順駒余り) remains Defect::SurplusHand.
        let (defects_note, notes_note) =
            classify_defects_with_ruleset(&f, &ConventionRuleset::SURPLUS_ALLOWED_NOTE);
        assert_eq!(defects_note, vec![Defect::SurplusHand]);
        assert!(notes_note.contains(&ConventionNote::SameLengthSurplusNotChecked));
        assert!(notes_note.contains(&ConventionNote::VariableLengthPolicyUndetermined));
        assert!(notes_note.contains(&ConventionNote::AuthorIntentNotAssertedFromBoard));

        let undetermined_ruleset = ConventionRuleset {
            same_length_surplus_hand: SameLengthSurplusPolicy::Undetermined,
            ..ConventionRuleset::DEFAULT
        };
        let (defects_und, notes_und) = classify_defects_with_ruleset(&f, &undetermined_ruleset);
        assert_eq!(defects_und, vec![Defect::SurplusHand]);
        assert!(notes_und.contains(&ConventionNote::SameLengthSurplusPolicyUndetermined));
    }
}
