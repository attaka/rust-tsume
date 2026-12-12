//! Full sakui derivation from a verified covering proof (MISSION goal 3).
//!
//! The engine solves the position, aggregates the covering `ProofDag` with
//! `(n, r)` values (#222 §2: attacker minimizes `(plies, no_surplus)`,
//! defender maximizes `(plies, no_surplus)`), refines attacker branches
//! within budget when alternative checking moves can improve `(n, r)`,
//! applies `mudaai::filter_pv` post-hoc to produce an operational shortened
//! candidate line (while preserving the strict-model representative line
//! separately from the proven strict forced-mate upper bound), checks unbounded
//! side solutions `C(x)` across `P_star^A` under #222 §3・§5 (`R_0` and
//! `R_strict`), and checks the operational candidate line and defender
//! variations.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::convention::UniquenessPolicy;
pub use crate::convention::{CandidateStatus, CandidateStatusReason};
use crate::dfpn::{DfpnResult, DfpnSolver};
use crate::movegen::{checking_moves, evasion_moves, in_check, is_mated, legal_moves};
use crate::mudaai;
use crate::piece::Color;
use crate::proof::{verify_proof_dag_covering, ExactBoardKey, MateValue};
use crate::sakui::{
    analyze_line, defender_uniqueness, evaluate_unbounded_check_candidate,
    same_solution_r0_among_checks, verify_sakui, DefenderUniqueness, LineAnalysis, ProofBound,
    SakuiReport, Verdict,
};
use std::collections::{HashMap, HashSet, VecDeque};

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

/// A derived strict forced-mate upper bound, strict-model representative line,
/// operational shortened candidate line, and independent checks.
///
/// # Source Compatibility (Breaking API Change — Issue #233 Stage 1)
///
/// Adding the public fields [`SakuiDerivation::strict_line`],
/// [`SakuiDerivation::candidate_status`], and
/// [`SakuiDerivation::covering_upper_bound`] to this non-`#[non_exhaustive]`
/// struct is a **source-breaking public API change** for external callers that
/// construct `SakuiDerivation { ... }` via struct literals or destructure all
/// fields exhaustively without `..`. Callers that only read pre-existing fields
/// (`line`, `bound`, `value`, `value_refined`, `proof_dag_nodes`, `unique`,
/// `flags`, `yozume`, `report`, `analysis`) or match with `..` remain
/// source-compatible.
#[derive(Debug, Clone, PartialEq)]
pub struct SakuiDerivation {
    /// Operational shortened candidate line produced by post-hoc
    /// `mudaai::filter_pv` on `strict_line` (kept for compatibility; not a
    /// certified convention-optimal line).
    pub line: Vec<Move>,
    /// Strict-model representative line (single PV) prior to `mudaai::filter_pv`.
    ///
    /// This representative line alone is **not** a forced-mate proof: proving a
    /// forced mate requires covering every legal defender reply. The
    /// independently verified covering `ProofDag` upper bound `U` is recorded
    /// in [`SakuiDerivation::covering_upper_bound`], the overall proven strict
    /// forced-mate upper bound (`vp.upper_bound.min(value.plies)`) is reported
    /// separately in [`SakuiDerivation::bound`] (see its documentation for the
    /// distinction between the independently verified covering `ProofDag` bound
    /// `U` and bounded `(n, r)` refinement `V` via `exact_memo`), and
    /// [`SakuiDerivation::proof_dag_nodes`] records only the node count of the
    /// verified covering `ProofDag` (certificate-reference metadata, not a ply
    /// bound).
    ///
    /// Provenance depends on refinement:
    /// - When [`SakuiDerivation::value_refined`] is `true`, this line is
    ///   reconstructed from `exact_memo` inside bounded basic-model `(n, r)`
    ///   minimax refinement (`refine_nr_line`).
    /// - When [`SakuiDerivation::value_refined`] is `false` (fallback), this line
    ///   is extracted as a representative path from the verified covering
    ///   `ProofDag` (`vp.pv`); in that fallback case `strict_line.len()` does
    ///   not certify an exact strict shortest mate length.
    pub strict_line: Vec<Move>,
    /// Certification status of the composition-convention candidate (`line`),
    /// kept separate from the proven strict forced-mate upper bound (`bound`),
    /// the covering `ProofDag` upper bound (`covering_upper_bound`), the
    /// covering `ProofDag` node-count metadata (`proof_dag_nodes`), and the
    /// strict-model representative line (`strict_line`).
    pub candidate_status: CandidateStatus,
    /// Upper bound `U = vp.upper_bound` directly certified by the independently
    /// verified covering `ProofDag` (`verify_proof_dag_covering`).
    ///
    /// Kept distinct from [`SakuiDerivation::bound`] (`min(U, value.plies)`) so
    /// downstream reporting (`LengthBreakdown` / `CertificateRef`) can distinguish
    /// the independently verified covering `ProofDag` bound `U` from any tighter
    /// value `V = value.plies < U` established solely by bounded `(n, r)`
    /// refinement (`exact_memo`).
    pub covering_upper_bound: usize,
    /// Proven forced-mate upper bound under strict (all-legal, mudaai-allowing)
    /// rules, computed as `covering_upper_bound.min(value.plies)` (distinct from
    /// the single representative PV in [`SakuiDerivation::strict_line`]).
    ///
    /// Its certification basis depends on [`SakuiDerivation::value_refined`]
    /// and on whether refinement tightens [`SakuiDerivation::covering_upper_bound`]
    /// (`U = vp.upper_bound`):
    /// - **Fallback (`value_refined == false`)**: `refine_nr_line` falls back
    ///   to `vp.value` (`value.plies == U`), so `bound == U` is certified
    ///   directly by the independently verified covering `ProofDag`
    ///   (`verify_proof_dag_covering`, whose node count is recorded in
    ///   [`SakuiDerivation::proof_dag_nodes`]), which covers every legal
    ///   defender reply from the root.
    /// - **Refined, unchanged (`value_refined == true` and `value.plies == U`)**:
    ///   `bound` equals `U` (independently verified by the covering `ProofDag`)
    ///   and is additionally confirmed as the exact basic-model `(n, r)` optimum
    ///   by `exact_memo`.
    /// - **Refined, tightened (`value_refined == true` and `value.plies < U`)**:
    ///   the covering `ProofDag` independently certifies forced-mate existence
    ///   and `U` (`covering_upper_bound`), while the tighter value
    ///   `bound == value.plies` is established by completed bounded basic-model
    ///   `(n, r)` minimax refinement (`refine_nr_line` / `eval_nr_rec` /
    ///   `exact_memo`) and is reported separately as
    ///   `RefinedNotIndependentlyCertified` (not attributed to the covering
    ///   `ProofDag` `CertificateRef`).
    ///
    /// In all three cases `bound` is a proven forced-mate upper bound (and when
    /// `value_refined == true`, the exact basic-model `(n, r)` mate length).
    pub bound: usize,
    /// Aggregated `(n, r)` value under #222 §2 carried across branches.
    /// Guaranteed to be the exact `(n, r)` optimum only when `value_refined`
    /// is `true`; otherwise it is the covering-proof fallback value.
    pub value: MateValue,
    /// True iff bounded `(n, r)` minimax refinement completed within budget
    /// and reconstructed a verified optimal line, certifying `value` as the
    /// exact `(n, r)` optimum across all attacker and defender branches.
    pub value_refined: bool,
    /// Number of nodes in the independently verified covering `ProofDag`
    /// (certificate-reference metadata identifying DAG size; not a ply bound).
    pub proof_dag_nodes: usize,
    /// True only when the line holds and attacker uniqueness holds under `R_0`.
    pub unique: bool,
    pub flags: SakuiFlags,
    /// Full `P_star^A` unbounded `C(x)` side-solution report (#222 §3・§5).
    pub yozume: YozumeReport,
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

fn defend_moves_sorted(board: &Board) -> Vec<Move> {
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
/// Records ALL optimal moves `O(x)` achieving `V(x)` in `exact_memo` so
/// `P_star^A` can be enumerated across optimal defender/attacker branches.
fn eval_nr_rec(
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
) -> NrRefinement {
    let nr_budget = budget.min(NR_REFINEMENT_MAX_NODES);
    if nr_budget == 0 {
        return NrRefinement::Fallback {
            value: fallback_val,
            pv: fallback_pv,
        };
    }
    let mut ctl = Control::new(None, None, Some(nr_budget));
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

/// Build fallback attacker states along the operational shortened candidate
/// line when full `P_star^A` enumeration could not finish within budget.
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

/// Check unbounded attacker side solutions `C(x) / ~_x` across `states`
/// (`P_star^A`, or representative line on fallback) under #222 §3・§5.
fn check_yozume_on_p_star(
    states: &[PStarAttackerState],
    p_star_complete: bool,
    alt_budget: u64,
) -> YozumeReport {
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
                let bound = if solver_candidates_used >= YOZUME_MAX_SOLVER_CANDIDATES {
                    ProofBound::unknown()
                } else {
                    solver_candidates_used += 1;
                    evaluate_unbounded_check_candidate(&st.board, mv, per_ev_budget)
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

    report
}

/// Derive the proven strict forced-mate upper bound, strict-model representative line, and
/// operational shortened candidate line without consulting the composer's
/// solution.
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
            let (value, value_refined, raw_pv, p_star_opt) =
                match refine_nr_line(board, attacker, vp.value, vp.pv, alt_budget) {
                    NrRefinement::Exact {
                        value,
                        pv,
                        p_star_attacker,
                        p_star_complete,
                    } => (value, true, pv, Some((p_star_attacker, p_star_complete))),
                    NrRefinement::Fallback { value, pv } => (value, false, pv, None),
                };
            let (line, dropped) = mudaai::filter_pv(board, &raw_pv);
            let candidate_status = CandidateStatus::from_stage1_derivation(value_refined, dropped);
            let report = verify_sakui(board, &line);
            let analysis = analyze_line(board, &line, alt_budget);

            // #222 §3・§5: check unbounded `C(x) / ~_x` across `P_star^A`
            // (falling back to the derived line when full `P_star^A` could not
            // be enumerated, while marking `p_star_complete = false`).
            let yozume = match p_star_opt {
                Some((states, complete)) if dropped == 0 => {
                    check_yozume_on_p_star(&states, complete, alt_budget)
                }
                _ => {
                    let states = fallback_line_attacker_states(board, &line);
                    check_yozume_on_p_star(&states, false, alt_budget)
                }
            };

            let total_plies = line.len();
            let tsumekawari = yozume.has_defect_under(total_plies, UniquenessPolicy::R0);
            let final_move_yozume = !yozume.final_move_witnesses.is_empty();
            let yozume_undetermined =
                yozume.is_undetermined_under(total_plies, UniquenessPolicy::R0);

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
            let unique = report.line_valid
                && report.defences.iter().all(|d| d.ok)
                && !tsumekawari
                && !yozume_undetermined;
            let defender_uniqueness = defender_uniqueness(&analysis);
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
            SakuiOutcome::Derived(SakuiDerivation {
                line,
                strict_line: raw_pv,
                candidate_status,
                covering_upper_bound: vp.upper_bound,
                bound: vp.upper_bound.min(value.plies),
                value,
                value_refined,
                proof_dag_nodes,
                unique,
                flags,
                yozume,
                report,
                analysis,
            })
        }
    }
}
