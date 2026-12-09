//! Composed-line (作意) verification: does the solver's notion of mate
//! agree with the composer's line?
//!
//! Three checks, all counting length the way compositions do (a defence
//! that is only a futile interposition does not extend the count --
//! mate modulo mudaai):
//! 1. The line itself is valid and ends in mate (modulo mudaai).
//! 2. Defence completeness: at every defender node on the line, every
//!    other legal defence also leads to mate within the remaining
//!    length. (The composer's chosen defence need not be unique, but
//!    no defence may escape.)
//! 3. Attacker uniqueness: at every attacker node on the line, no other
//!    checking move mates within the remaining length (no 余詰).
//!
//! Together these say the composed line is a genuine forced mate of
//! exactly its stated length, which is what "solving as composed"
//! (作意通りに解ける) means in checkable form.
//!
//! All sub-queries are three-valued ([`Verdict`]): a node budget
//! running out yields `Unknown`, never a verdict. An alternative
//! whose status is unknown makes its [`AltCheck`] not-ok, so
//! `holds` is true only when every check was actually proven.
//! (Until 2026-12-01 this module returned plain `bool` and counted
//! budget exhaustion as "does not mate", which could report a work
//! with an unexamined mating alternative as complete. Review P0-1.)
//!
//! The alternative search is a two-stage contract (Issue #55, P0
//! fix; design in `docs/research/muse/NOMINAL_FIX_COMPARISON.md`).
//! The bounded search above is only the fast prover: its `Yes` is a
//! sound proof of mate within the nominal remaining length, but its
//! `No` is *not* a proof of the negation, because it counts plies
//! strictly and absorbs futile interpositions only at terminal
//! nodes (SEMANTICS.md sec. 6, P0-3). Alternatives the fast prover
//! does not prove are therefore handed to a decider
//! ([`decide_mate_within_nominal`]) that delegates the predicate to
//! the mudaai-exclusion search, whose counting is nominal
//! throughout. The report's [`SakuiOutcome`] summarises the result
//! three-valued: `Complete` only when every alternative was decided
//! in the line's favour, `Incomplete` only with a verified
//! counterexample ([`SakuiReport::counterexample`]), and `Unknown`
//! when some alternative stayed undecided. `holds` is kept for
//! compatibility and means exactly `outcome == Complete`.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::movegen::{checking_moves, evasion_moves, is_mated};

/// Extract the number of *executed* nodes from a `Control::step()`-driven
/// [`Control`], excluding any single rejected over-budget probe attempt.
///
/// `Control::step()` increments `nodes_used` before checking
/// `nodes_used > node_budget`, so when `stop_reason() == Some(StopReason::NodeBudget)`
/// the final increment represents a rejected probe that did not execute a node.
/// Subtracting that rejected probe (and clamping to `limit`) guarantees that
/// cumulative executed-node accounting satisfies `used <= limit` strictly.
pub(crate) fn executed_nodes_from_step_control(ctl: &Control, limit: Option<u64>) -> u64 {
    let raw = ctl.nodes_used();
    let executed = if ctl.stop_reason() == Some(StopReason::NodeBudget) {
        raw.saturating_sub(1)
    } else {
        raw
    };
    match limit {
        Some(cap) => executed.min(cap),
        None => executed,
    }
}

fn all_evasions(board: &Board) -> Vec<Move> {
    debug_assert!(crate::movegen::in_check(board, board.turn));
    let (mut real, inters) = evasion_moves(board);
    real.extend(inters);
    real
}

/// Same-solution equivalence relation `~_x` under the default convention `R_0`
/// (#222 §3 / #219).
///
/// Two legal checking moves `m1, m2 ∈ L_0(x)` on `board` are equivalent iff:
/// 1. `m1 == m2` (identical move), OR
/// 2. Final-move promote / unpromote pair: same board piece and same `(from, to)`
///    squares, `m1.promote != m2.promote`, both are legal checking moves, both
///    reach strict checkmate `M` (`is_mated`) in 1 move, and the attacker's hand
///    after the move is identical.
///
/// Non-final promote/unpromote differences, different pieces/squares, illegal
/// moves, or moves that do not both reach `M` in 1 move are never equivalent.
pub fn same_solution_r0(board: &Board, m1: Move, m2: Move) -> bool {
    let checks = checking_moves(board);
    same_solution_r0_among_checks(board, &checks, m1, m2)
}

pub(crate) fn same_solution_r0_among_checks(
    board: &Board,
    checks: &[Move],
    m1: Move,
    m2: Move,
) -> bool {
    if !checks.contains(&m1) || !checks.contains(&m2) {
        return false;
    }
    if m1 == m2 {
        return true;
    }
    let (Some(from1), Some(from2)) = (m1.from, m2.from) else {
        return false;
    };
    if m1.drop_kind.is_some()
        || m2.drop_kind.is_some()
        || from1 != from2
        || m1.to != m2.to
        || m1.promote == m2.promote
    {
        return false;
    }
    let attacker = board.turn;
    let b1 = board.apply(m1);
    let b2 = board.apply(m2);
    is_mated(&b1) && is_mated(&b2) && b1.hand(attacker) == b2.hand(attacker)
}

/// Certified counted-length bounds `(\underline{n}, \overline{n})` for a
/// state or candidate move (#222 §5 proof boundary).
///
/// A candidate's counted length is determined (`exact_len() == Some(n)`) iff
/// both lower bound `lower` and upper bound `upper` are finite and equal.
/// Unbounded disproof (`V(x) = \infty`) is represented strictly by
/// `no_mate == true`, which is only set from an independently verified
/// unbounded disproof (never from a bounded search failing to find a mate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProofBound {
    pub lower: Option<usize>,
    pub upper: Option<usize>,
    pub no_mate: bool,
}

impl ProofBound {
    pub const fn exact(n: usize) -> Self {
        Self {
            lower: Some(n),
            upper: Some(n),
            no_mate: false,
        }
    }

    pub const fn upper_only(ub: usize) -> Self {
        Self {
            lower: None,
            upper: Some(ub),
            no_mate: false,
        }
    }

    pub const fn lower_only(lb: usize) -> Self {
        Self {
            lower: Some(lb),
            upper: None,
            no_mate: false,
        }
    }

    pub const fn proven_no_mate() -> Self {
        Self {
            lower: None,
            upper: None,
            no_mate: true,
        }
    }

    pub const fn unknown() -> Self {
        Self {
            lower: None,
            upper: None,
            no_mate: false,
        }
    }

    /// Returns `Some(n)` iff both `\underline{n}` and `\overline{n}` are
    /// proven equal to `n` (#222 §5).
    pub const fn exact_len(self) -> Option<usize> {
        if self.no_mate {
            return None;
        }
        match (self.lower, self.upper) {
            (Some(l), Some(u)) if l == u => Some(l),
            _ => None,
        }
    }

    /// Three-valued membership in `C(x) = { m in L(x) | d(x_m) < \infty }`:
    /// - `Yes`: finite upper bound `\overline{n} < \infty` proved.
    /// - `No`: unbounded disproof (`no_mate == true`) proved.
    /// - `Unknown`: neither proved within budget.
    pub const fn in_c_set(self) -> Verdict {
        if self.no_mate {
            Verdict::No
        } else if self.upper.is_some() {
            Verdict::Yes
        } else {
            Verdict::Unknown
        }
    }
}

/// Evaluate whether legal checking move `mv` at attacker state `board` belongs
/// to `C(x) = { m in L(x) | d(x_m) < \infty }` (including side solutions
/// strictly longer than the main line), returning certified §5 [`ProofBound`].
///
/// Soundness (#222 §5):
/// - `ProofBound::exact(1)` when `board.apply(mv)` is immediately mated.
/// - `ProofBound::proven_no_mate()` ONLY when some legal defence has zero
///   legal checks or an independently verified unbounded `DfpnResult::NoMate`.
/// - `ProofBound::exact(n)` / `ProofBound::upper_only(ub)` ONLY when EVERY
///   legal defence has an independently verified forced mate (`DfpnResult::Mate`).
/// - `ProofBound::unknown()` whenever any defence remains unresolved within
///   `per_evasion_budget` (bounded non-discovery is never treated as `NoMate`).
pub fn evaluate_unbounded_check_candidate(
    board: &Board,
    mv: Move,
    per_evasion_budget: u64,
) -> ProofBound {
    let mut ctl = Control::unlimited();
    evaluate_unbounded_check_candidate_controlled(board, mv, per_evasion_budget, &mut ctl, None)
}

/// Controlled form of [`evaluate_unbounded_check_candidate`], honouring a
/// shared [`Control`] (overall node budget, deadline, cancellation) and
/// stopping immediately once any evasion becomes `Unknown` so budget
/// exhaustion never keeps spawning fresh solvers for the remaining evasions.
pub fn evaluate_unbounded_check_candidate_controlled(
    board: &Board,
    mv: Move,
    per_evasion_budget: u64,
    ctl: &mut Control,
    stop_arc: Option<Arc<AtomicBool>>,
) -> ProofBound {
    if ctl.check_now().is_err() {
        return ProofBound::unknown();
    }
    let child = board.apply(mv);
    if is_mated(&child) {
        return ProofBound::exact(1);
    }
    let evasions = all_evasions(&child);
    if evasions.is_empty() {
        return ProofBound::exact(1);
    }

    let mut max_ub = 0usize;
    let mut all_exact = true;
    let mut need_solver: Vec<Board> = Vec::new();

    // Pass 1: zero-solver fast checks across all evasions.
    // Any escape to a checkless position immediately proves unbounded NoMate.
    for ev in evasions {
        let grandchild = child.apply(ev);
        let checks = checking_moves(&grandchild);
        if checks.is_empty() {
            return ProofBound::proven_no_mate();
        }
        if checks.iter().any(|&c| is_mated(&grandchild.apply(c))) {
            max_ub = max_ub.max(3);
            continue;
        }
        need_solver.push(grandchild);
    }

    // Pass 2: bounded df-pn solver pass with shared total budget and early
    // exit on Unknown.
    for grandchild in need_solver {
        if ctl.check_now().is_err() {
            return ProofBound::unknown();
        }
        let rem = ctl.remaining_budget().unwrap_or(per_evasion_budget);
        let eff_budget = per_evasion_budget.min(rem);
        if eff_budget == 0 {
            return ProofBound::unknown();
        }
        let mut solver = crate::dfpn::DfpnSolver::new(eff_budget);
        solver.set_tt_mb(4);
        solver.set_proof_only(true);
        solver.set_cancellation(stop_arc.clone(), ctl.deadline());
        match solver.solve(&grandchild) {
            crate::dfpn::DfpnResult::NoMate { visits, .. } => {
                // Charge executed nodes clamped to `eff_budget` (at least 1
                // since `eff_budget >= 1`), keeping `ctl.nodes_used() <= budget`.
                let executed = visits
                    .saturating_add(solver.est_nodes())
                    .min(eff_budget)
                    .max(1);
                ctl.charge_nodes(executed);
                // Independently verified unbounded disproof for this evasion.
                return ProofBound::proven_no_mate();
            }
            crate::dfpn::DfpnResult::Mate {
                visits, pv_minimal, ..
            } => {
                let executed = visits
                    .saturating_add(solver.est_nodes())
                    .min(eff_budget)
                    .max(1);
                ctl.charge_nodes(executed);
                if let Some(ub) = solver.last_proven_upper_bound() {
                    max_ub = max_ub.max(2 + ub);
                    if !pv_minimal {
                        all_exact = false;
                    }
                } else {
                    return ProofBound::unknown();
                }
            }
            crate::dfpn::DfpnResult::Unknown { visits, .. } => {
                // `TtSolver::search_node` increments `visits` before checking
                // `visits > visit_budget`, so a budget-exhausted probe reports
                // `visits == eff_budget + 1` (1 rejected over-budget probe).
                // Clamping to `eff_budget` charges executed nodes only and
                // guarantees `ctl.nodes_used() <= budget` strictly.
                let executed = visits
                    .saturating_add(solver.est_nodes())
                    .min(eff_budget)
                    .max(1);
                ctl.charge_nodes(executed);
                // Early exit on Unknown: do not keep spawning fresh solvers
                // for remaining evasions once this candidate is already undecided.
                return ProofBound::unknown();
            }
        }
    }

    if all_exact {
        ProofBound::exact(max_ub)
    } else {
        ProofBound::upper_only(max_ub)
    }
}
use crate::mudaai::{is_mate_modulo_controlled, verify_line_modulo_controlled};
use crate::solver::{SolveResult, Solver};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Three-valued outcome of a bounded mate query: the proposition
/// holds, it provably does not hold, or the search budget ran out
/// before either could be established.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    Yes,
    No,
    Unknown,
}

impl Verdict {
    /// The string used for this verdict in structured records
    /// (e.g. the REQ-008 analysis record's discrepancy entries).
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Yes => "yes",
            Verdict::No => "no",
            Verdict::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AltCheck {
    /// 1-based ply number of the line move being tested.
    pub ply: usize,
    /// How many alternative moves exist at that node.
    pub alternatives: usize,
    /// For a defender ply: alternatives proven to still mate in time
    /// (want: all). For an attacker ply: alternatives proven to also
    /// mate in time (want: 0).
    pub mating_alternatives: usize,
    /// Alternatives whose status could not be proven either way
    /// (node budget exhausted). Any unknown makes `ok` false.
    pub unknown_alternatives: usize,
    pub ok: bool,
}

/// Three-valued summary of a [`SakuiReport`]: whether the composed
/// line's completeness was proven, was refuted by a verified
/// counterexample, or could not be decided within budget. This is
/// the completeness summary of one verification; it is unrelated to
/// `derive::SakuiOutcome`, which reports whether a line could be
/// derived at all.
///
/// The derivation rules (Issue #55; `QUANTITY_LAYER_DISCIPLINE.md`
/// sec. 4) are: `Incomplete` requires an exhibited, verified
/// counterexample -- budget exhaustion never counts as one.
/// `Unknown` is not a negative verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SakuiOutcome {
    /// Every defence and every attacker alternative was decided
    /// under nominal (mudaai-exclusion) counting, and the composed
    /// line's claims all held.
    Complete,
    /// A verified counterexample exists: the line itself was refuted,
    /// a defence provably escapes mate within the nominal remaining
    /// length, or an attacker alternative provably also mates
    /// (余詰). For the alternative cases the counterexample is in
    /// [`SakuiReport::counterexample`].
    Incomplete,
    /// At least one alternative (or the line verification itself)
    /// could not be decided within budget, and no counterexample was
    /// verified either.
    Unknown,
}

/// A verified counterexample against a composed line: one
/// alternative move, at one ply, whose status was *proven* against
/// the line (never merely unexamined).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SakuiCounterexample {
    /// 1-based ply number of the line position at which the
    /// alternative occurs.
    pub ply: usize,
    /// The alternative move itself.
    pub mv: Move,
    /// True when the alternative is an attacker move that provably
    /// also mates within the nominal remaining length (余詰);
    /// false when it is a defence that provably does *not* mate
    /// within the nominal remaining length (an escape).
    pub attacker_alternative: bool,
    /// Nominal plies remaining at that ply; the bound within which
    /// the counterexample was proven.
    pub nominal_remaining: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SakuiReport {
    pub line_valid: bool,
    pub defences: Vec<AltCheck>,
    pub attackers: Vec<AltCheck>,
    /// Kept for compatibility: exactly `outcome == Complete`. A
    /// `false` here does not distinguish "refuted" from "undecided";
    /// read [`SakuiReport::outcome`] for that.
    pub holds: bool,
    /// Three-valued summary of the verification.
    pub outcome: SakuiOutcome,
    /// The first verified counterexample, when `outcome` is
    /// `Incomplete` because of an alternative. `None` when the line
    /// itself was refuted (then `line_valid` is false) and whenever
    /// the outcome is `Complete` or `Unknown`.
    pub counterexample: Option<SakuiCounterexample>,
    /// Cache reuse telemetry from the persistent nominal `Solver` shared across
    /// alternative checks in this verification pass.
    pub cache_stats: crate::solver::SolverCacheStats,
    /// Per-stage decision contribution telemetry from the Phase 2 decider cascade.
    pub cascade_stats: CascadeStats,
}

struct Ctx<'a> {
    nodes: u64,
    budget: u64,
    stop: Option<&'a AtomicBool>,
    deadline: Option<Instant>,
    aborted: bool,
    /// Only proven verdicts (`Yes` / `No`) are memoised; an `Unknown`
    /// is never stored, so a budget-starved subtree cannot poison a
    /// later query that has budget left.
    memo: HashMap<(u64, usize), Verdict>,
}

impl<'a> Ctx<'a> {
    fn new(budget: u64) -> Ctx<'static> {
        Ctx {
            nodes: 0,
            budget,
            stop: None,
            deadline: None,
            aborted: false,
            memo: HashMap::new(),
        }
    }

    fn new_controlled(
        budget: u64,
        stop: Option<&'a AtomicBool>,
        deadline: Option<Instant>,
    ) -> Ctx<'a> {
        Ctx {
            nodes: 0,
            budget,
            stop,
            deadline,
            aborted: false,
            memo: HashMap::new(),
        }
    }

    /// Charge one *executed* node against `self.budget`.
    ///
    /// Budget exhaustion is checked *before* incrementing `self.nodes` and
    /// latches `self.aborted = true`, so rejected over-budget probe attempts
    /// are never counted and `self.nodes <= self.budget` holds strictly.
    fn step(&mut self) -> bool {
        if self.aborted || self.nodes >= self.budget {
            self.aborted = true;
            return false;
        }
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes == 1 || self.nodes.is_multiple_of(64) {
            if let Some(s) = self.stop {
                if s.load(Ordering::Relaxed) {
                    self.aborted = true;
                    return false;
                }
            }
        }
        if self.nodes == 1 || self.nodes.is_multiple_of(256) {
            if let Some(d) = self.deadline {
                if Instant::now() >= d {
                    self.aborted = true;
                    return false;
                }
            }
        }
        true
    }

    /// Run `is_mate_modulo_controlled` under this context's remaining node
    /// budget, stop flag, and deadline, charging executed modulo nodes back
    /// into `self.nodes` so `self.nodes <= self.budget` holds strictly.
    fn check_mate_modulo(&mut self, board: &Board) -> Option<bool> {
        if self.aborted {
            return None;
        }
        let rem = self.budget.saturating_sub(self.nodes);
        if rem == 0 {
            self.aborted = true;
            return None;
        }
        let mut sub_ctl = Control::new(self.stop, self.deadline, Some(rem));
        let res = is_mate_modulo_controlled(board, &mut sub_ctl);
        let used = executed_nodes_from_step_control(&sub_ctl, Some(rem));
        self.nodes = self.nodes.saturating_add(used);
        if sub_ctl.stop_reason().is_some() {
            self.aborted = true;
        }
        res.ok()
    }
}

/// Attacker to move: is there a forced mate within `plies` plies,
/// counting the end modulo mudaai? `Yes` = proven mate, `No` =
/// proven no mate within `plies`, `Unknown` = budget exhausted.
fn attacker_mates(board: &Board, plies: usize, ctx: &mut Ctx) -> Verdict {
    if plies == 0 {
        return Verdict::No;
    }
    if !ctx.step() {
        return Verdict::Unknown;
    }
    let key = (board.key(), plies);
    if let Some(&v) = ctx.memo.get(&key) {
        return v;
    }
    let mut saw_unknown = false;
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        match defender_fails(&child, plies - 1, ctx) {
            Verdict::Yes => {
                ctx.memo.insert(key, Verdict::Yes);
                return Verdict::Yes;
            }
            Verdict::No => {}
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        return Verdict::Unknown;
    }
    ctx.memo.insert(key, Verdict::No);
    Verdict::No
}

/// Defender to move (in check): does every defence end in mate within
/// `plies` further plies (modulo mudaai at the end)? Same three-valued
/// contract as [`attacker_mates`].
fn defender_fails(board: &Board, plies: usize, ctx: &mut Ctx) -> Verdict {
    if is_mated(board) {
        return Verdict::Yes;
    }
    match ctx.check_mate_modulo(board) {
        Some(true) => return Verdict::Yes,
        Some(false) => {}
        // The modulo check itself ran out of budget/deadline: the position
        // may still be mate modulo mudaai (which the ply-counting
        // search below cannot be trusted to refute), so stay honest.
        None => return Verdict::Unknown,
    }
    if plies == 0 {
        return Verdict::No;
    }
    if !ctx.step() {
        return Verdict::Unknown;
    }
    let mut saw_unknown = false;
    for d in all_evasions(board) {
        let child = board.apply(d);
        match attacker_mates(&child, plies - 1, ctx) {
            Verdict::Yes => {}
            Verdict::No => return Verdict::No,
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        Verdict::Unknown
    } else {
        Verdict::Yes
    }
}

/// The decider's dedicated node budget: per alternative, the
/// caller's fast-prover budget times this multiplier, shared by
/// every decider leaf that alternative reaches (the allocation the
/// comparison document leaves to measurement). Sizing: at the
/// default fast budget of 2M this gives a 128M pool; the hardest
/// measured alternative -- an interposition defence at the root of
/// z010, whose collapsed branch is a defender-node refutation at
/// nominal depth 18 -- needs 64M nodes in total (52.5M for that
/// leaf alone), so the pool is twice the measured need, while the
/// fast budget itself is roughly 25x too small for such leaves.
/// Scaling with the caller's budget preserves the contract of
/// [`verify_sakui_with_budget`]: a budget of 0 starves the decider
/// exactly like the fast prover, so exhaustion stays `Unknown`,
/// never a verdict.
const DECIDER_BUDGET_MULTIPLIER: u64 = 64;

/// The decider of the two-stage contract: decide the predicate
/// "mate within `nominal_plies` nominal plies from `board`" by
/// delegating to the mudaai-exclusion search ([`Solver`]), whose
/// counting is nominal throughout. The policy is the exclusion
/// search's operational reading (OPERATIONAL_ANALOG), fixed in
/// `docs/research/muse/NOMINAL_FIX_COMPARISON.md`; the difference
/// from the definitional side (SEMANTICS.md sec. 4, S4/S5) is a
/// specification difference managed by that fixed policy, not a
/// unit mismatch. `board` is an attacker node when
/// `attacker_to_move` holds, and a defender node (in check)
/// otherwise. The search draws nodes from the alternative's shared
/// decider pool (`pool`); an empty pool is `Unknown`, never a
/// verdict.
/// Decider execution mode for REQ-008 Phase 2 comparative benchmarking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeciderMode {
    /// Persistent nominal `Solver` only (Phase 1 baseline).
    SolverOnly,
    /// Stage 1 (KH bounded strict mate) + Stage 3 (persistent nominal `Solver`).
    KhPlusSolver,
    /// Stage 2 (`ShRust` unbounded disproof & verified mate) + Stage 3.
    ShPlusSolver,
    /// Stage 2 (`Cooperative` unbounded disproof & verified mate) + Stage 3.
    CooperativePlusSolver,
    /// Full 3-stage cascade: KH -> `ShRust` -> persistent nominal `Solver`.
    #[default]
    ThreeStageCascade,
}

impl DeciderMode {
    pub fn as_str(self) -> &'static str {
        match self {
            DeciderMode::SolverOnly => "solver",
            DeciderMode::KhPlusSolver => "kh+solver",
            DeciderMode::ShPlusSolver => "sh+solver",
            DeciderMode::CooperativePlusSolver => "coop+solver",
            DeciderMode::ThreeStageCascade => "cascade",
        }
    }

    pub fn parse_mode(s: &str) -> Option<Self> {
        match s {
            "solver" => Some(DeciderMode::SolverOnly),
            "kh+solver" => Some(DeciderMode::KhPlusSolver),
            "sh+solver" => Some(DeciderMode::ShPlusSolver),
            "coop+solver" => Some(DeciderMode::CooperativePlusSolver),
            "cascade" => Some(DeciderMode::ThreeStageCascade),
            _ => None,
        }
    }

    fn uses_stage1(self) -> bool {
        matches!(
            self,
            DeciderMode::KhPlusSolver | DeciderMode::ThreeStageCascade
        )
    }

    fn stage2_engine(self) -> Option<crate::engine::EngineKind> {
        match self {
            DeciderMode::ShPlusSolver | DeciderMode::ThreeStageCascade => {
                Some(crate::engine::EngineKind::ShRust)
            }
            DeciderMode::CooperativePlusSolver => Some(crate::engine::EngineKind::Cooperative),
            DeciderMode::SolverOnly | DeciderMode::KhPlusSolver => None,
        }
    }
}

/// Configurable budget and resource policy for the Phase 2 3-stage decider cascade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeciderCascadeConfig {
    pub mode: DeciderMode,
    /// Percentage of the remaining alternative pool allocated to Stage 1 (KH).
    pub stage1_pct: u64,
    /// Hard visit cap per Stage 1 probe.
    pub stage1_max_nodes: u64,
    /// Cluster count for the reusable Stage 1 `BoundedTt` (power of two; 1<<13 ~= 3 MiB).
    pub stage1_tt_clusters: usize,
    /// Percentage of the remaining alternative pool allocated to Stage 2 (SH/Cooperative).
    pub stage2_pct: u64,
    /// Hard visit cap per Stage 2 probe.
    pub stage2_max_nodes: u64,
    /// TT size in MiB for Stage 2 (`ShRust` / `Cooperative`).
    pub stage2_tt_mb: usize,
    /// Minimum remaining nominal plies before engaging Stage 1 / Stage 2.
    pub min_plies_for_cascade: usize,
    /// Minimum remaining pool nodes before engaging Stage 1 / Stage 2.
    pub min_pool_for_cascade: u64,
}

impl Default for DeciderCascadeConfig {
    fn default() -> Self {
        Self {
            mode: DeciderMode::ThreeStageCascade,
            stage1_pct: 10,
            stage1_max_nodes: 100_000,
            stage1_tt_clusters: 1 << 13,
            stage2_pct: 25,
            stage2_max_nodes: 400_000,
            stage2_tt_mb: 16,
            min_plies_for_cascade: 5,
            min_pool_for_cascade: 8_000,
        }
    }
}

/// Per-stage decision contribution telemetry for the Phase 2 decider cascade.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CascadeStats {
    pub stage1_calls: u64,
    pub stage1_mate_hits: u64,
    pub stage1_disproven_fallthroughs: u64,
    pub stage1_nodes: u64,
    pub stage2_calls: u64,
    pub stage2_nomate_hits: u64,
    pub stage2_mate_hits: u64,
    pub stage2_fallthroughs: u64,
    pub stage2_nodes: u64,
    pub stage3_calls: u64,
    pub stage3_decided: u64,
    pub stage3_unknown: u64,
    pub stage3_nodes: u64,
}

impl CascadeStats {
    pub fn total_decided(&self) -> u64 {
        self.stage1_mate_hits
            + self.stage2_nomate_hits
            + self.stage2_mate_hits
            + self.stage3_decided
    }
}

struct DeciderCascade {
    cfg: DeciderCascadeConfig,
    stage1: Option<crate::shortest::BoundedStrictProver>,
    stage3: Solver,
    stats: CascadeStats,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
}

impl DeciderCascade {
    fn new(
        cfg: DeciderCascadeConfig,
        stop: Option<Arc<AtomicBool>>,
        deadline: Option<Instant>,
    ) -> Self {
        let stage1 = if cfg.mode.uses_stage1() {
            Some(crate::shortest::BoundedStrictProver::new(
                cfg.stage1_tt_clusters,
            ))
        } else {
            None
        };
        let mut stage3 = Solver::new(0);
        stage3.set_cancellation(stop.clone(), deadline);
        Self {
            cfg,
            stage1,
            stage3,
            stats: CascadeStats::default(),
            stop,
            deadline,
        }
    }

    fn is_cancelled(&self) -> bool {
        is_cancelled_raw(self.stop.as_deref(), self.deadline)
    }

    fn decide_mate_within_nominal(
        &mut self,
        board: &Board,
        nominal_plies: usize,
        attacker_to_move: bool,
        pool: &mut u64,
    ) -> Verdict {
        if *pool == 0 || self.is_cancelled() {
            return Verdict::Unknown;
        }

        // Stage 1: KH bounded strict mate prover (attacker-to-move only).
        // Predicate proved: StrictMate(board, nominal_plies) with verified ProofDag.
        // Soundness: StrictMate => NominalMate (Yes). Bounded strict disproof
        // (`DisprovenWithin`) is STRICTLY NEVER converted to nominal `No`.
        if attacker_to_move
            && nominal_plies >= self.cfg.min_plies_for_cascade
            && *pool >= self.cfg.min_pool_for_cascade
        {
            if let Some(ref mut prover) = self.stage1 {
                let s1_budget = (*pool * self.cfg.stage1_pct / 100)
                    .clamp(2_000, self.cfg.stage1_max_nodes)
                    .min(*pool);
                if s1_budget > 0 {
                    self.stats.stage1_calls += 1;
                    let mut ctl =
                        Control::new(self.stop.as_deref(), self.deadline, Some(s1_budget));
                    let (v, visits) =
                        prover.prove_within(board, board.turn, nominal_plies, &mut ctl);
                    let charged = visits.min(s1_budget);
                    *pool = pool.saturating_sub(charged);
                    self.stats.stage1_nodes += visits;
                    match v {
                        crate::shortest::StrictBoundedVerdict::Proven { strict_plies }
                            if strict_plies <= nominal_plies =>
                        {
                            self.stats.stage1_mate_hits += 1;
                            return Verdict::Yes;
                        }
                        crate::shortest::StrictBoundedVerdict::DisprovenWithin => {
                            // Soundness invariant: never convert bounded strict
                            // disproof into nominal disproof.
                            self.stats.stage1_disproven_fallthroughs += 1;
                        }
                        _ => {}
                    }
                }
            }
        }

        if *pool == 0 || self.is_cancelled() {
            return Verdict::Unknown;
        }

        // Stage 2: SH / Cooperative unbounded disproof & verified mate prover
        // (attacker-to-move only, `verify_independently = true`).
        // - Theorem 1: verified unbounded NoMate => NominalMate == No.
        // - Theorem 2: verified Mate with ProofDag `proven_bound <= nominal_plies` => Yes.
        // - Mate with `proven_bound > nominal_plies` or Unknown => fall through to Stage 3.
        if attacker_to_move
            && nominal_plies >= self.cfg.min_plies_for_cascade
            && *pool >= self.cfg.min_pool_for_cascade
        {
            if let Some(engine_kind) = self.cfg.mode.stage2_engine() {
                let timeout_ms = self.deadline.map(|d| {
                    d.saturating_duration_since(Instant::now())
                        .as_millis()
                        .min(u64::MAX as u128) as u64
                });
                if timeout_ms == Some(0) {
                    return Verdict::Unknown;
                }
                let s2_budget = (*pool * self.cfg.stage2_pct / 100)
                    .clamp(4_000, self.cfg.stage2_max_nodes)
                    .min(*pool);
                if s2_budget > 0 {
                    self.stats.stage2_calls += 1;
                    let ecfg = crate::engine::EngineConfig {
                        kind: engine_kind,
                        tt_mb: self.cfg.stage2_tt_mb,
                        visit_budget: s2_budget,
                        timeout_ms,
                        search_level: 0,
                        proof_only: false,
                        verify_independently: true,
                        stop: self.stop.clone(),
                    };
                    let res = crate::engine::solve_with_engine(board, &ecfg);
                    let charged = res.nodes.min(s2_budget);
                    *pool = pool.saturating_sub(charged);
                    self.stats.stage2_nodes += res.nodes;
                    match res.verdict {
                        crate::engine::EngineVerdict::NoMate if res.verified => {
                            self.stats.stage2_nomate_hits += 1;
                            return Verdict::No;
                        }
                        crate::engine::EngineVerdict::Mate
                            if res.verified
                                && res.proof_dag.is_some()
                                && res.proven_bound.is_some_and(|b| b <= nominal_plies) =>
                        {
                            self.stats.stage2_mate_hits += 1;
                            return Verdict::Yes;
                        }
                        _ => {
                            self.stats.stage2_fallthroughs += 1;
                        }
                    }
                }
            }
        }

        if *pool == 0 || self.is_cancelled() {
            return Verdict::Unknown;
        }

        // Stage 3: Persistent nominal `Solver` (exact nominal predicate).
        self.stats.stage3_calls += 1;
        let result = if attacker_to_move {
            self.stage3.solve_persistent(board, nominal_plies, *pool)
        } else {
            self.stage3
                .solve_defender_persistent(board, nominal_plies, *pool)
        };
        let (verdict, used) = match result {
            SolveResult::Mate { nodes, .. } => {
                self.stats.stage3_decided += 1;
                (Verdict::Yes, nodes)
            }
            SolveResult::NoMateWithinDepth { nodes } => {
                self.stats.stage3_decided += 1;
                (Verdict::No, nodes)
            }
            SolveResult::Unknown { nodes } => {
                self.stats.stage3_unknown += 1;
                (Verdict::Unknown, nodes)
            }
        };
        self.stats.stage3_nodes += used;
        *pool = pool.saturating_sub(used);
        verdict
    }
}

/// Decide one alternative defence `alt` at the defender node
/// `parent`, where `nominal_at_parent` is the nominal plies
/// remaining counted *from that node* (the chosen defence's
/// remaining plus the one ply the defence itself occupies).
///
/// Returns `(verdict, collapsed_as_futile)`: `collapsed_as_futile` is `true`
/// iff `alt` is a geometric interposition whose capture collapsed to 0 plies
/// under REQ-002 (leaving a defender node proven to mate within
/// `nominal_at_parent`).
fn decide_defence_alternative(
    cascade: &mut DeciderCascade,
    parent: &Board,
    alt: Move,
    nominal_at_parent: usize,
    pool: &mut u64,
) -> (Verdict, bool) {
    if *pool == 0 || cascade.is_cancelled() {
        return (Verdict::Unknown, false);
    }
    let child = parent.apply(alt);
    if !crate::mudaai::is_interposition(parent, alt) {
        return (
            cascade.decide_mate_within_nominal(&child, nominal_at_parent - 1, true, pool),
            false,
        );
    }
    let mut saw_unknown = false;
    for cap in checking_moves(&child) {
        if cap.from.is_none() || cap.to != alt.to {
            continue;
        }
        if *pool == 0 || cascade.is_cancelled() {
            return (Verdict::Unknown, false);
        }
        match cascade.decide_mate_within_nominal(&child.apply(cap), nominal_at_parent, false, pool)
        {
            Verdict::Yes => return (Verdict::Yes, true),
            Verdict::No => {}
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if nominal_at_parent >= 2 {
        for mv in checking_moves(&child) {
            if *pool == 0 || cascade.is_cancelled() {
                return (Verdict::Unknown, false);
            }
            match cascade.decide_mate_within_nominal(
                &child.apply(mv),
                nominal_at_parent - 2,
                false,
                pool,
            ) {
                Verdict::Yes => return (Verdict::Yes, false),
                Verdict::No => {}
                Verdict::Unknown => saw_unknown = true,
            }
        }
    }
    if saw_unknown {
        (Verdict::Unknown, false)
    } else {
        (Verdict::No, false)
    }
}

/// Decide the defender-node predicate "every defence mates within
/// `nominal_at_parent` nominal plies counted from `board`" (the
/// predicate an attacker alternative must *fail* for the composed
/// line to hold). One proven escape decides the node `No`; the node
/// is `Yes` only when every defence is proven to mate.
///
/// Every sub-probe inside this node (the initial `is_mate_modulo_controlled`
/// check, each evasion's fast-prover probe, and each decider call) draws from
/// and charges back into `pool`, keeping total work strictly bounded.
fn decide_defender_node(
    cascade: &mut DeciderCascade,
    board: &Board,
    nominal_at_parent: usize,
    fast_budget: u64,
    pool: &mut u64,
    fast_used: &mut u64,
) -> Verdict {
    if is_mated(board) {
        return Verdict::Yes;
    }
    if *pool == 0 || cascade.is_cancelled() {
        return Verdict::Unknown;
    }
    let mut mod_ctl = Control::new(cascade.stop.as_deref(), cascade.deadline, Some(*pool));
    let mod_res = is_mate_modulo_controlled(board, &mut mod_ctl);
    let mod_used = executed_nodes_from_step_control(&mod_ctl, Some(*pool));
    *pool = pool.saturating_sub(mod_used);
    *fast_used = fast_used.saturating_add(mod_used);
    match mod_res {
        Ok(true) => return Verdict::Yes,
        Ok(false) => {}
        Err(_) => return Verdict::Unknown,
    }
    if nominal_at_parent == 0 {
        return Verdict::No;
    }
    let mut saw_unknown = false;
    for d in all_evasions(board) {
        if *pool == 0 || cascade.is_cancelled() {
            saw_unknown = true;
            break;
        }
        let child = board.apply(d);
        let ev_fast = fast_budget.min(*pool);
        let fast_verdict = if ev_fast == 0 {
            Verdict::Unknown
        } else {
            let mut ctx = Ctx::new_controlled(ev_fast, cascade.stop.as_deref(), cascade.deadline);
            let v = attacker_mates(&child, nominal_at_parent - 1, &mut ctx);
            let used = ctx.nodes.min(*pool);
            *pool = pool.saturating_sub(used);
            *fast_used = fast_used.saturating_add(used);
            v
        };
        let decided = match fast_verdict {
            Verdict::Yes => Verdict::Yes,
            _ => decide_defence_alternative(cascade, board, d, nominal_at_parent, pool).0,
        };
        match decided {
            Verdict::Yes => {}
            Verdict::No => return Verdict::No,
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        Verdict::Unknown
    } else {
        Verdict::Yes
    }
}

pub fn verify_sakui(board: &Board, line: &[Move]) -> SakuiReport {
    verify_sakui_with_budget(board, line, 2_000_000)
}

/// Nominal (mudaai-filtered) plies remaining from ply `i`.
///
/// The alternative search must use the composed line's *nominal* length.
/// Using the raw input length lets a futile interposition add plies and
/// turns a longer non-unique line into a false tsumekawari (review P2).
/// Crate-visible so the counterfactual operations
/// (`crate::counterfactual`) measure an order change against the
/// same nominal remaining as the alternative checks here.
pub(crate) fn nominal_remaining(positions: &[Board], line: &[Move], i: usize) -> usize {
    let mut unlimited = None;
    nominal_remaining_controlled(positions, line, i, &mut unlimited, None, None)
        .0
        .unwrap_or_else(|_| {
            if i.is_multiple_of(2) {
                line[i..].len().saturating_sub(1)
            } else if i + 1 < line.len() {
                line[i + 1..].len()
            } else {
                0
            }
        })
}

fn nominal_remaining_controlled(
    positions: &[Board],
    line: &[Move],
    i: usize,
    remaining_total: &mut Option<u64>,
    stop: Option<&AtomicBool>,
    deadline: Option<Instant>,
) -> (Result<usize, crate::control::StopReason>, u64) {
    let mut ctl = Control::new(stop, deadline, *remaining_total);
    let res = if i.is_multiple_of(2) {
        crate::mudaai::filter_pv_controlled(&positions[i], &line[i..], &mut ctl)
            .map(|(filtered, _)| filtered.len().saturating_sub(1))
    } else if i + 1 < line.len() {
        crate::mudaai::filter_pv_controlled(&positions[i + 1], &line[i + 1..], &mut ctl)
            .map(|(filtered, _)| filtered.len())
    } else {
        ctl.check_now().map(|()| 0)
    };
    let used = executed_nodes_from_step_control(&ctl, *remaining_total);
    if let Some(rem) = remaining_total.as_mut() {
        *rem = rem.saturating_sub(used);
    }
    (res, used)
}

/// Budget for the alternative checks at one ply of a composed line
/// (REQ-008 stage 0-1). Budgets are node counts: deterministic and
/// reproducible across machines, unlike wall-clock limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlyBudget {
    /// Fast-prover node budget, per alternative, at this ply.
    pub fast_nodes: u64,
    /// The decider pool per alternative is
    /// `fast_nodes * decider_multiplier` (see
    /// [`DECIDER_BUDGET_MULTIPLIER`] for the default's sizing).
    pub decider_multiplier: u64,
}

impl PlyBudget {
    /// Nodes available to the decider for one alternative at a ply
    /// with this budget.
    pub fn decider_pool(&self) -> u64 {
        self.fast_nodes.saturating_mul(self.decider_multiplier)
    }
}

/// Per-ply budget plan for [`verify_sakui_budgeted`]: a default
/// budget plus optional overrides keyed by 1-based ply. This is the
/// execution path REQ-008 structural analysis uses: long lines can
/// give expensive plies a large budget and cheap plies a small one,
/// instead of one uniform budget for the whole line (the pilot
/// found the uniform, unbudgeted CLI path does not finish on
/// 19-ply lines).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AltBudgetPlan {
    pub default: PlyBudget,
    /// Overrides for individual plies (1-based). Later entries win
    /// if a ply appears twice.
    pub per_ply: Vec<(usize, PlyBudget)>,
    /// Phase 2 decider cascade configuration (defaults to `ThreeStageCascade`).
    pub cascade: DeciderCascadeConfig,
    /// Optional overall node budget shared across all plies and alternatives
    /// in one `verify_sakui_*` call. When `Some`, fast prover and decider
    /// pools are capped by the remaining total budget so the verification pass
    /// terminates deterministically within the caller's budget.
    pub total_node_budget: Option<u64>,
}

impl AltBudgetPlan {
    /// The plan equivalent to [`verify_sakui_with_budget`]: the same
    /// fast budget at every ply and the standard decider multiplier.
    pub fn uniform(fast_nodes: u64) -> AltBudgetPlan {
        AltBudgetPlan {
            default: PlyBudget {
                fast_nodes,
                decider_multiplier: DECIDER_BUDGET_MULTIPLIER,
            },
            per_ply: Vec::new(),
            cascade: DeciderCascadeConfig::default(),
            total_node_budget: None,
        }
    }

    /// Cap total nodes consumed across the entire verification pass.
    pub fn with_total_budget(mut self, total_nodes: u64) -> Self {
        self.total_node_budget = Some(total_nodes);
        self
    }

    /// The budget in force at 1-based ply `ply`.
    pub fn budget_for(&self, ply: usize) -> PlyBudget {
        let mut budget = self.default;
        for &(p, b) in &self.per_ply {
            if p == ply {
                budget = b;
            }
        }
        budget
    }
}

/// One recorded disagreement between the fast prover and the
/// decider at one alternative (REQ-008 stage 2-1). The fast
/// prover's `No` proves nothing about the nominal predicate (its
/// strict search cannot see an interposition pair collapsing);
/// when the decider overturns it, the decider's verdict is the
/// one the record adopts, and the disagreement itself is kept
/// here so downstream analysis can see where the fast prover
/// alone would have misled. Only the `fast == No` /
/// `decider == Yes` class is recorded: a fast `Unknown` is
/// budget exhaustion, not a judgement, and a fast `Yes` is a
/// proof, adopted without a decider query under the two-stage
/// contract, so neither can disagree observably.
/// Classification of why the fast strict prover (`No`) disagreed with the
/// nominal decider (`Yes`) on an alternative move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscrepancyKind {
    /// Expected semantic difference: the defender alternative is a futile
    /// interposition whose (interposition + capture) pair collapsed to 0 plies
    /// under REQ-002, which the strict fast prover cannot see.
    FutileInterpositionFold,
    /// Non-trivial overturn: the nominal decider proved mate within the
    /// nominal bound via interior mudaai folding or deeper nominal structure.
    NominalOverturn,
}

impl DiscrepancyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DiscrepancyKind::FutileInterpositionFold => "futile_interposition_fold",
            DiscrepancyKind::NominalOverturn => "nominal_overturn",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AltDiscrepancy {
    /// The alternative move the two stages disagreed on.
    pub mv: Move,
    /// The fast prover's verdict (`No` for every recorded entry).
    pub fast: Verdict,
    /// The decider's verdict, which the record adopts (`Yes` for
    /// every recorded entry).
    pub decider: Verdict,
    /// Semantic classification of the fast-vs-decider discrepancy.
    pub kind: DiscrepancyKind,
}

/// Recorded outcome of the alternative checks at one ply, with the
/// budget that was applied and the nodes actually consumed. A ply
/// with `unknown_alternatives > 0` is *undecided*: downstream
/// analysis (REQ-008) must record it as undecided and must not claim
/// move-level necessity for it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlyAltRecord {
    /// 1-based ply number.
    pub ply: usize,
    /// True for a defender ply, false for an attacker ply.
    pub defender: bool,
    /// How many alternative moves exist at that node.
    pub alternatives: usize,
    /// Defender ply: alternatives proven to still mate in time.
    /// Attacker ply: alternatives proven to also mate in time.
    pub mating_alternatives: usize,
    /// Alternatives whose status could not be proven either way.
    pub unknown_alternatives: usize,
    pub ok: bool,
    /// Fast-prover node budget applied per alternative at this ply.
    pub fast_budget: u64,
    /// Decider pool applied per alternative at this ply.
    pub decider_pool: u64,
    /// Fast-prover nodes consumed at this ply, summed over the
    /// alternatives (including the decider's internal fast probes
    /// at defender nodes).
    pub fast_nodes_used: u64,
    /// Decider (exclusion-search) nodes consumed at this ply,
    /// summed over the alternatives.
    pub decider_nodes_used: u64,
    /// Alternatives where the fast prover's judgement disagreed
    /// with the decider's and the decider's was adopted
    /// (REQ-008 stage 2-1; see [`AltDiscrepancy`]). Empty when
    /// the two stages agreed on every decided alternative.
    pub discrepancies: Vec<AltDiscrepancy>,
}

impl PlyAltRecord {
    /// True when every alternative at this ply was decided.
    pub fn decided(&self) -> bool {
        self.unknown_alternatives == 0
    }
}

/// Result of [`verify_sakui_budgeted`]: the same three-valued
/// summary as [`SakuiReport`], plus the per-ply budget records.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetedSakuiReport {
    pub line_valid: bool,
    pub outcome: SakuiOutcome,
    /// The first verified counterexample, when the outcome is
    /// `Incomplete` because of an alternative.
    pub counterexample: Option<SakuiCounterexample>,
    /// One record per ply of the line, in ply order. Empty when the
    /// line itself was refuted or could not be decided (then no
    /// per-ply checks were run).
    pub plies: Vec<PlyAltRecord>,
    /// 1-based plies whose alternatives were not all decided.
    /// Non-empty exactly when some ply record has
    /// `unknown_alternatives > 0`.
    pub undecided_plies: Vec<usize>,
    /// Cache reuse telemetry from the persistent nominal `Solver` shared across
    /// alternative checks in this verification pass.
    pub cache_stats: crate::solver::SolverCacheStats,
    /// Per-stage decision contribution telemetry from the Phase 2 decider cascade.
    pub cascade_stats: CascadeStats,
}

impl BudgetedSakuiReport {
    /// True only when the composed line's completeness was proven
    /// (exactly `outcome == Complete`).
    pub fn holds(&self) -> bool {
        self.outcome == SakuiOutcome::Complete
    }
}

/// [`verify_sakui`] with an explicit per-alternative node budget
/// for the fast prover (exposed so tests can exercise the
/// `Unknown` path without a position that needs millions of
/// nodes). The decider's budget is separate: each undecided
/// alternative gets a fresh shared decider pool of
/// `budget * DECIDER_BUDGET_MULTIPLIER` nodes for its exclusion
/// searches, so one alternative's exhaustion never propagates to
/// another alternative's verdict.
pub fn verify_sakui_with_budget(board: &Board, line: &[Move], budget: u64) -> SakuiReport {
    verify_sakui_impl(board, line, &AltBudgetPlan::uniform(budget), None, None).0
}

/// Controlled form of [`verify_sakui_with_budget`] accepting an explicit
/// [`AltBudgetPlan`] (including optional `total_node_budget`), stop flag,
/// and wall-clock deadline.
pub fn verify_sakui_controlled(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> SakuiReport {
    verify_sakui_impl(board, line, plan, stop, deadline).0
}

pub(crate) fn verify_sakui_controlled_with_usage(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (SakuiReport, VerifySakuiUsage) {
    let (report, _records, usage) = verify_sakui_impl(board, line, plan, stop, deadline);
    (report, usage)
}

/// [`verify_sakui`] with a per-ply budget plan and per-ply records
/// (REQ-008 stage 0-1). The verdicts are produced by the same
/// two-stage contract as [`verify_sakui_with_budget`]; the plan
/// only changes how the node budgets are distributed across plies,
/// and the records only observe the run (budget applied, nodes
/// consumed, decided / undecided per ply). A ply whose budget runs
/// out is recorded as undecided, never as a verdict.
pub fn verify_sakui_budgeted(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
) -> BudgetedSakuiReport {
    verify_sakui_budgeted_controlled(board, line, plan, None, None)
}

/// Per-substage node consumption observed during a Stage 5 (`verify_sakui`)
/// verification pass, including initial line verification and per-ply
/// nominal-remaining filtering in addition to fast-prover and decider calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VerifySakuiUsage {
    pub line_verify_nodes: u64,
    pub nominal_remaining_nodes: u64,
    pub fast_nodes: u64,
    pub decider_nodes: u64,
}

impl VerifySakuiUsage {
    pub fn total(&self) -> u64 {
        self.line_verify_nodes
            .saturating_add(self.nominal_remaining_nodes)
            .saturating_add(self.fast_nodes)
            .saturating_add(self.decider_nodes)
    }
}

/// Controlled form of [`verify_sakui_budgeted`] honouring `stop` and `deadline`.
pub fn verify_sakui_budgeted_controlled(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> BudgetedSakuiReport {
    verify_sakui_budgeted_controlled_with_usage(board, line, plan, stop, deadline).0
}

/// Controlled form of [`verify_sakui_budgeted`] that also returns the exact
/// per-substage node consumption accounted against `plan.total_node_budget`.
pub fn verify_sakui_budgeted_controlled_with_usage(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (BudgetedSakuiReport, VerifySakuiUsage) {
    let (report, plies, usage) = verify_sakui_impl(board, line, plan, stop, deadline);
    let undecided_plies = plies
        .iter()
        .filter(|r| !r.decided())
        .map(|r| r.ply)
        .collect();
    (
        BudgetedSakuiReport {
            line_valid: report.line_valid,
            outcome: report.outcome,
            counterexample: report.counterexample,
            plies,
            undecided_plies,
            cache_stats: report.cache_stats,
            cascade_stats: report.cascade_stats,
        },
        usage,
    )
}

fn verify_sakui_impl(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (SakuiReport, Vec<PlyAltRecord>, VerifySakuiUsage) {
    // The summary must distinguish a refuted line from a line whose
    // verification merely ran out of budget, so use the controlled
    // form of the line check: `Ok(false)` is a refutation, `Err` is
    // exhaustion. (The bool form flattens both to `false`, and
    // `Incomplete` may only be claimed for a refutation.)
    // Honour `plan.total_node_budget` strictly (including `Some(0)`) without
    // inflating small budgets above the caller's cap, and charge the
    // verification cost against the shared remaining budget.
    let mut usage = VerifySakuiUsage::default();
    let mut ctl = Control::new(stop.as_deref(), deadline, plan.total_node_budget);
    let line_check = verify_line_modulo_controlled(board, line, board.turn, &mut ctl);
    usage.line_verify_nodes = executed_nodes_from_step_control(&ctl, plan.total_node_budget);
    match line_check {
        Ok(true) => {}
        Ok(false) => {
            // The line itself is refuted (an illegal move, the wrong
            // side to move at the end, or verified not to mate):
            // that is a verified counterexample against the line as
            // claimed. Building the position list anyway would
            // `apply` illegal moves and panic on input such as a
            // move from an empty square (review round 2, P1-2).
            return (
                SakuiReport {
                    line_valid: false,
                    defences: Vec::new(),
                    attackers: Vec::new(),
                    holds: false,
                    outcome: SakuiOutcome::Incomplete,
                    counterexample: None,
                    cache_stats: crate::solver::SolverCacheStats::default(),
                    cascade_stats: CascadeStats::default(),
                },
                Vec::new(),
                usage,
            );
        }
        Err(_) => {
            return (
                SakuiReport {
                    line_valid: false,
                    defences: Vec::new(),
                    attackers: Vec::new(),
                    holds: false,
                    outcome: SakuiOutcome::Unknown,
                    counterexample: None,
                    cache_stats: crate::solver::SolverCacheStats::default(),
                    cascade_stats: CascadeStats::default(),
                },
                Vec::new(),
                usage,
            );
        }
    }
    let line_valid = true;
    let mut remaining_total = plan
        .total_node_budget
        .map(|b| b.saturating_sub(usage.line_verify_nodes));
    let mut cascade = DeciderCascade::new(plan.cascade, stop.clone(), deadline);
    let mut positions: Vec<Board> = vec![board.clone()];
    for mv in line {
        let next = positions.last().unwrap().apply(*mv);
        positions.push(next);
    }
    let mut defences = Vec::new();
    let mut attackers = Vec::new();
    let mut records: Vec<PlyAltRecord> = Vec::new();
    let mut counterexample: Option<SakuiCounterexample> = None;
    let mut nominal_exhausted = false;
    for i in 0..line.len() {
        let pos = &positions[i];
        let (remaining_res, nom_used) = nominal_remaining_controlled(
            &positions,
            line,
            i,
            &mut remaining_total,
            stop.as_deref(),
            deadline,
        );
        usage.nominal_remaining_nodes = usage.nominal_remaining_nodes.saturating_add(nom_used);
        let ply_budget = plan.budget_for(i + 1);
        let budget = ply_budget.fast_nodes;
        if i % 2 == 1 {
            let alts: Vec<Move> = all_evasions(pos)
                .into_iter()
                .filter(|m| *m != line[i])
                .collect();
            let total = alts.len();
            let mut mating = 0;
            let mut unknown = 0;
            let mut fast_used = 0u64;
            let mut decider_used = 0u64;
            let mut discrepancies: Vec<AltDiscrepancy> = Vec::new();
            let Ok(remaining_after) = remaining_res else {
                nominal_exhausted = true;
                unknown = total;
                let ok = false;
                defences.push(AltCheck {
                    ply: i + 1,
                    alternatives: total,
                    mating_alternatives: mating,
                    unknown_alternatives: unknown,
                    ok,
                });
                records.push(PlyAltRecord {
                    ply: i + 1,
                    defender: true,
                    alternatives: total,
                    mating_alternatives: mating,
                    unknown_alternatives: unknown,
                    ok,
                    fast_budget: budget,
                    decider_pool: ply_budget.decider_pool(),
                    fast_nodes_used: fast_used,
                    decider_nodes_used: decider_used,
                    discrepancies,
                });
                continue;
            };
            for alt in &alts {
                let child = pos.apply(*alt);
                let eff_fast = remaining_total.map_or(budget, |rem| budget.min(rem));
                // Fast prover first; its `Yes` is a proof. Its `No`
                // and `Unknown` prove nothing about the nominal
                // predicate (P0-3), so the decider decides those.
                // The decider is queried at this defender node with
                // the nominal remaining counted from the node
                // (remaining_after + 1): for an interposition
                // alternative the pair collapse is a property of
                // the edge from here, invisible from the child.
                let fast_verdict = if eff_fast == 0 || cascade.is_cancelled() {
                    Verdict::Unknown
                } else {
                    let mut ctx = Ctx::new_controlled(eff_fast, stop.as_deref(), deadline);
                    let v = attacker_mates(&child, remaining_after, &mut ctx);
                    fast_used += ctx.nodes;
                    if let Some(rem) = remaining_total.as_mut() {
                        *rem = rem.saturating_sub(ctx.nodes);
                    }
                    v
                };
                let decided = match fast_verdict {
                    Verdict::Yes => Verdict::Yes,
                    _ => {
                        let pool_cap = remaining_total.map_or(ply_budget.decider_pool(), |rem| {
                            ply_budget.decider_pool().min(rem)
                        });
                        if pool_cap == 0 || cascade.is_cancelled() {
                            Verdict::Unknown
                        } else {
                            let mut pool = pool_cap;
                            let (v, collapsed_as_futile) = decide_defence_alternative(
                                &mut cascade,
                                pos,
                                *alt,
                                remaining_after + 1,
                                &mut pool,
                            );
                            let used = pool_cap.saturating_sub(pool);
                            decider_used += used;
                            if let Some(rem) = remaining_total.as_mut() {
                                *rem = rem.saturating_sub(used);
                            }
                            // The pilot's discrepancy class: the fast
                            // prover said this defence escapes, the
                            // decider proved it still mates. The
                            // decider's verdict is adopted; the
                            // disagreement is recorded (stage 2-1).
                            if fast_verdict == Verdict::No && v == Verdict::Yes {
                                let kind = if collapsed_as_futile {
                                    DiscrepancyKind::FutileInterpositionFold
                                } else {
                                    DiscrepancyKind::NominalOverturn
                                };
                                discrepancies.push(AltDiscrepancy {
                                    mv: *alt,
                                    fast: fast_verdict,
                                    decider: v,
                                    kind,
                                });
                            }
                            v
                        }
                    }
                };
                match decided {
                    Verdict::Yes => mating += 1,
                    Verdict::No => {
                        // Proven escape: a verified counterexample.
                        if counterexample.is_none() {
                            counterexample = Some(SakuiCounterexample {
                                ply: i + 1,
                                mv: *alt,
                                attacker_alternative: false,
                                nominal_remaining: remaining_after,
                            });
                        }
                    }
                    Verdict::Unknown => unknown += 1,
                }
            }
            usage.fast_nodes = usage.fast_nodes.saturating_add(fast_used);
            usage.decider_nodes = usage.decider_nodes.saturating_add(decider_used);
            let ok = unknown == 0 && mating == total;
            defences.push(AltCheck {
                ply: i + 1,
                alternatives: total,
                mating_alternatives: mating,
                unknown_alternatives: unknown,
                ok,
            });
            records.push(PlyAltRecord {
                ply: i + 1,
                defender: true,
                alternatives: total,
                mating_alternatives: mating,
                unknown_alternatives: unknown,
                ok,
                fast_budget: budget,
                decider_pool: ply_budget.decider_pool(),
                fast_nodes_used: fast_used,
                decider_nodes_used: decider_used,
                discrepancies,
            });
        } else {
            let checks = checking_moves(pos);
            let alts: Vec<Move> = checks
                .iter()
                .copied()
                .filter(|m| !same_solution_r0_among_checks(pos, &checks, line[i], *m))
                .collect();
            let total = alts.len();
            let mut mating = 0;
            let mut unknown = 0;
            let mut fast_used = 0u64;
            let mut decider_used = 0u64;
            let mut discrepancies: Vec<AltDiscrepancy> = Vec::new();
            let Ok(remaining_after) = remaining_res else {
                nominal_exhausted = true;
                unknown = total;
                let ok = false;
                attackers.push(AltCheck {
                    ply: i + 1,
                    alternatives: total,
                    mating_alternatives: mating,
                    unknown_alternatives: unknown,
                    ok,
                });
                records.push(PlyAltRecord {
                    ply: i + 1,
                    defender: false,
                    alternatives: total,
                    mating_alternatives: mating,
                    unknown_alternatives: unknown,
                    ok,
                    fast_budget: budget,
                    decider_pool: ply_budget.decider_pool(),
                    fast_nodes_used: fast_used,
                    decider_nodes_used: decider_used,
                    discrepancies,
                });
                continue;
            };
            for alt in &alts {
                let child = pos.apply(*alt);
                let eff_fast = remaining_total.map_or(budget, |rem| budget.min(rem));
                let fast_verdict = if eff_fast == 0 || cascade.is_cancelled() {
                    Verdict::Unknown
                } else {
                    let mut ctx = Ctx::new_controlled(eff_fast, stop.as_deref(), deadline);
                    let v = defender_fails(&child, remaining_after, &mut ctx);
                    fast_used += ctx.nodes;
                    if let Some(rem) = remaining_total.as_mut() {
                        *rem = rem.saturating_sub(ctx.nodes);
                    }
                    v
                };
                let decided = match fast_verdict {
                    Verdict::Yes => Verdict::Yes,
                    _ => {
                        let pool_cap = remaining_total.map_or(ply_budget.decider_pool(), |rem| {
                            ply_budget.decider_pool().min(rem)
                        });
                        if pool_cap == 0 || cascade.is_cancelled() {
                            Verdict::Unknown
                        } else {
                            let mut pool = pool_cap;
                            let mut probe_fast_used = 0u64;
                            let v = decide_defender_node(
                                &mut cascade,
                                &child,
                                remaining_after,
                                budget,
                                &mut pool,
                                &mut probe_fast_used,
                            );
                            let total_used = pool_cap.saturating_sub(pool);
                            fast_used += probe_fast_used;
                            decider_used += total_used.saturating_sub(probe_fast_used);
                            if let Some(rem) = remaining_total.as_mut() {
                                *rem = rem.saturating_sub(total_used);
                            }
                            // Same discrepancy class as at defender
                            // plies: the fast prover said this check
                            // does not mate in time, the decider proved
                            // it does (a mating alternative the fast
                            // prover alone would have missed).
                            if fast_verdict == Verdict::No && v == Verdict::Yes {
                                discrepancies.push(AltDiscrepancy {
                                    mv: *alt,
                                    fast: fast_verdict,
                                    decider: v,
                                    kind: DiscrepancyKind::NominalOverturn,
                                });
                            }
                            v
                        }
                    }
                };
                match decided {
                    Verdict::Yes => {
                        mating += 1;
                        // A proven mating alternative is a verified
                        // counterexample (余詰).
                        if counterexample.is_none() {
                            counterexample = Some(SakuiCounterexample {
                                ply: i + 1,
                                mv: *alt,
                                attacker_alternative: true,
                                nominal_remaining: remaining_after,
                            });
                        }
                    }
                    Verdict::No => {}
                    Verdict::Unknown => unknown += 1,
                }
            }
            usage.fast_nodes = usage.fast_nodes.saturating_add(fast_used);
            usage.decider_nodes = usage.decider_nodes.saturating_add(decider_used);
            let ok = unknown == 0 && mating == 0;
            attackers.push(AltCheck {
                ply: i + 1,
                alternatives: total,
                mating_alternatives: mating,
                unknown_alternatives: unknown,
                ok,
            });
            records.push(PlyAltRecord {
                ply: i + 1,
                defender: false,
                alternatives: total,
                mating_alternatives: mating,
                unknown_alternatives: unknown,
                ok,
                fast_budget: budget,
                decider_pool: ply_budget.decider_pool(),
                fast_nodes_used: fast_used,
                decider_nodes_used: decider_used,
                discrepancies,
            });
        }
    }
    let any_unknown = defences
        .iter()
        .chain(attackers.iter())
        .any(|c| c.unknown_alternatives > 0);
    let outcome = if counterexample.is_some() {
        // A verified counterexample outranks undecided alternatives.
        SakuiOutcome::Incomplete
    } else if any_unknown || nominal_exhausted {
        SakuiOutcome::Unknown
    } else if defences.iter().all(|d| d.ok) && attackers.iter().all(|a| a.ok) {
        SakuiOutcome::Complete
    } else {
        // Unreachable by construction: a not-ok check with no
        // unknowns means some alternative was decided against the
        // line, which is recorded as a counterexample above. Stay
        // honest rather than claiming a refutation we cannot
        // exhibit.
        SakuiOutcome::Unknown
    };
    let holds = outcome == SakuiOutcome::Complete;
    (
        SakuiReport {
            line_valid,
            defences,
            attackers,
            holds,
            outcome,
            counterexample,
            cache_stats: cascade.stage3.cache_stats(),
            cascade_stats: cascade.stats,
        },
        records,
        usage,
    )
}

/// One root attacker move and the bounded verdict for the position after it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootCandidate {
    pub mv: Move,
    pub verdict: Verdict,
}

/// Root-level sakui derivation: every legal checking first move, with the
/// bounded verdict for its resulting position.
#[derive(Debug, Clone, PartialEq)]
pub struct RootDerivation {
    pub candidates: Vec<RootCandidate>,
    pub mates: Vec<Move>,
    pub unknown: Vec<Move>,
}

impl RootDerivation {
    /// True only when exactly one first move is proven to mate and no
    /// alternative is unknown. Ambiguity is reported, never guessed away.
    pub fn is_unique(&self) -> bool {
        self.mates.len() == 1 && self.unknown.is_empty()
    }
}

/// Enumerate every legal checking first move of `board` and decide whether
/// it forces mate within `max_plies`, using a fresh `budget` per candidate.
///
/// This is the first slice of MISSION goal 3: it can say "the first move is
/// uniquely determined" or list the alternatives (and any unknown ones)
/// without consulting the composer's solution.
pub fn enumerate_root_mating_moves(
    board: &Board,
    max_plies: usize,
    budget: u64,
) -> Vec<RootCandidate> {
    if max_plies == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        let mut ctx = Ctx::new(budget);
        let verdict = defender_fails(&child, max_plies - 1, &mut ctx);
        out.push(RootCandidate { mv, verdict });
    }
    out
}

/// [`enumerate_root_mating_moves`] plus the proven-mate and unknown subsets.
pub fn derive_root_mating_moves(board: &Board, max_plies: usize, budget: u64) -> RootDerivation {
    let candidates = enumerate_root_mating_moves(board, max_plies, budget);
    let mates = candidates
        .iter()
        .filter(|c| c.verdict == Verdict::Yes)
        .map(|c| c.mv)
        .collect();
    let unknown = candidates
        .iter()
        .filter(|c| c.verdict == Verdict::Unknown)
        .map(|c| c.mv)
        .collect();
    RootDerivation {
        candidates,
        mates,
        unknown,
    }
}
/// One alternative move at a line position and its bounded verdict.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlternativeVerdict {
    pub mv: Move,
    pub verdict: Verdict,
    /// Further plies until mate when `verdict == Yes` (the alternative move
    /// itself is not counted). `None` for No/Unknown and for an unbounded Yes.
    pub mate_in: Option<usize>,
}

/// Per-ply explanation of a composed line: the chosen move and the bounded
/// verdict of every alternative (other checks for the attacker, other legal
/// defences for the defender).
#[derive(Debug, Clone, PartialEq)]
pub struct PlyAnalysis {
    pub ply: usize,
    pub attacker: bool,
    pub chosen: Move,
    /// Further plies until mate after the chosen move (not counting it).
    pub chosen_mate_in: Option<usize>,
    pub alternatives: Vec<AlternativeVerdict>,
}

/// Goal 3/4/5: explain why the alternatives fail (or that they do not).
#[derive(Debug, Clone, PartialEq)]
pub struct LineAnalysis {
    pub line_valid: bool,
    pub plies: Vec<PlyAnalysis>,
}

/// Analyze every ply of `line` with the nominal (mudaai-filtered) remaining
/// length. `Yes` alternatives are mate/escape alternatives, so a `Yes` at an
/// attacker ply is evidence of non-uniqueness (余詰); `No` is the reason the
/// alternative is rejected. Unknown stays unknown.
///
/// **Fast prover only (REQ-008 stage 2-1 rule).** This analysis
/// runs the fast prover (`attacker_mates` / `defender_fails`)
/// without the decider stage, so its `No` is *not* an authoritative
/// judgement about the nominal predicate: at a defender ply whose
/// alternative is an interposition, the strict search cannot see
/// the pair collapse and reports `No` for defences the decider
/// proves still mate (the REQ-008 pilot found five such cases on
/// one work). Treat this function's verdicts as candidate
/// suggestions; the authoritative alternative judgement is the
/// decider's, in [`verify_sakui`] / [`verify_sakui_budgeted`],
/// whose per-ply records also keep the disagreements
/// ([`AltDiscrepancy`]). Structured analysis records (REQ-008)
/// must never rest a claim on this function's `No`.
fn is_cancelled_raw(stop: Option<&AtomicBool>, deadline: Option<Instant>) -> bool {
    if let Some(s) = stop {
        if s.load(Ordering::Relaxed) {
            return true;
        }
    }
    if let Some(d) = deadline {
        if Instant::now() >= d {
            return true;
        }
    }
    false
}

/// Per-substage node consumption observed during a Stage 6 (`analyze_line`)
/// pass, including initial line verification, per-ply nominal-remaining
/// filtering, and all shortest-mate / alternative queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineAnalysisUsage {
    pub line_verify_nodes: u64,
    pub nominal_remaining_nodes: u64,
    pub query_nodes: u64,
}

impl LineAnalysisUsage {
    pub fn total(&self) -> u64 {
        self.line_verify_nodes
            .saturating_add(self.nominal_remaining_nodes)
            .saturating_add(self.query_nodes)
    }
}

fn min_mate_after_attacker_controlled(
    board: &Board,
    max_plies: usize,
    per_query_budget: u64,
    remaining_total: &mut Option<u64>,
    query_nodes: &mut u64,
    stop: Option<&AtomicBool>,
    deadline: Option<Instant>,
) -> Option<usize> {
    for k in 0..=max_plies {
        if is_cancelled_raw(stop, deadline) {
            return None;
        }
        let eff = remaining_total.map_or(per_query_budget, |r| per_query_budget.min(r));
        if eff == 0 {
            return None;
        }
        let mut ctx = Ctx::new_controlled(eff, stop, deadline);
        let verdict = defender_fails(board, k, &mut ctx);
        *query_nodes = query_nodes.saturating_add(ctx.nodes);
        if let Some(rem) = remaining_total.as_mut() {
            *rem = rem.saturating_sub(ctx.nodes);
        }
        match verdict {
            Verdict::Yes => return Some(k),
            Verdict::No => {}
            // If a smaller depth `k` is undecided (`Unknown`), a mate found at
            // a larger depth cannot be certified as the minimum mate length.
            Verdict::Unknown => return None,
        }
        if ctx.aborted || remaining_total.is_some_and(|r| r == 0) {
            return None;
        }
    }
    None
}

fn min_mate_after_defender_controlled(
    board: &Board,
    max_plies: usize,
    per_query_budget: u64,
    remaining_total: &mut Option<u64>,
    query_nodes: &mut u64,
    stop: Option<&AtomicBool>,
    deadline: Option<Instant>,
) -> Option<usize> {
    for k in 1..=max_plies {
        if is_cancelled_raw(stop, deadline) {
            return None;
        }
        let eff = remaining_total.map_or(per_query_budget, |r| per_query_budget.min(r));
        if eff == 0 {
            return None;
        }
        let mut ctx = Ctx::new_controlled(eff, stop, deadline);
        let verdict = attacker_mates(board, k, &mut ctx);
        *query_nodes = query_nodes.saturating_add(ctx.nodes);
        if let Some(rem) = remaining_total.as_mut() {
            *rem = rem.saturating_sub(ctx.nodes);
        }
        match verdict {
            Verdict::Yes => return Some(k),
            Verdict::No => {}
            // If a smaller depth `k` is undecided (`Unknown`), a mate found at
            // a larger depth cannot be certified as the minimum mate length.
            Verdict::Unknown => return None,
        }
        if ctx.aborted || remaining_total.is_some_and(|r| r == 0) {
            return None;
        }
    }
    None
}

pub fn analyze_line(board: &Board, line: &[Move], budget: u64) -> LineAnalysis {
    analyze_line_controlled(board, line, budget, None, None, None)
}

/// Controlled form of [`analyze_line`] that shares an optional total node
/// budget (`total_budget`), stop flag, and deadline across the initial line
/// check, all nominal-remaining computations, all chosen-continuation length
/// probes, and every alternative query. Budget or deadline exhaustion leaves
/// remaining queries as `Verdict::Unknown` / `chosen_mate_in: None`, never
/// fabricating a verdict.
pub fn analyze_line_controlled(
    board: &Board,
    line: &[Move],
    per_query_budget: u64,
    total_budget: Option<u64>,
    stop: Option<&AtomicBool>,
    deadline: Option<Instant>,
) -> LineAnalysis {
    analyze_line_controlled_with_usage(board, line, per_query_budget, total_budget, stop, deadline)
        .0
}

/// Controlled form of [`analyze_line`] that also returns the exact
/// per-substage node consumption accounted against `total_budget`.
pub fn analyze_line_controlled_with_usage(
    board: &Board,
    line: &[Move],
    per_query_budget: u64,
    total_budget: Option<u64>,
    stop: Option<&AtomicBool>,
    deadline: Option<Instant>,
) -> (LineAnalysis, LineAnalysisUsage) {
    let mut usage = LineAnalysisUsage::default();
    if line.is_empty() {
        return (
            LineAnalysis {
                line_valid: false,
                plies: Vec::new(),
            },
            usage,
        );
    }
    // Honour `total_budget` strictly (including `Some(0)`) without inflating
    // small budgets above the caller's cap, and charge line verification
    // against the shared remaining budget.
    let mut line_ctl = Control::new(stop, deadline, total_budget);
    let line_ok = matches!(
        verify_line_modulo_controlled(board, line, board.turn, &mut line_ctl),
        Ok(true)
    );
    usage.line_verify_nodes = executed_nodes_from_step_control(&line_ctl, total_budget);
    if !line_ok {
        return (
            LineAnalysis {
                line_valid: false,
                plies: Vec::new(),
            },
            usage,
        );
    }
    let mut remaining_total = total_budget.map(|b| b.saturating_sub(usage.line_verify_nodes));
    let mut positions = vec![board.clone()];
    for mv in line {
        let next = positions.last().expect("root board").apply(*mv);
        positions.push(next);
    }
    let mut plies = Vec::with_capacity(line.len());
    for i in 0..line.len() {
        let pos = &positions[i];
        let attacker = i.is_multiple_of(2);
        let (remaining_res, nom_used) =
            nominal_remaining_controlled(&positions, line, i, &mut remaining_total, stop, deadline);
        usage.nominal_remaining_nodes = usage.nominal_remaining_nodes.saturating_add(nom_used);
        let Ok(remaining) = remaining_res else {
            let alternatives = if attacker {
                let checks = checking_moves(pos);
                checks
                    .iter()
                    .copied()
                    .filter(|&mv| !same_solution_r0_among_checks(pos, &checks, line[i], mv))
                    .map(|mv| AlternativeVerdict {
                        mv,
                        verdict: Verdict::Unknown,
                        mate_in: None,
                    })
                    .collect()
            } else {
                all_evasions(pos)
                    .into_iter()
                    .filter(|&mv| mv != line[i])
                    .map(|mv| AlternativeVerdict {
                        mv,
                        verdict: Verdict::Unknown,
                        mate_in: None,
                    })
                    .collect()
            };
            plies.push(PlyAnalysis {
                ply: i + 1,
                attacker,
                chosen: line[i],
                chosen_mate_in: None,
                alternatives,
            });
            continue;
        };
        let chosen_child = pos.apply(line[i]);
        let chosen_mate_in = if attacker {
            min_mate_after_attacker_controlled(
                &chosen_child,
                remaining,
                per_query_budget,
                &mut remaining_total,
                &mut usage.query_nodes,
                stop,
                deadline,
            )
        } else {
            min_mate_after_defender_controlled(
                &chosen_child,
                remaining,
                per_query_budget,
                &mut remaining_total,
                &mut usage.query_nodes,
                stop,
                deadline,
            )
        };
        let mut alternatives = Vec::new();
        if attacker {
            let checks = checking_moves(pos);
            for &mv in &checks {
                if same_solution_r0_among_checks(pos, &checks, line[i], mv) {
                    continue;
                }
                let child = pos.apply(mv);
                let eff = remaining_total.map_or(per_query_budget, |r| per_query_budget.min(r));
                let verdict = if eff == 0 || is_cancelled_raw(stop, deadline) {
                    Verdict::Unknown
                } else {
                    let mut ctx = Ctx::new_controlled(eff, stop, deadline);
                    let v = defender_fails(&child, remaining, &mut ctx);
                    usage.query_nodes = usage.query_nodes.saturating_add(ctx.nodes);
                    if let Some(rem) = remaining_total.as_mut() {
                        *rem = rem.saturating_sub(ctx.nodes);
                    }
                    v
                };
                let mate_in = if verdict == Verdict::Yes {
                    min_mate_after_attacker_controlled(
                        &child,
                        remaining,
                        per_query_budget,
                        &mut remaining_total,
                        &mut usage.query_nodes,
                        stop,
                        deadline,
                    )
                } else {
                    None
                };
                alternatives.push(AlternativeVerdict {
                    mv,
                    verdict,
                    mate_in,
                });
            }
        } else {
            for mv in all_evasions(pos) {
                if mv == line[i] {
                    continue;
                }
                let child = pos.apply(mv);
                let eff = remaining_total.map_or(per_query_budget, |r| per_query_budget.min(r));
                let verdict = if eff == 0 || is_cancelled_raw(stop, deadline) {
                    Verdict::Unknown
                } else {
                    let mut ctx = Ctx::new_controlled(eff, stop, deadline);
                    let v = attacker_mates(&child, remaining, &mut ctx);
                    usage.query_nodes = usage.query_nodes.saturating_add(ctx.nodes);
                    if let Some(rem) = remaining_total.as_mut() {
                        *rem = rem.saturating_sub(ctx.nodes);
                    }
                    v
                };
                let mate_in = if verdict == Verdict::Yes {
                    min_mate_after_defender_controlled(
                        &child,
                        remaining,
                        per_query_budget,
                        &mut remaining_total,
                        &mut usage.query_nodes,
                        stop,
                        deadline,
                    )
                } else {
                    None
                };
                alternatives.push(AlternativeVerdict {
                    mv,
                    verdict,
                    mate_in,
                });
            }
        }
        plies.push(PlyAnalysis {
            ply: i + 1,
            attacker,
            chosen: line[i],
            chosen_mate_in,
            alternatives,
        });
    }
    (
        LineAnalysis {
            line_valid: true,
            plies,
        },
        usage,
    )
}

/// Equal-length defender variations: alternative defences whose continuation
/// mate length equals the chosen defence's continuation. `(ply, move)`.
///
/// This lists only *proven* equal-length variations. An empty list does
/// **not** by itself prove defender uniqueness: a defender ply whose
/// chosen continuation length is `None` was never measured, so no
/// comparison was possible there. Use [`defender_uniqueness`] for the
/// three-valued classification.
pub fn equal_length_variations(analysis: &LineAnalysis) -> Vec<(usize, Move)> {
    let mut out = Vec::new();
    for p in &analysis.plies {
        if p.attacker {
            continue;
        }
        let Some(chosen_len) = p.chosen_mate_in else {
            continue;
        };
        for a in &p.alternatives {
            if a.verdict == Verdict::Yes && a.mate_in == Some(chosen_len) {
                out.push((p.ply, a.mv));
            }
        }
    }
    out
}

#[cfg(test)]
mod evasion_equivalence_tests {
    use super::*;
    use crate::movegen::legal_moves;
    use std::collections::HashSet;

    #[test]
    fn all_evasions_matches_legal_moves_across_check_types() {
        let positions = [
            // Single check with drop and board interpositions
            "4k4/9/9/9/9/9/4R4/9/4K4 w 2p2g 1",
            // Double check (king must move, no interpositions)
            "4k4/9/3B5/9/9/9/4R4/9/4K4 w g 1",
            // Pinned defender piece near king (5b gold pinned by 5e rook, while 3c bishop checks 5a)
            "4k4/4g4/6B2/9/4R4/9/9/9/4K4 w - 1",
            // Check by rook with defender pawn available for interposition
            "4k4/9/9/9/4R4/9/9/9/4K4 w p 1",
        ];
        for sfen in positions {
            let b = Board::from_sfen(sfen).unwrap();
            assert!(
                crate::movegen::in_check(&b, b.turn),
                "precondition: {sfen} must be in check"
            );
            let evs = all_evasions(&b);
            let leg = legal_moves(&b);
            let ev_set: HashSet<Move> = evs.iter().copied().collect();
            let leg_set: HashSet<Move> = leg.iter().copied().collect();
            assert_eq!(evs.len(), ev_set.len(), "duplicate evasions on {sfen}");
            assert_eq!(ev_set, leg_set, "mismatch vs legal_moves on {sfen}");
        }
    }
}

/// Three-valued defender uniqueness of a line analysis.
///
/// Defender uniqueness is the claim that no alternative defence mates
/// in exactly the chosen defence's continuation length. Like every
/// other verdict in this crate, the claim is only made when it was
/// actually proven; a budget-starved analysis must not be read as
/// uniqueness. (Until 2026-12-03 `derive_sakui` used a plain `bool`
/// here and treated "no proven equal-length variation" as uniqueness,
/// so an analysis in which *nothing* had been measured reported the
/// line defender-unique. Unknown full-path audit, Issue #36.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefenderUniqueness {
    /// Every defender ply was fully determined (chosen continuation
    /// length measured, every alternative's verdict and — when it
    /// mates — its length measured) and no alternative defence mates
    /// in the chosen length.
    Unique,
    /// An alternative defence provably mates in the chosen
    /// continuation length (同手数の変化).
    NotUnique,
    /// At least one defender ply could not be fully determined
    /// within budget: the chosen continuation length is unknown, an
    /// alternative's verdict is `Unknown`, or a mating alternative's
    /// length is unknown. Uniqueness is neither proven nor refuted.
    Undetermined,
}

/// Classify the defender uniqueness of `analysis`.
///
/// A proven equal-length variation refutes uniqueness outright. Any
/// undetermined defender ply leaves the question open. `Unique` is
/// returned only when every defender ply was fully determined and no
/// equal-length variation exists. An invalid line proves nothing, so
/// it is `Undetermined`.
pub fn defender_uniqueness(analysis: &LineAnalysis) -> DefenderUniqueness {
    if !analysis.line_valid {
        return DefenderUniqueness::Undetermined;
    }
    let mut saw_undetermined = false;
    for p in &analysis.plies {
        if p.attacker {
            continue;
        }
        let Some(chosen_len) = p.chosen_mate_in else {
            saw_undetermined = true;
            continue;
        };
        for a in &p.alternatives {
            match a.verdict {
                Verdict::Yes => match a.mate_in {
                    Some(n) if n == chosen_len => return DefenderUniqueness::NotUnique,
                    Some(_) => {}
                    None => saw_undetermined = true,
                },
                Verdict::No => {}
                Verdict::Unknown => saw_undetermined = true,
            }
        }
    }
    if saw_undetermined {
        DefenderUniqueness::Undetermined
    } else {
        DefenderUniqueness::Unique
    }
}

/// Natural-language rendering of a line analysis (goal 5). Measurements and
/// verdicts only; it never presents an unknown as proven.
pub fn render_analysis(analysis: &LineAnalysis) -> String {
    use std::fmt::Write;
    if !analysis.line_valid {
        return "line invalid\n".to_string();
    }
    let mut out = String::new();
    for p in &analysis.plies {
        let side = if p.attacker { "attacker" } else { "defender" };
        let chosen = match p.chosen_mate_in {
            Some(n) => format!("{} (mate continues in {n} plies)", p.chosen.to_usi()),
            None => p.chosen.to_usi().to_string(),
        };
        let _ = writeln!(out, "ply {} ({side}): {chosen}", p.ply);
        for a in &p.alternatives {
            let desc = match (a.verdict, a.mate_in) {
                (Verdict::Yes, Some(n)) if p.attacker => {
                    format!("also mates in {n} plies -- non-unique (余詰)")
                }
                (Verdict::Yes, Some(n)) => format!("also mates in {n} plies -- variation (変化)"),
                (Verdict::Yes, None) => "also mates -- non-unique/variation".to_string(),
                (Verdict::No, _) => "rejected: no mate within the nominal length".to_string(),
                (Verdict::Unknown, _) => "unknown (budget exhausted)".to_string(),
            };
            let _ = writeln!(out, "  alt {}: {desc}", a.mv.to_usi());
        }
    }
    out
}

#[cfg(test)]
mod min_mate_unknown_depth_tests {
    use super::*;

    #[test]
    fn min_mate_after_defender_never_skips_unknown_smaller_depth() {
        // 3-ply mate (`1. 4c5b 2. 5a5b 3. G*5c`) with no 1-ply mate and many
        // non-mating checking drops (`G*4b`, `S*4b`, `B*4b`, `R*4b`, ...).
        // Find a `per_query_budget` where:
        // - `attacker_mates(board, 1)` returns `Verdict::Unknown` (budget hit),
        // - `attacker_mates(board, 3)` returns `Verdict::Yes` within the SAME
        //   `per_query_budget` (because `4c5b` is explored early),
        // - `remaining_total` still has abundant budget left (`Some(10_000)`).
        // Before the fix, `min_mate_after_defender_controlled` skipped `k = 1`'s
        // `Verdict::Unknown` and returned `Some(3)` as a fabricated minimum.
        // After the fix, it must return `None`.
        let board = Board::from_sfen("3pk4/3Lsp3/2RG2N2/3PPP3/9/9/9/9/4K4 b RBSNLs 1").unwrap();

        let mut witness_budget = None;
        for b in 1u64..=60 {
            let mut c1 = Ctx::new(b);
            let v1 = attacker_mates(&board, 1, &mut c1);
            let mut c3 = Ctx::new(b);
            let v3 = attacker_mates(&board, 3, &mut c3);
            if v1 == Verdict::Unknown && v3 == Verdict::Yes {
                witness_budget = Some(b);
                break;
            }
        }
        let b = witness_budget.unwrap_or_else(|| {
            let mut c1 = Ctx::new(1000);
            let v1 = attacker_mates(&board, 1, &mut c1);
            let mut c3 = Ctx::new(1000);
            let v3 = attacker_mates(&board, 3, &mut c3);
            let checks: Vec<String> = checking_moves(&board)
                .into_iter()
                .map(|m| m.to_usi())
                .collect();
            panic!(
                "no witness budget: full k=1 -> {v1:?} ({} nodes), k=3 -> {v3:?} ({} nodes), checks={checks:?}",
                c1.nodes, c3.nodes
            );
        });

        let mut rem = Some(10_000u64);
        let mut qnodes = 0u64;
        let res =
            min_mate_after_defender_controlled(&board, 3, b, &mut rem, &mut qnodes, None, None);
        assert_eq!(
            res, None,
            "min_mate_after_defender_controlled must not skip k=1 Unknown to return Some(3) at budget={b}"
        );
        assert!(
            rem.unwrap() > 0,
            "total budget must still remain non-zero so the test isolates per-query Unknown"
        );
    }

    #[test]
    fn min_mate_after_attacker_never_skips_unknown_smaller_depth() {
        // Same invariant for `min_mate_after_attacker_controlled`: if `k = 0`
        // (modulo check) returns `Verdict::Unknown` under `per_query_budget`
        // while `remaining_total > 0`, it must return `None` immediately instead
        // of advancing to larger `k`.
        let board = Board::from_sfen("3R5/9/9/9/3p1p3/3pkp3/3NpN3/4G4/4K4 b s 1").unwrap();
        let child = board.apply(Move::from_usi("6a5a").unwrap());

        let mut c0 = Ctx::new(1);
        assert_eq!(
            defender_fails(&child, 0, &mut c0),
            Verdict::Unknown,
            "k=0 modulo check must be Unknown at per_query_budget=1"
        );

        let mut rem = Some(10_000u64);
        let mut qnodes = 0u64;
        let res =
            min_mate_after_attacker_controlled(&child, 4, 1, &mut rem, &mut qnodes, None, None);
        assert_eq!(
            res, None,
            "min_mate_after_attacker_controlled must return None immediately on k=0 Unknown"
        );
        assert!(rem.unwrap() > 0);
    }
}
