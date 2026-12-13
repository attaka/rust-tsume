//! Independent composition-completeness check, separated from solving
//! (REQ-001), with a conservative completeness classification (REQ-005) and
//! versioned convention rulesets + separated mate-length reporting (REQ-003).
//!
//! `solve` answers "is there a mate, and how long?"; `check` answers
//! "is this a complete, defect-free work?". The two are deliberately kept
//! in separate types so a bounded or incomplete completeness assessment can
//! never be confused with the (already certified) solve result.
//!
//! # Four-Predicate Separation (Issue #257, B改)
//!
//! 1. **Basic-model equal-length variation detection**
//!    ([`CheckResult::basic_equal_length_variation`],
//!    [`BasicEqualLengthDetection`]): all-legal basic model (`BasicAllLegal`,
//!    `#222 §2・§3`), NO futile-interposition exclusion.
//! 2. **Composition-evaluation futile-interposition classification `U(x)`**
//!    ([`crate::sakui::FutileStatus`] on `AlternativeVerdict`): `Futile` /
//!    `NotFutile` / `Undetermined` (`#222 §4`; moving interpositions with a
//!    checking capture remain `Undetermined` and never silently default to
//!    `NotFutile`).
//! 3. **REQ-002 baseline-value-preserving pair** (`crate::priced_graph`,
//!    `SEMANTICS.md §4.2`): defined over all `I(P)` including moving
//!    interpositions, separate from `U(x)`.
//! 4. **Convention-based completeness and defect evaluation** (this module):
//!    [`CheckResult::non_limited_defence`], [`Defect::NonLimitedDefence`], and
//!    [`Completeness`] follow [`DefenderUniqueness`] (computed from Predicate 2)
//!    and [`ConventionRuleset`]. When an interposition stays `Undetermined`,
//!    `basic_equal_length_variation == Detected` alone NEVER confirms
//!    [`Defect::NonLimitedDefence`] — under `NonLimitedDefencePolicy::Defect`
//!    (`STRICT_DEFENDER`) completeness stays [`Completeness::Unknown`] unless
//!    another independent defect is proven.

use crate::board::{Board, Move};
use crate::convention::{
    CertificateRef, ConventionNote, ConventionRuleset, LengthBreakdown, NonLimitedDefencePolicy,
    SameLengthSurplusPolicy, UniquenessPolicy, VariableLengthPolicy,
};
use crate::derive::{
    derive_sakui_controlled, SakuiFlags, SakuiOutcome as DeriveOutcome, Stage4To7Usage,
};
use crate::movegen::is_mated;
use crate::sakui::{BasicEqualLengthDetection, DefenderUniqueness, VariationClassificationReport};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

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
/// Soundness contract (REQ-005; supervisor decision 2026-12-13): "no defect
/// was detected" and "absence of defects was proven" are distinct claims and
/// must never be conflated. Classification follows this priority order
/// (`Incomplete` > `Unknown` > `CompleteWithNotes` / `Complete`):
///
/// | proven defect | required item undetermined | allowed notes | result |
/// |---|---|---|---|
/// | yes | any | any | [`Completeness::Incomplete`] |
/// | no | yes | any | [`Completeness::Unknown`] |
/// | no | no | yes | [`Completeness::CompleteWithNotes`] |
/// | no | no | no | [`Completeness::Complete`] |
///
/// - [`Completeness::Incomplete`] requires at least one *proven* defect; it
///   is reported even when other required items remain undetermined.
/// - [`Completeness::Unknown`] means no defect was proven but at least one
///   required verification item is undetermined (or no solution was proven
///   at all). It is never a claim of defect-freeness. Determined results,
///   variations, notes, and the undetermined items themselves are preserved
///   in [`CheckResult`] alongside it.
/// - [`Completeness::CompleteWithNotes`] means completeness itself is
///   *proven* (every required item determined, no defect) and only allowed
///   notes remain (e.g. 変別 or other convention notes). It is not a verdict
///   that tolerates uncertainty.
/// - [`Completeness::Complete`] means every required item is determined, no
///   defect was proven, and no allowed notes remain. The current check path
///   always records convention notes, so this variant is produced only when
///   a caller establishes the no-notes case explicitly (see
///   [`classify_completeness_with_notes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completeness {
    /// Every required item determined, no defect, no allowed notes.
    Complete,
    /// Completeness proven (every required item determined, no defect) with
    /// only allowed notes (e.g. 変別) remaining.
    CompleteWithNotes,
    /// At least one defect was proven.
    Incomplete,
    /// No defect proven, but a required item is undetermined (or no solution
    /// was proven).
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
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    /// Nominal (mudaai-filtered) longest-defence line. Empty when
    /// [`Solution::nominal_filtered`] is `false` (Stage 4 filtering aborted),
    /// so an unfiltered raw PV is never presented as the post-filtering
    /// nominal/sakui line.
    pub line: Vec<Move>,
    /// Raw (unfiltered) proven line from the covering proof / `(n, r)`
    /// refinement, preserved even when Stage 4 filtering aborts.
    pub raw_line: Vec<Move>,
    /// Nominal mate length (`Some(line.len())`) when Stage 4 mudaai filtering
    /// completed; `None` when Stage 4 filtering aborted so an unfiltered raw
    /// PV length is never returned as the post-filtering nominal length. Even
    /// when `Some`, this is an operational derivation (not certified); reported
    /// as `nominal_certified=uncertified` at the CLI.
    pub nominal_len: Option<usize>,
    /// True iff Stage 4 mudaai filtering completed (`nominal_len.is_some()`).
    pub nominal_filtered: bool,
    /// Whether [`Solution::nominal_len`] is certified, derived directly from
    /// [`LengthBreakdown::composition_evaluated`]. Always `false` for the
    /// current operational derivation (C2 naming: `nominal_certified`).
    pub nominal_certified: bool,
    /// Proven forced-mate upper bound under strict (mudaai-allowing) rules
    /// (C2 name: `proven_bound_strict`). May exceed `nominal_len` when
    /// futile interpositions lengthen the strict value (REQ-003: report both
    /// separately).
    pub proven_bound_strict: usize,
    /// Separated strict, mudaai-excluded, and composition-evaluated lengths
    /// with explicit claim kinds, bounds, certification status, applied rules,
    /// and certificate references (REQ-003).
    pub lengths: LengthBreakdown,
    /// Whether composer intent (`作者の意図`) is asserted, derived directly
    /// from [`ConventionRuleset::author_intent`]. Always `false` for
    /// board-only derivation (REQ-003).
    pub author_intent_asserted: bool,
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
    /// True when Stage 4 (`mudaai::filter_pv_controlled`) aborted due to
    /// budget, deadline, or cancellation, leaving the nominal line and
    /// nominal length undetermined.
    pub nominal_filter_undetermined: bool,
    /// True when the composition-evaluation equal-length variation check did
    /// not resolve (`SakuiFlags::defender_uniqueness == Undetermined`), either
    /// due to budget/cancellation or because a defender interposition's
    /// futility classification `U(x)` stayed `FutileStatus::Undetermined` (e.g.,
    /// a moving interposition with a checking capture). In that case neither
    /// [`Defect::NonLimitedDefence`] nor its absence is established.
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
#[derive(Debug, Clone, PartialEq)]
pub struct CheckResult {
    /// Three-valued mate outcome (`ProvenMate` / `NoMate` / `Unknown`),
    /// preserved separately from completeness so disproof and timeout are
    /// never conflated.
    pub mate_status: MateStatus,
    /// Solve result, when a mate was proven.
    pub solution: Option<Solution>,
    /// Completeness assessment.
    pub completeness: Completeness,
    /// Proven defects (non-empty iff `completeness == Incomplete`).
    pub defects: Vec<Defect>,
    /// Defender variations: some alternative defence also mates within the
    /// nominal remaining length (of any length). This is a *detection fact*,
    /// reported separately from defect evaluation (REQ-005 / #222 §5).
    pub variations: bool,
    /// Predicate 1 (Issue #257 / #222 §2・§3): basic-model equal-length defender
    /// variation detection (`CountingModel::BasicAllLegal`, NO futile-interposition
    /// exclusion). Kept strictly separate from composition-evaluation
    /// [`CheckResult::non_limited_defence`] and defect confirmation
    /// (`Defect::NonLimitedDefence`): `Detected` here never confirms a defect by itself.
    pub basic_equal_length_variation: BasicEqualLengthDetection,
    /// Composition-evaluation (mudaai-excluded) equal-length defender variation
    /// (`変同`, `SakuiFlags::defender_uniqueness == DefenderUniqueness::NotUnique`):
    /// true only when an alternative defence is proven `FutileStatus::NotFutile`
    /// and mates in the chosen continuation length. Allowed under `R_0`
    /// (`Extra_{R_0} == true`), and classified as [`Defect::NonLimitedDefence`]
    /// only when the applied ruleset sets `NonLimitedDefencePolicy::Defect`
    /// (e.g., `ConventionRuleset::STRICT_DEFENDER`).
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
    /// Evidence-backed variation classification (`変長`・`変同`・`同手数駒余り`・`変別`,
    /// Issue #220 / #222 §3), populated when a mate solution was derived.
    pub variation_classification: Option<VariationClassificationReport>,
}

fn ruleset_notes(ruleset: &ConventionRuleset) -> Vec<ConventionNote> {
    ruleset_notes_with_classification(ruleset, None)
}

fn ruleset_notes_with_classification(
    ruleset: &ConventionRuleset,
    vc: Option<&VariationClassificationReport>,
) -> Vec<ConventionNote> {
    let determined_vc = vc.filter(|r| r.all_defender_branches_determined());
    let mut notes = Vec::new();
    match ruleset.same_length_surplus_hand {
        SameLengthSurplusPolicy::Undetermined => {
            notes.push(ConventionNote::SameLengthSurplusPolicyUndetermined);
        }
        SameLengthSurplusPolicy::Defect | SameLengthSurplusPolicy::AllowedNote => {
            match determined_vc {
                None => notes.push(ConventionNote::SameLengthSurplusNotChecked),
                Some(r) if !r.same_length_surplus_branches().is_empty() => {
                    notes.push(ConventionNote::SameLengthSurplusDetectedPolicyNotApplied);
                }
                Some(_) => {}
            }
        }
    }
    match ruleset.variable_length_defence {
        VariableLengthPolicy::Undetermined => {
            notes.push(ConventionNote::VariableLengthPolicyUndetermined);
        }
        VariableLengthPolicy::Defect | VariableLengthPolicy::AllowedNote => match determined_vc {
            None => notes.push(ConventionNote::VariableLengthNotChecked),
            Some(r) if !r.hencho_branches().is_empty() => {
                notes.push(ConventionNote::VariableLengthDetectedPolicyNotApplied);
            }
            Some(_) => {}
        },
    }
    notes.push(ConventionNote::AuthorIntentNotAssertedFromBoard);
    notes
}

/// Classify proven derivation flags into defects and convention notes under an
/// explicit, versioned [`ConventionRuleset`] (REQ-003 / REQ-005).
///
/// - `NonLimitedDefence` (Predicate 4) is decided ONLY by composition-evaluation
///   [`SakuiFlags::defender_uniqueness`] (`DefenderUniqueness::NotUnique`, i.e.,
///   an alternative defence proven `FutileStatus::NotFutile` and mating in the
///   chosen continuation length), never by [`SakuiFlags::variations`] and never
///   by basic-model detection (`BasicEqualLengthDetection::Detected`) alone when
///   an interposition's futility `U(x)` is `Undetermined` or `Futile`.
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
///
/// This entry point does not receive note information and therefore assumes
/// allowed notes are present: a fully determined, defect-free input yields
/// [`Completeness::CompleteWithNotes`], never [`Completeness::Complete`].
/// Callers that can establish the no-notes case must use
/// [`classify_completeness_with_notes`] instead.
pub fn classify_completeness_with_extra(
    defects: &[Defect],
    yozume_undetermined: bool,
    surplus_undetermined: bool,
    extra_undetermined: bool,
) -> Completeness {
    classify_completeness_with_notes(
        defects,
        yozume_undetermined,
        surplus_undetermined,
        extra_undetermined,
        true,
    )
}

/// Compute [`Completeness`] under the full priority contract documented on
/// [`Completeness`] (supervisor decision 2026-12-13):
/// `Incomplete` (proven defect, regardless of undetermined items) >
/// `Unknown` (no proven defect, but a required item undetermined) >
/// `CompleteWithNotes` (all determined, no defect, allowed notes present) >
/// `Complete` (all determined, no defect, no notes).
///
/// `notes_present` records allowed notes only (e.g. 変別, permitted
/// variations, convention notes). Undetermined or unchecked criteria are
/// not notes; they must be passed through the `*_undetermined` flags so
/// they yield `Unknown`, never `CompleteWithNotes`.
pub fn classify_completeness_with_notes(
    defects: &[Defect],
    yozume_undetermined: bool,
    surplus_undetermined: bool,
    extra_undetermined: bool,
    notes_present: bool,
) -> Completeness {
    if !defects.is_empty() {
        Completeness::Incomplete
    } else if yozume_undetermined || surplus_undetermined || extra_undetermined {
        Completeness::Unknown
    } else if notes_present {
        Completeness::CompleteWithNotes
    } else {
        Completeness::Complete
    }
}

#[cfg(test)]
fn classify_defects(flags: &SakuiFlags) -> Vec<Defect> {
    classify_defects_with_ruleset(flags, &ConventionRuleset::DEFAULT).0
}

/// Check the completeness of a position under [`ConventionRuleset::DEFAULT`].
///
/// This reuses the solver-derived composed line and alternative verdicts
/// ([`crate::derive::derive_sakui`]) and reclassifies them under the
/// completeness contract above. The solve result and the completeness
/// assessment are returned separately.
///
/// `alt_budget` is the cumulative executed-node budget shared across
/// Stages 4–7 (`filter_pv_controlled`, `verify_sakui_controlled`,
/// `analyze_line_controlled`, and `check_yozume_on_p_star`), with sequential
/// subtraction and anti-starvation caps (`remaining / 4` for Stage 5 and
/// `remaining / 3` for Stage 7, leaving the entire remainder for Stage 6).
pub fn check_composition(board: &Board, node_limit: u64, alt_budget: u64) -> CheckResult {
    check_composition_with_ruleset(board, node_limit, alt_budget, &ConventionRuleset::DEFAULT)
}

/// Check the completeness of a position under an explicit, versioned
/// [`ConventionRuleset`] separated from search (REQ-003).
///
/// `alt_budget` is shared cumulatively across Stages 4–7 (see
/// [`check_composition`]).
pub fn check_composition_with_ruleset(
    board: &Board,
    node_limit: u64,
    alt_budget: u64,
    ruleset: &ConventionRuleset,
) -> CheckResult {
    check_composition_with_control(board, node_limit, alt_budget, ruleset, None, None)
}

/// Controlled form of [`check_composition_with_ruleset`] that propagates
/// cancellation (`stop`) and a wall-clock `deadline` through all derivation
/// and verification stages (Stages 1–7).
///
/// `alt_budget` is the cumulative executed-node budget shared across
/// Stages 4–7 (`stage4 + stage5 + stage6 + stage7 <= alt_budget` strictly,
/// excluding rejected over-budget probe attempts).
pub fn check_composition_with_control(
    board: &Board,
    node_limit: u64,
    alt_budget: u64,
    ruleset: &ConventionRuleset,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> CheckResult {
    check_composition_with_control_and_usage(board, node_limit, alt_budget, ruleset, stop, deadline)
        .0
}

/// Controlled form of [`check_composition_with_ruleset`] that also returns
/// the cumulative Stages 4–7 executed-node usage accounted against
/// `alt_budget`.
pub fn check_composition_with_control_and_usage(
    board: &Board,
    node_limit: u64,
    alt_budget: u64,
    ruleset: &ConventionRuleset,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (CheckResult, Stage4To7Usage) {
    let outcome = derive_sakui_controlled(board, node_limit, alt_budget, stop, deadline);
    let usage = match &outcome {
        DeriveOutcome::Derived(d) => d.stage4_to_7_usage,
        DeriveOutcome::NoMate | DeriveOutcome::Unknown => Stage4To7Usage::default(),
    };
    (classify_check_outcome(board, outcome, ruleset), usage)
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
            completeness: Completeness::Unknown,
            defects: Vec::new(),
            variations: false,
            basic_equal_length_variation: BasicEqualLengthDetection::Undetermined,
            non_limited_defence: false,
            final_move_yozume: false,
            unverified: Unverified {
                convention_policy_undetermined: ruleset.has_undetermined_policy(),
                ..Unverified::default()
            },
            ruleset: *ruleset,
            convention_notes: ruleset_notes(ruleset),
            variation_classification: None,
        },
        DeriveOutcome::Unknown => CheckResult {
            mate_status: MateStatus::Unknown,
            solution: None,
            completeness: Completeness::Unknown,
            defects: Vec::new(),
            variations: false,
            basic_equal_length_variation: BasicEqualLengthDetection::Undetermined,
            non_limited_defence: false,
            final_move_yozume: false,
            unverified: Unverified {
                convention_policy_undetermined: ruleset.has_undetermined_policy(),
                ..Unverified::default()
            },
            ruleset: *ruleset,
            convention_notes: ruleset_notes(ruleset),
            variation_classification: None,
        },
        DeriveOutcome::Derived(d) => {
            let nominal_len = (!d.filter_aborted).then_some(d.line.len());
            let (defects, _) = classify_defects_with_ruleset(&d.flags, ruleset);
            let mut variation_classification = d.variation_classification;
            variation_classification.ruleset = *ruleset;
            let basic_equal_length_variation =
                variation_classification.basic_equal_length_detection();
            let convention_notes =
                ruleset_notes_with_classification(ruleset, Some(&variation_classification));
            let yozume_undetermined = d.filter_aborted
                || d.yozume
                    .is_undetermined_under(d.line.len(), ruleset.uniqueness);
            let extra_undetermined =
                extra_conditions_undetermined(ruleset, d.flags.defender_uniqueness);
            // Allowed notes (convention notes, permitted variations,
            // final-move 余詰 under R0) distinguish CompleteWithNotes from
            // Complete; undetermined required items yield Unknown above
            // either way (2026-12-13 completeness contract).
            let notes_present =
                !convention_notes.is_empty() || d.flags.variations || d.flags.final_move_yozume;
            let completeness = classify_completeness_with_notes(
                &defects,
                yozume_undetermined,
                d.flags.surplus_undetermined || d.filter_aborted,
                extra_undetermined,
                notes_present,
            );
            let unknown_alternatives: usize = d
                .report
                .defences
                .iter()
                .chain(&d.report.attackers)
                .map(|a| a.unknown_alternatives)
                .sum();
            let root_is_attacker_not_mated = !is_mated(board);
            let cert_ref = CertificateRef::covering_proof_dag(d.proof_dag_nodes);
            let lengths = LengthBreakdown::from_derived(
                d.bound,
                nominal_len,
                root_is_attacker_not_mated,
                cert_ref,
                ruleset,
            );
            let nominal_certified = lengths.composition_evaluated.certification.is_certified();
            CheckResult {
                mate_status: MateStatus::ProvenMate,
                solution: Some(Solution {
                    line: d.line,
                    raw_line: d.raw_line,
                    nominal_len,
                    nominal_filtered: !d.filter_aborted,
                    nominal_certified,
                    proven_bound_strict: d.bound,
                    lengths,
                    author_intent_asserted: ruleset.author_intent.asserts_intent(),
                }),
                completeness,
                defects,
                variations: d.flags.variations,
                basic_equal_length_variation,
                non_limited_defence: d.flags.defender_uniqueness == DefenderUniqueness::NotUnique,
                final_move_yozume: d.flags.final_move_yozume,
                unverified: Unverified {
                    report_holds: Some(d.report.holds),
                    unknown_alternatives,
                    nominal_filter_undetermined: d.filter_aborted,
                    defender_uniqueness_undetermined: d.flags.defender_uniqueness
                        == DefenderUniqueness::Undetermined,
                    surplus_undetermined: d.flags.surplus_undetermined,
                    yozume_undetermined,
                    convention_policy_undetermined: ruleset.has_undetermined_policy(),
                },
                ruleset: *ruleset,
                convention_notes,
                variation_classification: Some(variation_classification),
            }
        }
    }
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

    #[test]
    fn ruleset_notes_keep_signal_when_detected_or_not_inspected() {
        use crate::board::{Board, Move};
        use crate::convention::AuthorIntentPolicy;
        use crate::sakui::{classify_variations_with_options, CountingModel};

        let ruleset = ConventionRuleset {
            id: "tsume-convention-test",
            version: "0.1.0-test",
            same_length_surplus_hand: SameLengthSurplusPolicy::Defect,
            variable_length_defence: VariableLengthPolicy::Defect,
            author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
            ..ConventionRuleset::DEFAULT
        };

        // 1-ply mate (zero alternative defender replies): non-basic model and
        // zero budget must NOT clear NotChecked notes (P1-3).
        let mate1 = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
        let line1 = vec![Move::from_usi("G*5b").unwrap()];

        let vc_non_basic = classify_variations_with_options(
            &mate1,
            &line1,
            50_000,
            50_000,
            CountingModel::MudaaiBranchExclusion,
            &ruleset,
        );
        assert!(vc_non_basic.defender_branches.is_empty());
        assert!(!vc_non_basic.all_defender_branches_determined());
        let notes_non_basic = ruleset_notes_with_classification(&ruleset, Some(&vc_non_basic));
        assert!(notes_non_basic.contains(&ConventionNote::SameLengthSurplusNotChecked));
        assert!(notes_non_basic.contains(&ConventionNote::VariableLengthNotChecked));

        let vc_zero_budget = classify_variations_with_options(
            &mate1,
            &line1,
            0,
            0,
            CountingModel::BasicAllLegal,
            &ruleset,
        );
        assert!(vc_zero_budget.defender_branches.is_empty());
        assert!(!vc_zero_budget.all_defender_branches_determined());
        let notes_zero = ruleset_notes_with_classification(&ruleset, Some(&vc_zero_budget));
        assert!(notes_zero.contains(&ConventionNote::SameLengthSurplusNotChecked));
        assert!(notes_zero.contains(&ConventionNote::VariableLengthNotChecked));

        // 3-ply position with SameLengthSurplus branch detected: must emit
        // SameLengthSurplusDetectedPolicyNotApplied rather than silently
        // dropping the signal (P1-2).
        let surplus_board =
            Board::from_sfen("2n1k1n2/2p6/1B1pPpP2/2R1P4/9/9/9/9/9 b SG 1").unwrap();
        let line3: Vec<Move> = "S*5b 5a4b G*3b"
            .split_whitespace()
            .map(|s| Move::from_usi(s).unwrap())
            .collect();
        let vc_surplus = classify_variations_with_options(
            &surplus_board,
            &line3,
            50_000,
            50_000,
            CountingModel::BasicAllLegal,
            &ruleset,
        );
        assert!(vc_surplus.all_defender_branches_determined());
        assert!(!vc_surplus.same_length_surplus_branches().is_empty());
        assert!(vc_surplus.hencho_branches().is_empty());
        let notes_surplus = ruleset_notes_with_classification(&ruleset, Some(&vc_surplus));
        assert!(!notes_surplus.contains(&ConventionNote::SameLengthSurplusNotChecked));
        assert!(notes_surplus.contains(&ConventionNote::SameLengthSurplusDetectedPolicyNotApplied));
        assert!(!notes_surplus.contains(&ConventionNote::VariableLengthNotChecked));
        assert!(!notes_surplus.contains(&ConventionNote::VariableLengthDetectedPolicyNotApplied));

        // Position with Hencho branch detected: must emit
        // VariableLengthDetectedPolicyNotApplied rather than silently dropping
        // the signal (P1-2).
        let z010_root =
            Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1")
                .unwrap();
        let prefix12: Vec<Move> = "3h4g 4f4g 6i5h 4g4f 5g6e S*5g 6h5g 5f5g+ S*4g 5g4g 5h5e 4f5e"
            .split_whitespace()
            .map(|s| Move::from_usi(s).unwrap())
            .collect();
        let pos13 = prefix12.iter().fold(z010_root, |b, &mv| b.apply(mv));
        let short_line: Vec<Move> = "5i7g 5e6e 7e6f"
            .split_whitespace()
            .map(|s| Move::from_usi(s).unwrap())
            .collect();
        let vc_hencho = classify_variations_with_options(
            &pos13,
            &short_line,
            200_000,
            100_000,
            CountingModel::BasicAllLegal,
            &ruleset,
        );
        assert!(vc_hencho.all_defender_branches_determined());
        assert!(!vc_hencho.hencho_branches().is_empty());
        let notes_hencho = ruleset_notes_with_classification(&ruleset, Some(&vc_hencho));
        assert!(!notes_hencho.contains(&ConventionNote::VariableLengthNotChecked));
        assert!(notes_hencho.contains(&ConventionNote::VariableLengthDetectedPolicyNotApplied));
    }
}
