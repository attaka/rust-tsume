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
    analyze_line, defender_uniqueness, verify_sakui, DefenderUniqueness, LineAnalysis, SakuiReport,
    Verdict,
};

/// Goal 4 classification flags for a derived line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SakuiFlags {
    /// No attack alternative mates within the nominal length and the line holds.
    pub unique: bool,
    /// Whether any defender variation has the same continuation mate
    /// length, three-valued: `Unique` only when every defender ply
    /// was fully determined within budget and no equal-length
    /// variation exists; `Undetermined` when some ply could not be
    /// measured. Never silently `Unique` on an unmeasured analysis.
    pub defender_uniqueness: DefenderUniqueness,
    /// Both attacker and defender uniqueness hold (proven).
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
    /// Number of nodes in the independently verified covering `ProofDag`.
    pub proof_dag_nodes: usize,
    /// True only when the line holds and no attacker alternative mates within
    /// the nominal remaining length.
    pub unique: bool,
    pub flags: SakuiFlags,
    pub report: SakuiReport,
    pub analysis: LineAnalysis,
}

#[allow(clippy::large_enum_variant)]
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
            let proof_dag_nodes = dag.len();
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
            let defender_uniqueness = defender_uniqueness(&analysis);
            let flags = SakuiFlags {
                unique,
                defender_uniqueness,
                strict_unique: unique && defender_uniqueness == DefenderUniqueness::Unique,
                tsumekawari,
                variations,
                surplus,
            };
            SakuiOutcome::Derived(SakuiDerivation {
                line,
                bound: vp.upper_bound,
                proof_dag_nodes,
                unique,
                flags,
                report,
                analysis,
            })
        }
    }
}
