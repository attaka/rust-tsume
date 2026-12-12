//! Full sakui derivation from a verified covering proof (MISSION goal 3).
//!
//! The engine solves the position, aggregates the covering `ProofDag` with
//! `(n, r)` values (#222 §2: attacker minimizes `(plies, no_surplus)`,
//! defender maximizes `(plies, no_surplus)`), refines attacker branches
//! within budget when alternative checking moves can improve `(n, r)`,
//! removes futile interposition pairs (nominal line), then checks the
//! composed line and the verdict of every alternative. A line is reported
//! as unique only when every composed move holds, every defence is covered,
//! and no attacker alternative mates within the nominal length.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use crate::movegen::{checking_moves, evasion_moves, in_check, is_mated, legal_moves};
use crate::mudaai;
use crate::piece::Color;
use crate::proof::{verify_proof_dag_covering, ExactBoardKey, MateValue};
use crate::sakui::{
    analyze_line, classify_variations, defender_uniqueness, verify_sakui, DefenderUniqueness,
    LineAnalysis, SakuiReport, VariationClassificationReport, Verdict,
};
use std::collections::HashMap;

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
    /// Proven surplus pieces in the attacker's hand at mate (駒余り).
    /// Always `false` when `surplus_undetermined` is `true` (conservative:
    /// never asserts `Defect::SurplusHand` from an unrefined fallback).
    pub surplus: bool,
    /// True when `(n, r)` refinement did not complete within budget, so the
    /// covering-proof fallback cannot certify whether an optimal `(n, r)`
    /// line ends with surplus pieces or an empty hand (#222 §2 / §5).
    pub surplus_undetermined: bool,
}

/// A derived composed line and its independent checks.
#[derive(Debug, Clone, PartialEq)]
pub struct SakuiDerivation {
    /// Nominal (mudaai-filtered) longest-defence line.
    pub line: Vec<Move>,
    /// Proven forced-mate upper bound of the covering proof.
    pub bound: usize,
    /// Aggregated `(n, r)` value under #222 §2 carried across branches.
    /// Guaranteed to be the exact `(n, r)` optimum only when `value_refined`
    /// is `true`; otherwise it is the covering-proof fallback value.
    pub value: MateValue,
    /// True iff bounded `(n, r)` minimax refinement completed within budget
    /// and reconstructed a verified optimal line, certifying `value` as the
    /// exact `(n, r)` optimum across all attacker and defender branches.
    pub value_refined: bool,
    /// Number of nodes in the independently verified covering `ProofDag`.
    pub proof_dag_nodes: usize,
    /// True only when the line holds and no attacker alternative mates within
    /// the nominal remaining length.
    pub unique: bool,
    pub flags: SakuiFlags,
    pub report: SakuiReport,
    pub analysis: LineAnalysis,
    /// Evidence-backed variation classification (`変長`・`変同`・`同手数駒余り`・`変別`,
    /// Issue #220 / #222 §3).
    pub variation_classification: VariationClassificationReport,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum SakuiOutcome {
    Derived(SakuiDerivation),
    NoMate,
    Unknown,
}

/// Cap on bounded `(n, r)` minimax refinement in `derive_sakui`.
/// When exhausted on deep trees, `derive_sakui` falls back cleanly to the
/// `(n, r)`-aggregated covering proof line from `verify_proof_dag_covering`.
const NR_REFINEMENT_MAX_NODES: u64 = 50_000;

/// Cap on `(n, r)` refinement for the default ordinary-solve path
/// ([`derive_basic_nr`]). This path must certify the exact `(n, r)`
/// representative, so it uses the caller's node budget directly instead of
/// the `derive_sakui` (`--check`) refinement cap. `--check` / `--dfpn`
/// semantics are unchanged because they still pass
/// [`NR_REFINEMENT_MAX_NODES`].
const BASIC_NR_REFINEMENT_MAX_NODES: u64 = u64::MAX;

pub(crate) fn defend_moves_sorted(board: &Board) -> Vec<Move> {
    if in_check(board, board.turn) {
        let (mut real, inter) = evasion_moves(board);
        real.extend(inter);
        real.sort_unstable_by_key(|mv| {
            (
                mv.from.is_none(),
                mv.from.unwrap_or(81),
                mv.drop_kind
                    .and_then(|k| k.as_hand_kind())
                    .map_or(7u8, |hk| hk as u8),
                mv.to,
                mv.promote,
            )
        });
        real.dedup();
        real
    } else {
        legal_moves(board)
    }
}

/// Bounded `(n, r)` minimax evaluation under #222 §2 (basic model):
/// - Attacker minimizes `(plies, no_surplus)` (shortest; on tie prefers `r = 0` surplus).
/// - Defender maximizes `(plies, no_surplus)` (longest; on tie prefers `r = 1` no surplus).
///
/// Returns `Ok(Some(val))` iff a forced mate exists within `plies_left` plies,
/// in which case `val` is the exact `(n, r)` value of `board` and `best_move`
/// records the optimal move at every visited mating state.
pub(crate) fn eval_nr_rec(
    board: &mut Board,
    attacker: Color,
    plies_left: usize,
    ctl: &mut Control,
    exact_memo: &mut HashMap<ExactBoardKey, (MateValue, Option<Move>)>,
    none_memo: &mut HashMap<(ExactBoardKey, usize), ()>,
) -> Result<Option<MateValue>, StopReason> {
    ctl.step()?;
    let key = ExactBoardKey::from_board(board);
    if let Some(&(val, _)) = exact_memo.get(&key) {
        return Ok((val.plies <= plies_left).then_some(val));
    }
    if none_memo.contains_key(&(key, plies_left)) {
        return Ok(None);
    }

    if board.turn == attacker {
        if plies_left == 0 {
            none_memo.insert((key, plies_left), ());
            return Ok(None);
        }
        let checks = checking_moves(board);
        let mut best: Option<(MateValue, Move)> = None;
        for mv in checks {
            let sub_limit = match best {
                None => plies_left - 1,
                Some((b_val, _)) => {
                    if !b_val.no_surplus {
                        // Already have `(n, 0)`: only a strictly shorter mate (<= n - 2)
                        // can beat it (defender sub-ply <= n - 3).
                        if b_val.plies <= 2 {
                            break;
                        }
                        b_val.plies - 3
                    } else {
                        // Have `(n, 1)`: `(n, 0)` or shorter can beat it.
                        b_val.plies - 1
                    }
                }
            };
            let undo = board.make_move(mv);
            let sub = eval_nr_rec(board, attacker, sub_limit, ctl, exact_memo, none_memo);
            board.unmake_move(mv, undo);
            if let Some(sub_val) = sub? {
                let cand = sub_val.add_plies(1);
                if best.is_none_or(|(b_val, _)| cand < b_val) {
                    best = Some((cand, mv));
                }
            }
        }
        match best {
            Some((val, mv)) => {
                exact_memo.insert(key, (val, Some(mv)));
                Ok(Some(val))
            }
            None => {
                none_memo.insert((key, plies_left), ());
                Ok(None)
            }
        }
    } else {
        if is_mated(board) {
            let val = MateValue::terminal(board, attacker);
            exact_memo.insert(key, (val, None));
            return Ok(Some(val));
        }
        if plies_left == 0 || !in_check(board, board.turn) {
            none_memo.insert((key, plies_left), ());
            return Ok(None);
        }
        let evasions = defend_moves_sorted(board);
        if evasions.is_empty() {
            let val = MateValue::terminal(board, attacker);
            exact_memo.insert(key, (val, None));
            return Ok(Some(val));
        }
        let mut best: Option<(MateValue, Move)> = None;
        for mv in evasions {
            let undo = board.make_move(mv);
            let sub = eval_nr_rec(board, attacker, plies_left - 1, ctl, exact_memo, none_memo);
            board.unmake_move(mv, undo);
            let Some(sub_val) = sub? else {
                none_memo.insert((key, plies_left), ());
                return Ok(None);
            };
            let cand = sub_val.add_plies(1);
            if best.is_none_or(|(b_val, _)| cand > b_val) {
                best = Some((cand, mv));
            }
        }
        match best {
            Some((val, mv)) => {
                exact_memo.insert(key, (val, Some(mv)));
                Ok(Some(val))
            }
            None => {
                none_memo.insert((key, plies_left), ());
                Ok(None)
            }
        }
    }
}

/// Outcome of bounded `(n, r)` minimax refinement.
enum NrRefinement {
    /// Refinement completed within budget and reconstructed a verified optimal
    /// line; `value` is the certified `(n, r)` optimum under #222 §2.
    Exact { value: MateValue, pv: Vec<Move> },
    /// Refinement did not complete (zero budget, budget exhaustion, incomplete
    /// search, or PV reconstruction failure); `value` and `pv` are the covering
    /// proof fallback and do NOT certify `(n, r)` optimality across alternative
    /// attacker moves (#222 §5).
    Fallback { value: MateValue, pv: Vec<Move> },
}

/// Refine the covering proof's representative line and `(n, r)` value by
/// evaluating attacker and defender `(n, r)` choices within `budget`, capped
/// at `max_nodes`.
/// Returns [`NrRefinement::Exact`] only when refinement completes and the
/// reconstructed PV matches `val`; otherwise returns [`NrRefinement::Fallback`].
fn refine_nr_line(
    board: &Board,
    attacker: Color,
    fallback_val: MateValue,
    fallback_pv: Vec<Move>,
    budget: u64,
    max_nodes: u64,
) -> NrRefinement {
    let nr_budget = budget.min(max_nodes);
    if nr_budget == 0 {
        return NrRefinement::Fallback {
            value: fallback_val,
            pv: fallback_pv,
        };
    }
    let mut ctl = Control::new(None, None, Some(nr_budget));
    let mut exact_memo: HashMap<ExactBoardKey, (MateValue, Option<Move>)> = HashMap::new();
    let mut none_memo: HashMap<(ExactBoardKey, usize), ()> = HashMap::new();
    let mut work = board.clone();
    let Ok(Some(val)) = eval_nr_rec(
        &mut work,
        attacker,
        fallback_val.plies,
        &mut ctl,
        &mut exact_memo,
        &mut none_memo,
    ) else {
        return NrRefinement::Fallback {
            value: fallback_val,
            pv: fallback_pv,
        };
    };
    let mut pv = Vec::with_capacity(val.plies);
    let mut cur = board.clone();
    while pv.len() < val.plies {
        let Some(&(_, Some(mv))) = exact_memo.get(&ExactBoardKey::from_board(&cur)) else {
            return NrRefinement::Fallback {
                value: fallback_val,
                pv: fallback_pv,
            };
        };
        pv.push(mv);
        cur = cur.apply(mv);
    }
    if pv.len() == val.plies
        && cur.turn == attacker.opp()
        && is_mated(&cur)
        && MateValue::terminal(&cur, attacker).no_surplus == val.no_surplus
    {
        NrRefinement::Exact { value: val, pv }
    } else {
        NrRefinement::Fallback {
            value: fallback_val,
            pv: fallback_pv,
        }
    }
}

/// Derive the composed line without consulting the composer's solution.
pub fn derive_sakui(board: &Board, node_limit: u64, alt_budget: u64) -> SakuiOutcome {
    let attacker = board.turn;
    let mut solver = Box::new(DfpnSolver::new(node_limit));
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
            let (value, value_refined, raw_pv) = match refine_nr_line(
                board,
                attacker,
                vp.value,
                vp.pv,
                alt_budget,
                NR_REFINEMENT_MAX_NODES,
            ) {
                NrRefinement::Exact { value, pv } => (value, true, pv),
                NrRefinement::Fallback { value, pv } => (value, false, pv),
            };
            let (line, dropped) = mudaai::filter_pv(board, &raw_pv);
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
            // Surplus classification (#222 §2 / §5):
            // - When `(n, r)` refinement did NOT complete (`!value_refined`),
            //   the covering-proof fallback only proves a forced mate for one
            //   chosen attacker line and does not certify `(n, r)` optimality
            //   across alternative attacker moves. Conservatively leave
            //   `surplus = false` (do not emit `Defect::SurplusHand`) and mark
            //   `surplus_undetermined = true`.
            // - When refinement completed (`value_refined`) and no futile
            //   interpositions were stripped (`dropped == 0`), surplus comes
            //   directly from the certified `(n, r)` value. When mudaai
            //   filtering stripped futile interposition-capture pairs, measure
            //   the filtered nominal line's terminal hand so stripped
            //   interpositions are not reported as nominal main-line surplus.
            let (surplus, surplus_undetermined) = if !value_refined {
                (false, true)
            } else if dropped == 0 {
                (value.has_surplus(), false)
            } else {
                let final_board = line.iter().fold(board.clone(), |b, mv| b.apply(*mv));
                (final_board.hand(attacker).iter().any(|&n| n > 0), false)
            };
            let unique = report.holds && !tsumekawari;
            let defender_uniqueness = defender_uniqueness(&analysis);
            let flags = SakuiFlags {
                unique,
                defender_uniqueness,
                strict_unique: unique && defender_uniqueness == DefenderUniqueness::Unique,
                tsumekawari,
                variations,
                surplus,
                surplus_undetermined,
            };
            let var_node_limit = if alt_budget <= 1 {
                0
            } else {
                node_limit.min(25_000)
            };
            let var_nr_budget = if alt_budget <= 1 {
                0
            } else {
                alt_budget.min(40_000)
            };
            let variation_classification =
                classify_variations(board, &line, var_node_limit, var_nr_budget);
            SakuiOutcome::Derived(SakuiDerivation {
                line,
                bound: vp.upper_bound.min(value.plies),
                value,
                value_refined,
                proof_dag_nodes,
                unique,
                flags,
                report,
                analysis,
                variation_classification,
            })
        }
    }
}

/// Basic-model (`#222` §2) representative of a forced mate: the exact
/// `(n, r)` value and line of the df-pn covering proof, with **no**
/// futile-interposition (mudaai) filtering (Issue #245 item 1).
///
/// This is the default ordinary-solve line: all moves count one ply and
/// removal of futile interposition pairs is left to callers that opt in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasicNrLine {
    /// Forced-mate ply count `n` of the representative line.
    pub plies: usize,
    /// Representative line under `#222` §2 (attacker minimizes,
    /// defender maximizes `(plies, no_surplus)`).
    pub pv: Vec<Move>,
    /// Exact `(n, r)` value when `value_refined`, otherwise the
    /// covering-proof fallback value.
    pub value: MateValue,
    /// True iff bounded `(n, r)` refinement completed and the line was
    /// reconstructed from the exact minimax.
    pub value_refined: bool,
    /// Proven forced-mate upper bound (min with the line length, as in
    /// [`SakuiDerivation::bound`]).
    pub bound: usize,
    pub proof_dag_nodes: usize,
    pub visits: u64,
    pub nodes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BasicNrOutcome {
    Mate(BasicNrLine),
    NoMate { nodes: usize },
    Unknown { nodes: usize },
}

/// Derive the basic-model `(n, r)` representative of `board` by reusing the
/// existing df-pn `ProofDagOnly` covering DAG, [`verify_proof_dag_covering`],
/// and [`refine_nr_line`]. No new `(n, r)` algorithm is introduced.
pub fn derive_basic_nr(board: &Board, node_limit: u64, nr_budget: u64) -> BasicNrOutcome {
    let attacker = board.turn;
    let mut solver = DfpnSolver::new(node_limit);
    solver.set_solve_mode(SolveMode::ProofDagOnly);
    match solver.solve(board) {
        DfpnResult::NoMate { nodes, .. } => BasicNrOutcome::NoMate { nodes },
        DfpnResult::Unknown { nodes, .. } => BasicNrOutcome::Unknown { nodes },
        DfpnResult::Mate { visits, nodes, .. } => {
            let Some(dag) = solver.last_covering_proof_dag() else {
                return BasicNrOutcome::Unknown { nodes };
            };
            let mut ctl = Control::unlimited();
            let Ok(Some(vp)) = verify_proof_dag_covering(board, dag, attacker, &mut ctl) else {
                return BasicNrOutcome::Unknown { nodes };
            };
            let proof_dag_nodes = dag.len();
            let (value, value_refined, pv) = match refine_nr_line(
                board,
                attacker,
                vp.value,
                vp.pv,
                nr_budget,
                BASIC_NR_REFINEMENT_MAX_NODES,
            ) {
                NrRefinement::Exact { value, pv } => (value, true, pv),
                NrRefinement::Fallback { value, pv } => (value, false, pv),
            };
            BasicNrOutcome::Mate(BasicNrLine {
                plies: value.plies,
                pv,
                value,
                value_refined,
                bound: vp.upper_bound.min(value.plies),
                proof_dag_nodes,
                visits,
                nodes,
            })
        }
    }
}
