//! Independent composition-completeness check, separated from solving
//! (REQ-001), with a conservative completeness classification (REQ-005).
//!
//! `solve` answers "is there a mate, and how long?"; `check` answers
//! "is this a complete, defect-free work?". The two are deliberately kept
//! in separate types so a bounded or incomplete completeness assessment can
//! never be confused with the (already certified) solve result.

use crate::board::{Board, Move};
use crate::derive::{derive_sakui, SakuiOutcome};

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
    /// A defender variation continues to mate at equal length (変化 / 非限定).
    NonLimitedDefence,
    /// The attacker still holds pieces at the mating leaf (駒余り).
    SurplusHand,
}

/// The solve result, reported independently of the completeness assessment.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    /// Nominal (mudaai-filtered) longest-defence line.
    pub line: Vec<Move>,
    /// Nominal mate length (`== line.len()`), the composed value.
    pub nominal_len: usize,
    /// Proven forced-mate upper bound under strict (mudaai-allowing) rules.
    /// May exceed `nominal_len` when futile interpositions lengthen the
    /// strict value (REQ-003: report both separately).
    pub strict_bound: usize,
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
}

/// Check the completeness of a position.
///
/// This reuses the solver-derived composed line and alternative verdicts
/// ([`crate::derive::derive_sakui`]) and reclassifies them under the
/// completeness contract above. The solve result and the completeness
/// assessment are returned separately.
pub fn check_composition(board: &Board, node_limit: u64, alt_budget: u64) -> CheckResult {
    match derive_sakui(board, node_limit, alt_budget) {
        SakuiOutcome::NoMate | SakuiOutcome::Unknown => CheckResult {
            solution: None,
            completeness: Completeness::Unknown,
            defects: Vec::new(),
        },
        SakuiOutcome::Derived(d) => {
            let mut defects = Vec::new();
            if d.flags.tsumekawari {
                defects.push(Defect::SideSolution);
            }
            if d.flags.variations {
                defects.push(Defect::NonLimitedDefence);
            }
            if d.flags.surplus {
                defects.push(Defect::SurplusHand);
            }
            let completeness = if defects.is_empty() {
                // No defect proven, but the alternative check is bounded, so
                // full-domain completeness is not established (REQ-005:
                // "Complete" requires every required verification to finish).
                Completeness::CompleteWithNotes
            } else {
                Completeness::Incomplete
            };
            CheckResult {
                solution: Some(Solution {
                    nominal_len: d.line.len(),
                    line: d.line,
                    strict_bound: d.bound,
                }),
                completeness,
                defects,
            }
        }
    }
}
