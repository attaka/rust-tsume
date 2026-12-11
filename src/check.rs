//! Independent composition-completeness check, separated from solving
//! (REQ-001), with a conservative completeness classification (REQ-005) and
//! versioned convention rulesets + separated mate-length reporting (REQ-003).
//!
//! `solve` answers "is there a mate, and how long?"; `check` answers
//! "is this a complete, defect-free work?". The two are deliberately kept
//! in separate types so a bounded or incomplete completeness assessment can
//! never be confused with the (already certified) solve result.

use crate::board::{Board, Move};
use crate::convention::{
    CertificateRef, ConventionNote, ConventionRuleset, LengthBreakdown, SameLengthSurplusPolicy,
    VariableLengthPolicy,
};
use crate::derive::{derive_sakui, SakuiFlags, SakuiOutcome as DeriveOutcome};
use crate::movegen::is_mated;
use crate::sakui::{DefenderUniqueness, VariationClassificationReport};

pub use crate::completeness::{
    verify_completeness, verify_completeness_with_ruleset, CompletedCheck, CompletenessConfig,
    CompletenessCounterexample, CompletenessProof, CompletenessRefutation, CompletenessResult,
    CompletenessStats, CompletenessUnknown, CompletenessVerdict, DefenderPendingReason,
    PendingCheck,
};
pub use crate::fast_solve::{
    solve_fast, solve_fast as solve_assuming_complete, solve_fast_with_config,
    solve_fast_with_config as solve_assuming_complete_with_config, FastSolveConfig,
    FastSolveOutcome, FastSolveResult, FastSolveStage, FastSolveStats, FastSolveUnknown,
    SolveAssumption,
};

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
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    /// Nominal (mudaai-filtered) longest-defence line.
    pub line: Vec<Move>,
    /// Nominal mate length (`== line.len()`), the composed value. This is an
    /// operational derivation (not certified); reported as
    /// `nominal_certified=uncertified` at the CLI.
    pub nominal_len: usize,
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
    /// True when the equal-length variation check did not finish within
    /// `alt_budget` (`SakuiFlags::defender_uniqueness == Undetermined`). In
    /// that case the absence of [`Defect::NonLimitedDefence`] is not proven.
    pub defender_uniqueness_undetermined: bool,
    /// True when bounded `(n, r)` refinement did not complete within budget
    /// (`SakuiFlags::surplus_undetermined`). In that case neither the presence
    /// nor the absence of [`Defect::SurplusHand`] is established (#222 §5).
    pub surplus_undetermined: bool,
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
    /// reported separately from the equal-length [`Defect::NonLimitedDefence`]
    /// (REQ-005: separate detection from defect evaluation).
    pub variations: bool,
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
    if flags.tsumekawari {
        defects.push(Defect::SideSolution);
    }
    if flags.defender_uniqueness == DefenderUniqueness::NotUnique {
        defects.push(Defect::NonLimitedDefence);
    }
    if flags.surplus && !flags.surplus_undetermined {
        defects.push(Defect::SurplusHand);
    }
    let notes = ruleset_notes(ruleset);
    (defects, notes)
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
    match derive_sakui(board, node_limit, alt_budget) {
        DeriveOutcome::NoMate => CheckResult {
            mate_status: MateStatus::NoMate,
            solution: None,
            completeness: Completeness::Unknown,
            defects: Vec::new(),
            variations: false,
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
            unverified: Unverified {
                convention_policy_undetermined: ruleset.has_undetermined_policy(),
                ..Unverified::default()
            },
            ruleset: *ruleset,
            convention_notes: ruleset_notes(ruleset),
            variation_classification: None,
        },
        DeriveOutcome::Derived(d) => {
            let (defects, _) = classify_defects_with_ruleset(&d.flags, ruleset);
            let mut variation_classification = d.variation_classification;
            variation_classification.ruleset = *ruleset;
            let convention_notes =
                ruleset_notes_with_classification(ruleset, Some(&variation_classification));
            let completeness = if defects.is_empty() {
                // No defect proven, but the alternative check is bounded (and
                // convention rules such as variable-length / same-length
                // surplus criteria remain undetermined/unchecked), so
                // full-domain completeness is not established (REQ-005:
                // "Complete" requires every required verification to finish).
                Completeness::CompleteWithNotes
            } else {
                Completeness::Incomplete
            };
            let unknown_alternatives: usize = d
                .report
                .defences
                .iter()
                .chain(&d.report.attackers)
                .map(|a| a.unknown_alternatives)
                .sum();
            let nominal_len = d.line.len();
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
                    nominal_len,
                    nominal_certified,
                    line: d.line,
                    proven_bound_strict: d.bound,
                    lengths,
                    author_intent_asserted: ruleset.author_intent.asserts_intent(),
                }),
                completeness,
                defects,
                variations: d.flags.variations,
                unverified: Unverified {
                    report_holds: Some(d.report.holds),
                    unknown_alternatives,
                    defender_uniqueness_undetermined: d.flags.defender_uniqueness
                        == DefenderUniqueness::Undetermined,
                    surplus_undetermined: d.flags.surplus_undetermined,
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

    // The defect comes from the equal-length classification itself, even when
    // the generic `variations` flag is false.
    #[test]
    fn equal_length_variation_is_non_limited() {
        let f = flags(false, DefenderUniqueness::NotUnique);
        assert_eq!(classify_defects(&f), vec![Defect::NonLimitedDefence]);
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
