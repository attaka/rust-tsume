//! Full sakui derivation from a verified covering proof (MISSION goal 3).
//!
//! The engine solves the position, takes the longest defence line from the
//! covering `ProofDag`, removes futile interposition pairs (nominal line),
//! then checks the composed line and the verdict of every alternative. A line
//! is reported as unique only when every composed move holds, every defence
//! is covered, and no attacker alternative mates within the nominal length.

use crate::board::{Board, Move};
use crate::control::Control;
use crate::dfpn::{DfpnResult, DfpnSolver};
use crate::mudaai;
use crate::proof::verify_proof_dag_covering;
use crate::sakui::{
    analyze_line, equal_length_variations, verify_sakui, LineAnalysis, SakuiReport, Verdict,
};

/// Goal 4 classification flags for a derived line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SakuiFlags {
    /// No attack alternative mates within the nominal length and the line holds.
    pub unique: bool,
    /// No defender variation has the same continuation mate length.
    pub defender_unique: bool,
    /// Both attacker and defender uniqueness hold.
    pub strict_unique: bool,
    /// Some attacker alternative also mates (余詰 / non-uniqueness).
    pub tsumekawari: bool,
    /// Some defender alternative also mates (変化).
    pub variations: bool,
    /// The attacker still has pieces in hand at the mating leaf (駒余り).
    pub surplus: bool,
}

/// A derived composed line and its independent checks.
#[derive(Debug, Clone, PartialEq)]
pub struct SakuiDerivation {
    /// Nominal (mudaai-filtered) longest-defence line.
    pub line: Vec<Move>,
    /// Proven forced-mate upper bound of the covering proof.
    pub bound: usize,
    /// True only when the line holds and no attacker alternative mates within
    /// the nominal remaining length.
    pub unique: bool,
    pub flags: SakuiFlags,
    pub report: SakuiReport,
    pub analysis: LineAnalysis,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SakuiOutcome {
    Derived(SakuiDerivation),
    NoMate,
    Unknown,
}

/// Derive the composed line without consulting the composer's solution.
pub fn derive_sakui(board: &Board, node_limit: u64, alt_budget: u64) -> SakuiOutcome {
    let attacker = board.turn;
    let mut solver = DfpnSolver::new(node_limit);
    match solver.solve(board) {
        DfpnResult::NoMate { .. } => SakuiOutcome::NoMate,
        DfpnResult::Unknown { .. } => SakuiOutcome::Unknown,
        DfpnResult::Mate { .. } => {
            let Some(dag) = solver.last_covering_proof_dag() else {
                return SakuiOutcome::Unknown;
            };
            let mut ctl = Control::unlimited();
            let Ok(Some(vp)) = verify_proof_dag_covering(board, dag, attacker, &mut ctl) else {
                return SakuiOutcome::Unknown;
            };
            let (line, _) = mudaai::filter_pv(board, &vp.pv);
            let report = verify_sakui(board, &line);
            let analysis = analyze_line(board, &line, alt_budget);
            let tsumekawari = analysis
                .plies
                .iter()
                .filter(|p| p.attacker)
                .any(|p| p.alternatives.iter().any(|a| a.verdict == Verdict::Yes));
            let variations = analysis
                .plies
                .iter()
                .filter(|p| !p.attacker)
                .any(|p| p.alternatives.iter().any(|a| a.verdict == Verdict::Yes));
            let final_board = line.iter().fold(board.clone(), |b, mv| b.apply(*mv));
            let surplus = final_board.hand(attacker).iter().any(|&n| n > 0);
            let unique = report.holds && !tsumekawari;
            let equal_vars = equal_length_variations(&analysis);
            let defender_unique = equal_vars.is_empty();
            let flags = SakuiFlags {
                unique,
                defender_unique,
                strict_unique: unique && defender_unique,
                tsumekawari,
                variations,
                surplus,
            };
            SakuiOutcome::Derived(SakuiDerivation {
                line,
                bound: vp.upper_bound,
                unique,
                flags,
                report,
                analysis,
            })
        }
    }
}
