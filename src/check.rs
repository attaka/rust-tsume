//! Independent composition-completeness check, separated from solving
//! (REQ-001), with a conservative completeness classification (REQ-005).
//!
//! `solve` answers "is there a mate, and how long?"; `check` answers
//! "is this a complete, defect-free work?". The two are deliberately kept
//! in separate types so a bounded or incomplete completeness assessment can
//! never be confused with the (already certified) solve result.

use crate::board::{Board, Move};
use crate::derive::{derive_sakui, SakuiFlags, SakuiOutcome as DeriveOutcome};
use crate::sakui::DefenderUniqueness;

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
    /// completeness is not established (alternative checking is bounded).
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
    /// The attacker still holds pieces at the mating leaf (駒余り).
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
    /// Whether [`Solution::nominal_len`] is certified. Always `false` for the
    /// current operational derivation (C2 naming: `nominal_certified`).
    pub nominal_certified: bool,
    /// Proven forced-mate upper bound under strict (mudaai-allowing) rules
    /// (C2 name: `proven_bound_strict`). May exceed `nominal_len` when
    /// futile interpositions lengthen the strict value (REQ-003: report both
    /// separately).
    pub proven_bound_strict: usize,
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
}

/// A completed check: the solution and the completeness assessment are
/// separate fields so they can be reported independently (REQ-001).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckResult {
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
}

/// Classify proven derivation flags into defects (REQ-005: a detection fact is
/// not a defect by itself).
///
/// `NonLimitedDefence` is decided by [`SakuiFlags::defender_uniqueness`], not by
/// [`SakuiFlags::variations`]: `variations` also counts *shorter* defender
/// alternatives, which are normal composition variations. Mapping `variations`
/// to a defect misclassified z082-type works (Issue #128). An `Undetermined`
/// uniqueness is unproven and must never become a defect.
fn classify_defects(flags: &SakuiFlags) -> Vec<Defect> {
    let mut defects = Vec::new();
    if flags.tsumekawari {
        defects.push(Defect::SideSolution);
    }
    if flags.defender_uniqueness == DefenderUniqueness::NotUnique {
        defects.push(Defect::NonLimitedDefence);
    }
    if flags.surplus {
        defects.push(Defect::SurplusHand);
    }
    defects
}

/// Check the completeness of a position.
///
/// This reuses the solver-derived composed line and alternative verdicts
/// ([`crate::derive::derive_sakui`]) and reclassifies them under the
/// completeness contract above. The solve result and the completeness
/// assessment are returned separately.
pub fn check_composition(board: &Board, node_limit: u64, alt_budget: u64) -> CheckResult {
    match derive_sakui(board, node_limit, alt_budget) {
        DeriveOutcome::NoMate | DeriveOutcome::Unknown => CheckResult {
            solution: None,
            completeness: Completeness::Unknown,
            defects: Vec::new(),
            variations: false,
            unverified: Unverified::default(),
        },
        DeriveOutcome::Derived(d) => {
            let defects = classify_defects(&d.flags);
            let completeness = if defects.is_empty() {
                // No defect proven, but the alternative check is bounded, so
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
            CheckResult {
                solution: Some(Solution {
                    nominal_len: d.line.len(),
                    nominal_certified: false,
                    line: d.line,
                    proven_bound_strict: d.bound,
                }),
                completeness,
                defects,
                variations: d.flags.variations,
                unverified: Unverified {
                    report_holds: Some(d.report.holds),
                    unknown_alternatives,
                    defender_uniqueness_undetermined: d.flags.defender_uniqueness
                        == DefenderUniqueness::Undetermined,
                },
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
}
