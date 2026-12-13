//! Full sakui derivation from a verified covering proof (MISSION goal 3).
//!
//! The engine solves the position, aggregates the covering `ProofDag` with
//! `(n, r)` values (#222 §2: attacker minimizes `(plies, no_surplus)`,
//! defender maximizes `(plies, no_surplus)`), refines attacker branches
//! within budget when alternative checking moves can improve `(n, r)`,
//! removes futile interposition pairs (nominal line), checks unbounded
//! side solutions `C(x)` across `P_star^A` under #222 §3・§5 (`R_0` and
//! `R_strict`), and checks the composed line and defender variations.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::convention::UniquenessPolicy;
use crate::dfpn::{DfpnResult, DfpnSolver};
use crate::movegen::{checking_moves, evasion_moves, in_check, is_mated, legal_moves};
use crate::mudaai;
use crate::piece::Color;
use crate::proof::{verify_proof_dag_covering, ExactBoardKey, MateValue};
use crate::sakui::{
    analyze_line_budgeted_controlled_with_usage, classify_variations_controlled_with_usage,
    defender_uniqueness, evaluate_unbounded_check_candidate_controlled,
    executed_nodes_from_step_control, same_solution_r0_among_checks,
    verify_sakui_controlled_with_usage, AltBudgetPlan, DeciderCascadeConfig, DefenderUniqueness,
    LineAnalysis, PlyBudget, ProofBound, SakuiReport, VariationClassificationReport, Verdict,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

/// Goal 4 classification flags for a derived line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SakuiFlags {
    /// Attacker uniqueness holds under default convention `R_0` (#222 §5)
    /// and all line defences are verified.
    pub unique: bool,
    /// Whether any defender variation has the same continuation mate
    /// length, three-valued: `Unique` only when every defender ply
    /// was fully determined within budget and no equal-length
    /// variation exists; `Undetermined` when some ply could not be
    /// measured. Never silently `Unique` on an unmeasured analysis.
    pub defender_uniqueness: DefenderUniqueness,
    /// Both attacker (`R_0`) and defender uniqueness hold (proven).
    pub strict_unique: bool,
    /// Proven side solution defect under default convention `R_0` (#222 §5):
    /// non-final side solution in `P_star^A` (including longer side solutions),
    /// or final-move yozume when `N == 1`.
    pub tsumekawari: bool,
    /// Detection fact (#222 §3・§5): final-move yozume (`d(x) == 1` with
    /// `|C(x)/~_x| >= 2`) was proven. Separated from defect evaluation: not a
    /// defect under `R_0` when `N >= 3`, but a defect under `R_strict`.
    pub final_move_yozume: bool,
    /// True when `P_star^A` enumeration or unbounded `C(x)` verification left
    /// at least one required attacker state undecided under the §5 proof
    /// boundary (default convention `R_0`).
    pub yozume_undetermined: bool,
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

/// A verifiable witness of attacker non-uniqueness (`|C(x)/~_x| >= 2`) at an
/// attacker state `x ∈ P_star^A` (#222 §3・§5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YozumeWitness {
    /// The attacker-to-move position `x ∈ P_star^A`.
    pub board: Board,
    /// Plies elapsed from the initial position `x_0` to reach `x`.
    pub depth_from_root: usize,
    /// Remaining mate length `d(x)` at `x`.
    pub remaining_plies: usize,
    /// One optimal mating move at `x`.
    pub chosen_mv: Move,
    /// A distinct (`!~_x`) proven mating move in `C(x)` (may be longer than
    /// `remaining_plies`).
    pub alt_mv: Move,
    /// Certified §5 proof boundary `(\underline{n}, \overline{n})` of `alt_mv`.
    pub alt_bound: ProofBound,
    /// True iff `remaining_plies == 1` (最終手余詰).
    pub is_final_move: bool,
}

/// Result of checking `C(x) / ~_x` across `P_star^A` (#222 §3・§5).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct YozumeReport {
    /// True iff `P_star^A` was completely enumerated from exact `(n, r)`
    /// minimax optimal sets `O(x)`. When `false`, only attacker positions on
    /// the derived representative line were inspected.
    pub p_star_complete: bool,
    /// Number of distinct attacker states `x ∈ P_star^A` inspected.
    pub checked_attacker_states: usize,
    /// Proven non-final side-solution witnesses (`x ∈ P_star^A` and exact `d(x) > 1`).
    pub non_final_witnesses: Vec<YozumeWitness>,
    /// Proven final-move yozume witnesses (`x ∈ P_star^A` and exact `d(x) == 1`).
    pub final_move_witnesses: Vec<YozumeWitness>,
    /// Provisional witnesses detected on fallback lines where `P_star^A`
    /// membership or exact `d(x)` was NOT proven. Surfaced for diagnostics
    /// only; NEVER used to establish `Defect::SideSolution` (#222 §5).
    pub provisional_witnesses: Vec<YozumeWitness>,
    /// Number of non-final states (`d(x) > 1`) with unresolved `C(x)`
    /// candidates (and no proven witness at that state).
    pub unknown_non_final_states: usize,
    /// Number of final-move states (`d(x) == 1`) with unresolved `C(x)`
    /// candidates (and no proven witness at that state).
    pub unknown_final_states: usize,
    /// Total unresolved `C(x)` candidate moves across all inspected states.
    pub unknown_candidates: usize,
}

impl YozumeReport {
    /// True iff a proven side-solution defect exists under `policy` (#222 §5):
    /// - Under `R_0`: any non-final witness, or a final-move witness when `N < 3`.
    /// - Under `R_strict`: any non-final or final-move witness.
    pub fn has_defect_under(&self, total_plies: usize, policy: UniquenessPolicy) -> bool {
        if !self.non_final_witnesses.is_empty() {
            return true;
        }
        if !self.final_move_witnesses.is_empty() {
            return !policy.is_unique(total_plies, 1, 2);
        }
        false
    }

    /// True iff completeness of `Unique_R(x)` across `P_star^A` is not fully
    /// established under `policy` and §5 proof boundaries.
    pub fn is_undetermined_under(&self, total_plies: usize, policy: UniquenessPolicy) -> bool {
        if !self.p_star_complete || self.unknown_non_final_states > 0 {
            return true;
        }
        let final_move_exempt = policy == UniquenessPolicy::R0 && total_plies >= 3;
        !final_move_exempt && self.unknown_final_states > 0
    }
}

/// Cumulative executed-node consumption across Stages 4–7 of [`derive_sakui`]
/// / [`derive_sakui_controlled`], accounted under the shared `alt_budget` cap
/// (executed nodes only, excluding rejected over-budget probe attempts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stage4To7Usage {
    /// Executed nodes in Stage 4 (`mudaai::filter_pv_controlled`).
    pub stage4_filter_nodes: u64,
    /// Executed nodes in Stage 5 (`verify_sakui_controlled`).
    pub stage5_verify_sakui_nodes: u64,
    /// Executed nodes in Stage 6 (`analyze_line_controlled`).
    pub stage6_analyze_line_nodes: u64,
    /// Executed nodes in Stage 7 (`check_yozume_on_p_star`).
    pub stage7_yozume_nodes: u64,
    /// Executed nodes in the variation classification that runs after
    /// Stage 6, charged against the same shared `alt_budget` remainder.
    pub variation_classification_nodes: u64,
}

impl Stage4To7Usage {
    /// Sum of executed nodes across Stages 4–7 (`<= alt_budget`).
    pub const fn total(&self) -> u64 {
        self.stage4_filter_nodes
            .saturating_add(self.stage5_verify_sakui_nodes)
            .saturating_add(self.stage6_analyze_line_nodes)
            .saturating_add(self.stage7_yozume_nodes)
            .saturating_add(self.variation_classification_nodes)
    }
}

/// A derived composed line and its independent checks.
#[derive(Debug, Clone, PartialEq)]
pub struct SakuiDerivation {
    /// Nominal (mudaai-filtered) longest-defence line. Empty when
    /// [`SakuiDerivation::filter_aborted`] is `true` so an unfiltered raw PV
    /// is never presented as a post-filtering nominal/sakui line.
    pub line: Vec<Move>,
    /// Raw (unfiltered) proven line from the covering proof / `(n, r)`
    /// refinement, preserved even when Stage 4 filtering aborts.
    pub raw_line: Vec<Move>,
    /// True when Stage 4 (`mudaai::filter_pv_controlled`) aborted due to
    /// budget, deadline, or cancellation; in that case `line` is empty and
    /// nominal length / filtering-dependent classifications are undetermined.
    pub filter_aborted: bool,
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
    /// True only when the line holds and attacker uniqueness holds under `R_0`.
    pub unique: bool,
    pub flags: SakuiFlags,
    /// Full `P_star^A` unbounded `C(x)` side-solution report (#222 §3・§5).
    pub yozume: YozumeReport,
    pub report: SakuiReport,
    pub analysis: LineAnalysis,
    /// Evidence-backed variation classification (`変長`・`変同`・`同手数駒余り`・`変別`,
    /// Issue #220 / #222 §3).
    pub variation_classification: VariationClassificationReport,
    /// Cumulative executed-node consumption across Stages 4–7 under the shared
    /// `alt_budget` cap.
    pub stage4_to_7_usage: Stage4To7Usage,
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

/// Safety cap on the number of `P_star^A` states enumerated during BFS.
const MAX_P_STAR_STATES: usize = 256;

/// Cap on per-evasion unbounded `C(x)` solver nodes during `derive_sakui`.
const YOZUME_PER_EVASION_CAP: u64 = 200_000;

/// Cap on total candidate evaluations across `P_star^A` in one `derive_sakui`.
const YOZUME_MAX_SOLVER_CANDIDATES: usize = 64;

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
/// Records ALL optimal moves `O(x)` achieving `V(x)` in `exact_memo` so
/// `P_star^A` can be enumerated across optimal defender/attacker branches.
pub(crate) fn eval_nr_rec(
    board: &mut Board,
    attacker: Color,
    plies_left: usize,
    ctl: &mut Control,
    exact_memo: &mut HashMap<ExactBoardKey, (MateValue, Vec<Move>)>,
    none_memo: &mut HashMap<(ExactBoardKey, usize), ()>,
) -> Result<Option<MateValue>, StopReason> {
    ctl.step()?;
    let key = ExactBoardKey::from_board(board);
    if let Some((val, _)) = exact_memo.get(&key) {
        return Ok((val.plies <= plies_left).then_some(*val));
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
        let mut best: Option<(MateValue, Vec<Move>)> = None;
        for mv in checks {
            // Keep equal-value ties within `b_val.plies - 1` so all moves in
            // `O(x)` are collected for `P_star^A` enumeration (#222 §3).
            let sub_limit = match &best {
                None => plies_left - 1,
                Some((b_val, _)) => b_val.plies - 1,
            };
            let undo = board.make_move(mv);
            let sub = eval_nr_rec(board, attacker, sub_limit, ctl, exact_memo, none_memo);
            board.unmake_move(mv, undo);
            if let Some(sub_val) = sub? {
                let cand = sub_val.add_plies(1);
                match &mut best {
                    None => best = Some((cand, vec![mv])),
                    Some((b_val, moves)) => {
                        if cand < *b_val {
                            *b_val = cand;
                            moves.clear();
                            moves.push(mv);
                        } else if cand == *b_val {
                            moves.push(mv);
                        }
                    }
                }
            }
        }
        match best {
            Some((val, moves)) => {
                exact_memo.insert(key, (val, moves));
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
            exact_memo.insert(key, (val, Vec::new()));
            return Ok(Some(val));
        }
        if plies_left == 0 || !in_check(board, board.turn) {
            none_memo.insert((key, plies_left), ());
            return Ok(None);
        }
        let evasions = defend_moves_sorted(board);
        if evasions.is_empty() {
            let val = MateValue::terminal(board, attacker);
            exact_memo.insert(key, (val, Vec::new()));
            return Ok(Some(val));
        }
        let mut best: Option<(MateValue, Vec<Move>)> = None;
        for mv in evasions {
            let undo = board.make_move(mv);
            let sub = eval_nr_rec(board, attacker, plies_left - 1, ctl, exact_memo, none_memo);
            board.unmake_move(mv, undo);
            let Some(sub_val) = sub? else {
                none_memo.insert((key, plies_left), ());
                return Ok(None);
            };
            let cand = sub_val.add_plies(1);
            match &mut best {
                None => best = Some((cand, vec![mv])),
                Some((b_val, moves)) => {
                    if cand > *b_val {
                        *b_val = cand;
                        moves.clear();
                        moves.push(mv);
                    } else if cand == *b_val {
                        moves.push(mv);
                    }
                }
            }
        }
        match best {
            Some((val, moves)) => {
                exact_memo.insert(key, (val, moves));
                Ok(Some(val))
            }
            None => {
                none_memo.insert((key, plies_left), ());
                Ok(None)
            }
        }
    }
}

struct PStarAttackerState {
    board: Board,
    depth_from_root: usize,
    remaining_plies: usize,
    optimal_moves: Vec<Move>,
    /// True iff `board` is proven to belong to `P_star^A(x_0)` and
    /// `remaining_plies` is proven to equal exact `d(x)`.
    proven_in_p_star: bool,
}

/// Enumerate `P_star^A(x_0)` by following all optimal moves `O(x)` recorded in
/// `exact_memo`. Returns `(states, complete)`.
fn enumerate_p_star_attacker(
    root: &Board,
    attacker: Color,
    exact_memo: &HashMap<ExactBoardKey, (MateValue, Vec<Move>)>,
) -> (Vec<PStarAttackerState>, bool) {
    let mut visited: HashSet<ExactBoardKey> = HashSet::new();
    let mut queue: VecDeque<(Board, usize)> = VecDeque::new();
    let mut out: Vec<PStarAttackerState> = Vec::new();
    let mut complete = true;

    let root_key = ExactBoardKey::from_board(root);
    visited.insert(root_key);
    queue.push_back((root.clone(), 0));

    while let Some((cur, depth)) = queue.pop_front() {
        let key = ExactBoardKey::from_board(&cur);
        let Some((val, opt_moves)) = exact_memo.get(&key) else {
            complete = false;
            continue;
        };
        if cur.turn == attacker {
            if out.len() >= MAX_P_STAR_STATES {
                complete = false;
                break;
            }
            out.push(PStarAttackerState {
                board: cur.clone(),
                depth_from_root: depth,
                remaining_plies: val.plies,
                optimal_moves: opt_moves.clone(),
                proven_in_p_star: true,
            });
        }
        for &mv in opt_moves {
            let next = cur.apply(mv);
            if next.turn != attacker && is_mated(&next) {
                continue;
            }
            let nkey = ExactBoardKey::from_board(&next);
            if visited.insert(nkey) {
                queue.push_back((next, depth + 1));
            }
        }
    }
    (out, complete)
}

/// Outcome of bounded `(n, r)` minimax refinement.
enum NrRefinement {
    /// Refinement completed within budget and reconstructed a verified optimal
    /// line; `value` is the certified `(n, r)` optimum under #222 §2 and
    /// `p_star_attacker` carries `P_star^A(x_0)`.
    Exact {
        value: MateValue,
        pv: Vec<Move>,
        p_star_attacker: Vec<PStarAttackerState>,
        p_star_complete: bool,
    },
    /// Refinement did not complete (zero budget, budget exhaustion, incomplete
    /// search, or PV reconstruction failure); `value` and `pv` are the covering
    /// proof fallback and do NOT certify `(n, r)` optimality across alternative
    /// attacker moves (#222 §5).
    Fallback { value: MateValue, pv: Vec<Move> },
}

/// Refine the covering proof's representative line and `(n, r)` value by
/// evaluating attacker and defender `(n, r)` choices within `budget`.
/// Returns [`NrRefinement::Exact`] only when refinement completes and the
/// reconstructed PV matches `val`; otherwise returns [`NrRefinement::Fallback`].
fn refine_nr_line(
    board: &Board,
    attacker: Color,
    fallback_val: MateValue,
    fallback_pv: Vec<Move>,
    budget: u64,
    stop: Option<&AtomicBool>,
    deadline: Option<Instant>,
) -> NrRefinement {
    let nr_budget = budget.min(NR_REFINEMENT_MAX_NODES);
    if nr_budget == 0 {
        return NrRefinement::Fallback {
            value: fallback_val,
            pv: fallback_pv,
        };
    }
    let mut ctl = Control::new(stop, deadline, Some(nr_budget));
    let mut exact_memo: HashMap<ExactBoardKey, (MateValue, Vec<Move>)> = HashMap::new();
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
        let Some((_, moves)) = exact_memo.get(&ExactBoardKey::from_board(&cur)) else {
            return NrRefinement::Fallback {
                value: fallback_val,
                pv: fallback_pv,
            };
        };
        let Some(&mv) = moves.first() else {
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
        let (p_star_attacker, p_star_complete) =
            enumerate_p_star_attacker(board, attacker, &exact_memo);
        NrRefinement::Exact {
            value: val,
            pv,
            p_star_attacker,
            p_star_complete,
        }
    } else {
        NrRefinement::Fallback {
            value: fallback_val,
            pv: fallback_pv,
        }
    }
}

/// Build fallback attacker states along the derived nominal representative line
/// when full `P_star^A` enumeration could not finish within budget.
///
/// These states have `proven_in_p_star = false`: any alternative detected here
/// is recorded in `YozumeReport::provisional_witnesses` and NEVER promotes to
/// a proven `Defect::SideSolution` (#222 §5 / PR #229 P1-1).
fn fallback_line_attacker_states(board: &Board, line: &[Move]) -> Vec<PStarAttackerState> {
    let mut states = Vec::new();
    let mut cur = board.clone();
    for (i, &mv) in line.iter().enumerate() {
        if i % 2 == 0 {
            states.push(PStarAttackerState {
                board: cur.clone(),
                depth_from_root: i,
                remaining_plies: line.len() - i,
                optimal_moves: vec![mv],
                proven_in_p_star: false,
            });
        }
        cur = cur.apply(mv);
    }
    states
}

// Controlled Stage 7 helpers over `P_star^A` / representative lines share a
// single `Control` capped at `alt_budget`.

/// Controlled Stage 7 helper over all attacker states along `line`, returning
/// both the [`YozumeReport`] and the total nodes charged to the shared
/// Stage 7 [`Control`] across all states and candidates.
pub fn check_yozume_on_line_controlled_with_usage(
    board: &Board,
    line: &[Move],
    p_star_complete: bool,
    alt_budget: u64,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (YozumeReport, u64) {
    let mut states = fallback_line_attacker_states(board, line);
    if p_star_complete {
        for st in &mut states {
            st.proven_in_p_star = true;
        }
    }
    check_yozume_on_p_star_with_usage(&states, p_star_complete, alt_budget, stop, deadline)
}

fn check_yozume_on_p_star_with_usage(
    states: &[PStarAttackerState],
    p_star_complete: bool,
    alt_budget: u64,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (YozumeReport, u64) {
    let mut report = YozumeReport {
        p_star_complete,
        checked_attacker_states: states.len(),
        ..YozumeReport::default()
    };
    let per_ev_budget = if alt_budget == 0 {
        0
    } else {
        (alt_budget / 2).clamp(1, YOZUME_PER_EVASION_CAP)
    };
    let mut total_ctl = Control::new(stop.as_deref(), deadline, Some(alt_budget));
    let mut solver_candidates_used = 0usize;

    for st in states {
        let checks = checking_moves(&st.board);
        let Some(&chosen_mv) = st.optimal_moves.first() else {
            continue;
        };
        let mut reps: Vec<Move> = vec![chosen_mv];
        let mut witness: Option<YozumeWitness> = None;

        // 1. Check whether `O(x)` itself already contains two non-`~_x` moves.
        for &opt_mv in st.optimal_moves.iter().skip(1) {
            if !reps
                .iter()
                .any(|&r| same_solution_r0_among_checks(&st.board, &checks, r, opt_mv))
            {
                reps.push(opt_mv);
                witness = Some(YozumeWitness {
                    board: st.board.clone(),
                    depth_from_root: st.depth_from_root,
                    remaining_plies: st.remaining_plies,
                    chosen_mv,
                    alt_mv: opt_mv,
                    alt_bound: ProofBound::exact(st.remaining_plies),
                    is_final_move: st.remaining_plies == 1,
                });
                break;
            }
        }

        // 2. Fast O(checks) 1-ply mate pass (zero solver allocations).
        if witness.is_none() {
            for &mv in &checks {
                if reps
                    .iter()
                    .any(|&r| same_solution_r0_among_checks(&st.board, &checks, r, mv))
                {
                    continue;
                }
                if is_mated(&st.board.apply(mv)) {
                    reps.push(mv);
                    witness = Some(YozumeWitness {
                        board: st.board.clone(),
                        depth_from_root: st.depth_from_root,
                        remaining_plies: st.remaining_plies,
                        chosen_mv,
                        alt_mv: mv,
                        alt_bound: ProofBound::exact(1),
                        is_final_move: st.remaining_plies == 1,
                    });
                    break;
                }
            }
        }

        // 3. Unbounded `C(x)` pass for remaining non-1-ply checking moves
        //    (catches side solutions strictly longer than `remaining_plies`).
        let mut state_unknowns = 0usize;
        if witness.is_none() {
            for &mv in &checks {
                if reps
                    .iter()
                    .any(|&r| same_solution_r0_among_checks(&st.board, &checks, r, mv))
                {
                    continue;
                }
                let bound = if solver_candidates_used >= YOZUME_MAX_SOLVER_CANDIDATES
                    || total_ctl.remaining_budget() == Some(0)
                    || total_ctl.check_now().is_err()
                {
                    ProofBound::unknown()
                } else {
                    solver_candidates_used += 1;
                    evaluate_unbounded_check_candidate_controlled(
                        &st.board,
                        mv,
                        per_ev_budget,
                        &mut total_ctl,
                        stop.clone(),
                    )
                };
                match bound.in_c_set() {
                    Verdict::Yes => {
                        reps.push(mv);
                        witness = Some(YozumeWitness {
                            board: st.board.clone(),
                            depth_from_root: st.depth_from_root,
                            remaining_plies: st.remaining_plies,
                            chosen_mv,
                            alt_mv: mv,
                            alt_bound: bound,
                            is_final_move: st.remaining_plies == 1,
                        });
                        break;
                    }
                    Verdict::No => {}
                    Verdict::Unknown => {
                        state_unknowns += 1;
                    }
                }
            }
        }

        if let Some(w) = witness {
            if !st.proven_in_p_star {
                report.provisional_witnesses.push(w);
            } else if w.is_final_move {
                report.final_move_witnesses.push(w);
            } else {
                report.non_final_witnesses.push(w);
            }
        } else if state_unknowns > 0 {
            report.unknown_candidates += state_unknowns;
            if st.remaining_plies == 1 {
                report.unknown_final_states += 1;
            } else {
                report.unknown_non_final_states += 1;
            }
        }
    }

    // PR #229 fix4: report executed nodes only (excluding one rejected
    // over-budget probe) so the Stage 7 charge strictly satisfies
    // `<= alt_budget` and the caller's cumulative accounting holds.
    (
        report,
        executed_nodes_from_step_control(&total_ctl, Some(alt_budget)),
    )
}

/// Derive the composed line without consulting the composer's solution.
///
/// `node_limit` bounds Stage 1 solving; `alt_budget` is the cumulative
/// executed-node budget shared across Stages 4–7 (`filter_pv_controlled`,
/// `verify_sakui_controlled`, `check_yozume_on_p_star`, and
/// `analyze_line_controlled`). Each stage's executed nodes are subtracted from
/// the remaining budget, with anti-starvation caps (`remaining / 4` for
/// Stage 5 and `remaining / 3` for Stage 7, leaving the entire remaining
/// budget for Stage 6) so earlier stages cannot starve downstream variation
/// and yozume checks.
pub fn derive_sakui(board: &Board, node_limit: u64, alt_budget: u64) -> SakuiOutcome {
    derive_sakui_controlled(board, node_limit, alt_budget, None, None)
}

/// Controlled form of [`derive_sakui`] that propagates `node_limit`,
/// `alt_budget`, cancellation (`stop`), and wall-clock `deadline` across
/// Stages 1–7 so every sub-stage terminates deterministically within budget.
///
/// `alt_budget` is a single cumulative executed-node budget shared across
/// Stages 4–7 (excluding rejected over-budget probes), so
/// `stage4 + stage5 + stage6 + stage7 <= alt_budget` strictly. Stage 5
/// (`verify_sakui`) is capped at `remaining / 4` and Stage 7
/// (`check_yozume_on_p_star`) runs before Stage 6 with a `remaining / 3` cap,
/// giving Stage 6 (`analyze_line`) all remaining budget without dead reserve.
pub fn derive_sakui_controlled(
    board: &Board,
    node_limit: u64,
    alt_budget: u64,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> SakuiOutcome {
    derive_sakui_impl(board, node_limit, alt_budget, alt_budget, stop, deadline)
}

fn derive_sakui_impl(
    board: &Board,
    node_limit: u64,
    alt_budget: u64,
    filter_budget: u64,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> SakuiOutcome {
    let attacker = board.turn;
    let mut solver = Box::new(DfpnSolver::new(node_limit));
    // Stage 1 only consumes `last_covering_proof_dag()` and discards the
    // presentation `pv`, so skip presentation-only PV selection / cleaning.
    solver.set_pv_select(false);
    solver.set_pv_clean(false);
    solver.set_cancellation(stop.clone(), deadline);
    match solver.solve(board) {
        DfpnResult::NoMate { .. } => SakuiOutcome::NoMate,
        DfpnResult::Unknown { .. } => SakuiOutcome::Unknown,
        DfpnResult::Mate { .. } => {
            let Some(dag) = solver.last_covering_proof_dag() else {
                return SakuiOutcome::Unknown;
            };
            let mut ctl = Control::new(stop.as_deref(), deadline, Some(node_limit.max(50_000)));
            let Ok(Some(vp)) = verify_proof_dag_covering(board, dag, attacker, &mut ctl) else {
                return SakuiOutcome::Unknown;
            };
            let proof_dag_nodes = dag.len();
            let (value, value_refined, raw_pv, p_star_opt) = match refine_nr_line(
                board,
                attacker,
                vp.value,
                vp.pv,
                alt_budget,
                stop.as_deref(),
                deadline,
            ) {
                NrRefinement::Exact {
                    value,
                    pv,
                    p_star_attacker,
                    p_star_complete,
                } => (value, true, pv, Some((p_star_attacker, p_star_complete))),
                NrRefinement::Fallback { value, pv } => (value, false, pv, None),
            };
            // Stages 4–7 share `alt_budget` cumulatively (executed nodes only,
            // subtracting each stage's actual usage sequentially).
            let mut stage_usage = Stage4To7Usage::default();
            let mut remaining_alt = alt_budget;

            // Stage 4: futile-interposition filtering under the shared
            // `alt_budget`, stop flag, and deadline. An interruption here
            // (`Err(_)`) means removable futile interpositions may still remain
            // in `raw_pv`, so we MUST NOT treat it as `dropped == 0` (success)
            // and MUST NOT expose `raw_pv` as the filtered nominal `line`.
            // Keep the already-proven mate (`SakuiOutcome::Derived`) and
            // `raw_line`, leave `line` empty, and force every filtering-dependent
            // classification to `Unknown` / `Undetermined`.
            let stage4_cap = filter_budget.min(remaining_alt);
            let mut filter_ctl = Control::new(stop.as_deref(), deadline, Some(stage4_cap));
            let (line, dropped, filter_aborted) =
                match mudaai::filter_pv_controlled(board, &raw_pv, &mut filter_ctl) {
                    Ok((line, dropped)) => (line, dropped, false),
                    Err(_) => (Vec::new(), 0, true),
                };
            stage_usage.stage4_filter_nodes =
                executed_nodes_from_step_control(&filter_ctl, Some(stage4_cap));
            remaining_alt = remaining_alt.saturating_sub(stage_usage.stage4_filter_nodes);

            let (report, analysis, yozume) = if filter_aborted {
                (
                    SakuiReport {
                        line_valid: false,
                        defences: Vec::new(),
                        attackers: Vec::new(),
                        holds: false,
                        outcome: crate::sakui::SakuiOutcome::Unknown,
                        counterexample: None,
                        cache_stats: crate::solver::SolverCacheStats::default(),
                        cascade_stats: crate::sakui::CascadeStats::default(),
                    },
                    LineAnalysis {
                        line_valid: false,
                        plies: Vec::new(),
                    },
                    YozumeReport {
                        p_star_complete: false,
                        ..YozumeReport::default()
                    },
                )
            } else {
                // Stage 5: anti-starvation cap `remaining_alt / 4` so Stage 5
                // cannot exhaust the shared pool and starve Stages 6 & 7.
                let stage5_cap = remaining_alt / 4;
                let sakui_fast_nodes = if stage5_cap == 0 {
                    0
                } else {
                    (stage5_cap / 8).clamp(1, 250_000)
                };
                let sakui_plan = AltBudgetPlan {
                    default: PlyBudget {
                        fast_nodes: sakui_fast_nodes,
                        decider_multiplier: 2,
                    },
                    per_ply: Vec::new(),
                    cascade: DeciderCascadeConfig::default(),
                    total_node_budget: Some(stage5_cap),
                };
                let (report, stage5_usage) = verify_sakui_controlled_with_usage(
                    board,
                    &line,
                    &sakui_plan,
                    stop.clone(),
                    deadline,
                );
                stage_usage.stage5_verify_sakui_nodes = stage5_usage.total();
                remaining_alt = remaining_alt.saturating_sub(stage_usage.stage5_verify_sakui_nodes);

                // Stage 7: #222 §3・§5 unbounded `C(x) / ~_x` across `P_star^A`,
                // capped at `remaining_alt / 3` (anti-starvation for Stage 6).
                // Running Stage 7 before Stage 6 guarantees Stage 7 is never
                // starved while allowing Stage 6 to use 100% of any unspent
                // budget from Stages 4, 5, and 7 without leaving dead reserve.
                let stage7_cap = remaining_alt / 3;
                let (yozume, stage7_nodes) = match p_star_opt {
                    Some((states, complete)) if dropped == 0 => check_yozume_on_p_star_with_usage(
                        &states,
                        complete,
                        stage7_cap,
                        stop.clone(),
                        deadline,
                    ),
                    _ => {
                        let states = fallback_line_attacker_states(board, &line);
                        check_yozume_on_p_star_with_usage(
                            &states,
                            false,
                            stage7_cap,
                            stop.clone(),
                            deadline,
                        )
                    }
                };
                stage_usage.stage7_yozume_nodes = stage7_nodes;
                remaining_alt = remaining_alt.saturating_sub(stage_usage.stage7_yozume_nodes);

                // Stage 6: `analyze_line` receives the entire remaining shared
                // budget (at least 50% of `alt_budget` even if Stages 5 and 7
                // both saturate their caps, and up to ~100% when they finish
                // cheaply), using the full two-stage nominal decider cascade
                // and REQ-002 futile-interposition collapse classification.
                let stage6_cap = remaining_alt;
                let analyze_fast_nodes = if stage6_cap == 0 {
                    0
                } else {
                    (stage6_cap / 8).clamp(1, 250_000)
                };
                let analyze_plan = AltBudgetPlan {
                    default: PlyBudget {
                        fast_nodes: analyze_fast_nodes,
                        decider_multiplier: 4,
                    },
                    per_ply: Vec::new(),
                    cascade: DeciderCascadeConfig::default(),
                    total_node_budget: Some(stage6_cap),
                };
                let (analysis, stage6_usage) = analyze_line_budgeted_controlled_with_usage(
                    board,
                    &line,
                    &analyze_plan,
                    stop.clone(),
                    deadline,
                );
                stage_usage.stage6_analyze_line_nodes = stage6_usage.total();
                (report, analysis, yozume)
            };

            let total_plies = line.len();
            let tsumekawari =
                !filter_aborted && yozume.has_defect_under(total_plies, UniquenessPolicy::R0);
            let final_move_yozume = !filter_aborted && !yozume.final_move_witnesses.is_empty();
            let yozume_undetermined =
                filter_aborted || yozume.is_undetermined_under(total_plies, UniquenessPolicy::R0);

            let variations = !filter_aborted
                && analysis
                    .plies
                    .iter()
                    .filter(|p| !p.attacker)
                    .any(|p| p.alternatives.iter().any(|a| a.verdict == Verdict::Yes));
            // Surplus classification (#222 §2 / §5):
            // - When `(n, r)` refinement did NOT complete (`!value_refined`) or
            //   mudaai filtering was interrupted (`filter_aborted`), we cannot
            //   certify nominal-line surplus (removable interpositions may
            //   remain in `raw_line`). Conservatively leave `surplus = false`
            //   and mark `surplus_undetermined = true`.
            // - When refinement and filtering both completed and no futile
            //   interpositions were stripped (`dropped == 0`), surplus comes
            //   directly from the certified `(n, r)` value. When mudaai
            //   filtering stripped futile interposition-capture pairs, measure
            //   the filtered nominal line's terminal hand so stripped
            //   interpositions are not reported as nominal main-line surplus.
            let (surplus, surplus_undetermined) = if !value_refined || filter_aborted {
                (false, true)
            } else if dropped == 0 {
                (value.has_surplus(), false)
            } else {
                let final_board = line.iter().fold(board.clone(), |b, mv| b.apply(*mv));
                (final_board.hand(attacker).iter().any(|&n| n > 0), false)
            };
            let unique = !filter_aborted
                && report.line_valid
                && report.defences.iter().all(|d| d.ok)
                && !tsumekawari
                && !yozume_undetermined;
            let defender_uniqueness = if filter_aborted {
                DefenderUniqueness::Undetermined
            } else {
                defender_uniqueness(&analysis)
            };
            let flags = SakuiFlags {
                unique,
                defender_uniqueness,
                strict_unique: unique && defender_uniqueness == DefenderUniqueness::Unique,
                tsumekawari,
                final_move_yozume,
                yozume_undetermined,
                variations,
                surplus,
                surplus_undetermined,
            };
            // Variation classification runs inside the same shared
            // `alt_budget` contract as Stages 4-7: it may only spend what
            // Stages 4-7 left unspent, and honours stop/deadline.
            // Exhaustion/cancellation leaves branches `Undetermined`
            // instead of running outside the budget.
            let remaining_after_stages = alt_budget.saturating_sub(stage_usage.total());
            let var_node_limit = if remaining_after_stages == 0 {
                0
            } else {
                node_limit.min(25_000)
            };
            let var_nr_budget = if remaining_after_stages == 0 {
                0
            } else {
                alt_budget.min(40_000)
            };
            let (variation_classification, variation_nodes) =
                classify_variations_controlled_with_usage(
                    board,
                    &line,
                    var_node_limit,
                    var_nr_budget,
                    crate::sakui::CountingModel::BasicAllLegal,
                    &crate::convention::ConventionRuleset::DEFAULT,
                    Some(remaining_after_stages),
                    stop.clone(),
                    deadline,
                );
            stage_usage.variation_classification_nodes = variation_nodes;
            SakuiOutcome::Derived(SakuiDerivation {
                line,
                raw_line: raw_pv,
                filter_aborted,
                bound: vp.upper_bound.min(value.plies),
                value,
                value_refined,
                proof_dag_nodes,
                unique,
                flags,
                yozume,
                report,
                analysis,
                variation_classification,
                stage4_to_7_usage: stage_usage,
            })
        }
    }
}

#[cfg(test)]
mod filter_abort_tests {
    use super::*;
    use crate::check::{classify_check_outcome, Completeness, MateStatus};
    use crate::convention::ConventionRuleset;

    #[test]
    fn filter_pv_abort_alone_with_refined_nr_never_certifies_surplus_or_completeness() {
        // Futile-interposition 3-ply strict mate (`7d5d S*5e 5d5e`, surplus silver)
        // whose filtered nominal line is 1 ply (`7d5d`, NO surplus).
        // Give Stage 3 (`refine_nr_line`) full budget (`alt_budget = 200_000`) so
        // `value_refined == true` and `value.has_surplus() == true`, while
        // starving ONLY Stage 4 (`filter_budget = 1`) so `filter_pv_controlled`
        // aborts with `StopReason::NodeBudget`.
        // Before the fix, `filter_pv_controlled`'s `Err` was flattened into
        // `(raw_pv, 0)` -> `dropped == 0` -> `surplus = value.has_surplus() == true`
        // (`Defect::SurplusHand` / `Completeness::Incomplete`).
        // After the fix, the proven mate is preserved while all filtering-dependent
        // classifications stay Unknown / Undetermined with zero defects.
        let board = Board::from_sfen("9/9/9/2R6/3p1p3/3pkp3/3NpN3/4G4/4K4 b s 1").unwrap();
        let outcome = derive_sakui_impl(&board, 100_000, 200_000, 1, None, None);
        match &outcome {
            SakuiOutcome::Derived(d) => {
                assert!(
                    d.value_refined,
                    "Stage 3 must be refined to isolate Stage 4 abort"
                );
                assert!(
                    d.value.has_surplus(),
                    "raw 3-ply value must have surplus so pre-fix dropped==0 would falsely emit SurplusHand"
                );
                assert!(
                    d.filter_aborted,
                    "filter_aborted must be set on Stage 4 abort"
                );
                assert!(
                    d.line.is_empty(),
                    "aborted filter must not return raw 3-ply PV as filtered nominal line"
                );
                assert_eq!(
                    d.raw_line.len(),
                    3,
                    "raw proof line must be preserved separately"
                );
                assert!(!d.flags.surplus, "aborted filter must not certify surplus");
                assert!(d.flags.surplus_undetermined);
                assert!(d.flags.yozume_undetermined);
                assert_eq!(
                    d.flags.defender_uniqueness,
                    DefenderUniqueness::Undetermined
                );
                assert!(!d.flags.unique);
                assert_eq!(d.report.outcome, crate::sakui::SakuiOutcome::Unknown);
            }
            other => panic!("expected Derived preserving proven mate, got {other:?}"),
        }
        let checked = classify_check_outcome(&board, outcome, &ConventionRuleset::DEFAULT);
        assert_eq!(checked.mate_status, MateStatus::ProvenMate);
        let sol = checked
            .solution
            .as_ref()
            .expect("proven mate must be preserved");
        assert_eq!(
            sol.nominal_len, None,
            "aborted filter must never report raw 3-ply length as nominal_len"
        );
        assert!(!sol.nominal_filtered);
        assert!(sol.line.is_empty());
        assert_eq!(sol.raw_line.len(), 3);
        assert_eq!(sol.proven_bound_strict, 3);
        assert_eq!(sol.lengths.mudaai_excluded.observed, None);
        assert_eq!(sol.lengths.composition_evaluated.observed, None);
        assert!(checked.defects.is_empty());
        assert!(checked.unverified.nominal_filter_undetermined);
        assert!(checked.unverified.surplus_undetermined);
        assert!(checked.unverified.yozume_undetermined);
        assert!(checked.unverified.defender_uniqueness_undetermined);
        assert_eq!(checked.completeness, Completeness::Unknown);
    }
}
