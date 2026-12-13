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
use crate::control::Control;
use crate::movegen::{checking_moves, evasion_moves, is_mated};

/// Extract the number of *executed* nodes from a `Control::step()`-driven
/// [`Control`], excluding any single rejected over-budget probe attempt.
///
/// Delegates to [`Control::executed_nodes`] so the exclusion remains intact
/// even if an external stop reason (`Cancelled`, `Deadline`, `MemoryBudget`)
/// overwrote `stop_reason()`, and clamps to `limit` so cumulative accounting
/// satisfies `used <= limit` strictly.
pub(crate) fn executed_nodes_from_step_control(ctl: &Control, limit: Option<u64>) -> u64 {
    let executed = ctl.executed_nodes();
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
use crate::mudaai::verify_line_modulo_controlled;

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
    // exit on Unknown. The raw search keeps its own `eff_budget` visit
    // cap; its executed nodes, the certificate extraction, and the
    // certificate verification are all billed directly to `ctl` by
    // `DfpnSolver::solve_controlled` (PR #229 fix4: no post-hoc clamp
    // charging, and a budget exhaustion downgrades the verdict to
    // `Unknown` instead of the certificate pass running unbudgeted).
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
        match solver.solve_controlled(&grandchild, ctl) {
            crate::dfpn::DfpnResult::NoMate { .. } => {
                // Independently verified unbounded disproof for this
                // evasion, with the raw search and the disproof
                // certificate's re-verification already billed to `ctl`.
                return ProofBound::proven_no_mate();
            }
            crate::dfpn::DfpnResult::Mate { pv_minimal, .. } => {
                if let Some(ub) = solver.last_proven_upper_bound() {
                    max_ub = max_ub.max(2 + ub);
                    if !pv_minimal {
                        all_exact = false;
                    }
                } else {
                    return ProofBound::unknown();
                }
            }
            crate::dfpn::DfpnResult::Unknown { .. } => {
                // Early exit on Unknown: do not keep spawning fresh
                // solvers for remaining evasions once this candidate is
                // already undecided.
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
use crate::mudaai::is_mate_modulo_controlled;
use crate::solver::{SolveResult, Solver};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

/// Four-valued outcome of the fast strict prover.
///
/// Distinguishes `NominalNo` (a refutation that never relied on an
/// interposition evasion escaping, so it is also a sound proof of nominal
/// `No`) from `StrictOnlyNo` (a strict refutation that depended on an
/// interposition evasion, which may collapse under nominal counting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FastVerdict {
    Yes,
    NominalNo,
    StrictOnlyNo,
    Unknown,
}

impl FastVerdict {
    fn into_verdict(self) -> Verdict {
        match self {
            FastVerdict::Yes => Verdict::Yes,
            FastVerdict::NominalNo => Verdict::No,
            // A strict refutation that depended on an interposition evasion
            // does not prove the nominal negation (the interposition may
            // collapse under nominal counting), so the three-valued view
            // must stay undecided. Callers with a nominal decider re-decide
            // `Unknown` exactly like `No`; controlled callers without one
            // must not certify a nominal `No` from this alone.
            FastVerdict::StrictOnlyNo | FastVerdict::Unknown => Verdict::Unknown,
        }
    }

    fn is_strict_no(self) -> bool {
        matches!(self, FastVerdict::NominalNo | FastVerdict::StrictOnlyNo)
    }
}

struct Ctx<'a> {
    nodes: u64,
    budget: u64,
    stop: Option<&'a AtomicBool>,
    deadline: Option<Instant>,
    aborted: bool,
    /// Only proven verdicts (`Yes` / `NominalNo` / `StrictOnlyNo`) are
    /// memoised; an `Unknown` is never stored, so a budget-starved subtree
    /// cannot poison a later query that has budget left.
    memo: HashMap<(u64, usize), FastVerdict>,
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
/// counting the end modulo mudaai?
fn attacker_mates_fast(board: &Board, plies: usize, ctx: &mut Ctx) -> FastVerdict {
    if plies == 0 {
        return FastVerdict::NominalNo;
    }
    if !ctx.step() {
        return FastVerdict::Unknown;
    }
    let key = (board.key(), plies);
    if let Some(&v) = ctx.memo.get(&key) {
        return v;
    }
    let mut saw_unknown = false;
    let mut saw_strict_only_no = false;
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        match defender_fails_fast(&child, plies - 1, ctx) {
            FastVerdict::Yes => {
                ctx.memo.insert(key, FastVerdict::Yes);
                return FastVerdict::Yes;
            }
            FastVerdict::NominalNo => {}
            FastVerdict::StrictOnlyNo => saw_strict_only_no = true,
            FastVerdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        return FastVerdict::Unknown;
    }
    let out = if saw_strict_only_no {
        FastVerdict::StrictOnlyNo
    } else {
        FastVerdict::NominalNo
    };
    ctx.memo.insert(key, out);
    out
}

/// Attacker to move: three-valued view of [`attacker_mates_fast`].
#[cfg(test)]
fn attacker_mates(board: &Board, plies: usize, ctx: &mut Ctx) -> Verdict {
    attacker_mates_fast(board, plies, ctx).into_verdict()
}

/// Defender to move (in check): does every defence end in mate within
/// `plies` further plies (modulo mudaai at the end)?
fn defender_fails_fast(board: &Board, plies: usize, ctx: &mut Ctx) -> FastVerdict {
    if is_mated(board) {
        return FastVerdict::Yes;
    }
    match ctx.check_mate_modulo(board) {
        Some(true) => return FastVerdict::Yes,
        Some(false) => {}
        // The modulo check itself ran out of budget/deadline: the position
        // may still be mate modulo mudaai (which the ply-counting
        // search below cannot be trusted to refute), so stay honest.
        None => return FastVerdict::Unknown,
    }
    if plies == 0 {
        return FastVerdict::NominalNo;
    }
    if !ctx.step() {
        return FastVerdict::Unknown;
    }
    let (real, inters) = evasion_moves(board);
    let mut saw_unknown = false;
    let mut saw_strict_only_no = false;
    for d in real {
        let child = board.apply(d);
        match attacker_mates_fast(&child, plies - 1, ctx) {
            FastVerdict::Yes => {}
            // A real defence escaping without relying on any interposition is
            // a sound nominal escape regardless of any interpositions here.
            FastVerdict::NominalNo => return FastVerdict::NominalNo,
            FastVerdict::StrictOnlyNo => saw_strict_only_no = true,
            FastVerdict::Unknown => saw_unknown = true,
        }
    }
    if saw_strict_only_no {
        return FastVerdict::StrictOnlyNo;
    }
    for d in inters {
        let child = board.apply(d);
        match attacker_mates_fast(&child, plies - 1, ctx) {
            FastVerdict::Yes => {}
            // An interposition escaping strictly may still collapse under
            // nominal counting, so never upgrade it to `NominalNo`.
            FastVerdict::NominalNo | FastVerdict::StrictOnlyNo => {
                return FastVerdict::StrictOnlyNo;
            }
            FastVerdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        FastVerdict::Unknown
    } else {
        FastVerdict::Yes
    }
}

/// Defender to move (in check): three-valued view of [`defender_fails_fast`].
fn defender_fails(board: &Board, plies: usize, ctx: &mut Ctx) -> Verdict {
    defender_fails_fast(board, plies, ctx).into_verdict()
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

struct DeciderCascade<'a> {
    cfg: DeciderCascadeConfig,
    stage1: Option<crate::shortest::BoundedStrictProver>,
    stage3: Solver,
    stats: CascadeStats,
    stop_arc: Option<Arc<AtomicBool>>,
    stop_ref: Option<&'a AtomicBool>,
    deadline: Option<Instant>,
}

impl<'a> DeciderCascade<'a> {
    fn new(
        cfg: DeciderCascadeConfig,
        stop: Option<Arc<AtomicBool>>,
        deadline: Option<Instant>,
    ) -> DeciderCascade<'static> {
        DeciderCascade::new_with_stop(cfg, stop, None, deadline)
    }

    fn new_with_stop(
        cfg: DeciderCascadeConfig,
        stop_arc: Option<Arc<AtomicBool>>,
        stop_ref: Option<&'a AtomicBool>,
        deadline: Option<Instant>,
    ) -> Self {
        let mut stage3 = Solver::new(0);
        stage3.set_cancellation(stop_arc.clone(), deadline);
        Self {
            cfg,
            stage1: None,
            stage3,
            stats: CascadeStats::default(),
            stop_arc,
            stop_ref,
            deadline,
        }
    }

    fn stop_flag(&self) -> Option<&AtomicBool> {
        self.stop_arc.as_deref().or(self.stop_ref)
    }

    fn is_cancelled(&self) -> bool {
        is_cancelled_raw(self.stop_flag(), self.deadline)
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
            && self.cfg.mode.uses_stage1()
        {
            let s1_budget = (*pool * self.cfg.stage1_pct / 100)
                .clamp(2_000, self.cfg.stage1_max_nodes)
                .min(*pool);
            if s1_budget > 0 {
                let clusters = self.cfg.stage1_tt_clusters;
                let prover = self
                    .stage1
                    .get_or_insert_with(|| crate::shortest::BoundedStrictProver::new(clusters));
                self.stats.stage1_calls += 1;
                let mut ctl = Control::new(
                    self.stop_arc.as_deref().or(self.stop_ref),
                    self.deadline,
                    Some(s1_budget),
                );
                let (v, visits) = prover.prove_within(board, board.turn, nominal_plies, &mut ctl);
                // PR #229 fix4: `prove_within` bills both its search
                // and its DAG extraction / verification to the same
                // `ctl`, so the executed-node delta (excluding one
                // rejected over-budget probe) is the true cascade
                // consumption — not the self-reported raw `visits`.
                let charged = executed_nodes_from_step_control(&ctl, Some(s1_budget));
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

        if *pool == 0 || self.is_cancelled() {
            return Verdict::Unknown;
        }

        // Stage 2: SH / Cooperative unbounded disproof & verified mate prover
        // (attacker-to-move only, `verify_independently = true`).
        // - Theorem 1: verified unbounded NoMate => NominalMate == No.
        // - Theorem 2: verified Mate with ProofDag `proven_bound <= nominal_plies` => Yes.
        // - Mate with `proven_bound > nominal_plies` or Unknown => fall through to Stage 3.
        // Note: `EngineConfig::stop` requires `Arc<AtomicBool>`, so skip Stage 2
        // when the caller only provided a borrowed `&AtomicBool` so cancellation
        // is never dropped.
        if attacker_to_move
            && nominal_plies >= self.cfg.min_plies_for_cascade
            && *pool >= self.cfg.min_pool_for_cascade
            && (self.stop_arc.is_some() || self.stop_ref.is_none())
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
                        stop: self.stop_arc.clone(),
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
        let stop_flag = self.stop_arc.as_deref().or(self.stop_ref);
        let result = if attacker_to_move {
            self.stage3
                .solve_persistent_with_stop(board, nominal_plies, *pool, stop_flag)
        } else {
            self.stage3
                .solve_defender_persistent_with_stop(board, nominal_plies, *pool, stop_flag)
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

/// Predicate 2 (Issue #257 / #222 §4): three-valued composition-evaluation
/// classification of whether a defender-ply geometric interposition belongs
/// to the futile-interposition set `U(x) ⊆ I(x)`.
///
/// # Four-Predicate Separation (Issue #257, B改)
///
/// This crate separates four mathematically distinct predicates:
/// 1. **Basic-model equal-length variation detection** (`BasicEqualLengthDetection`,
///    [`VariationClassificationReport::basic_equal_length_detection`]): existence of
///    a legal defence mating in the same total ply count `N` under the basic
///    all-legal model (`CountingModel::BasicAllLegal`, #222 §2・§3). No
///    futile-interposition exclusion is applied here.
/// 2. **Composition-evaluation futile-interposition classification `U(x)`**
///    ([`FutileStatus`], computed on `AlternativeVerdict::futile_status()`):
///    - `Futile`: proven to belong to `U(x)` (currently proven for drop
///      interpositions whose checking capture collapses to 0 plies within the
///      nominal remaining budget).
///    - `NotFutile`: proven NOT to belong to `U(x)` (either not a geometric
///      interposition `InterpositionKind::None`, a moving interposition with no
///      legal checking capture on `mv.to`, or a drop interposition where every
///      checking capture is proven not to mate within `nominal_at_parent`).
///    - `Undetermined`: membership in `U(x)` could neither be proven nor refuted
///      (e.g., any moving interposition that admits a checking capture, because
///      general necessary/sufficient conditions for `U(x)` are undetermined per
///      #222 §4; or a drop interposition whose collapse check stayed undecided
///      within budget). `Undetermined` is never silently converted to `NotFutile`.
/// 3. **REQ-002 baseline-value-preserving pair** (`crate::priced_graph` /
///    `SEMANTICS.md §4.2`): defined over all `I(P)` including moving
///    interpositions; kept distinct from conventional futility `U(x)`.
/// 4. **Convention-based completeness and defect evaluation** (`crate::check`):
///    determines [`crate::check::Defect::NonLimitedDefence`] and
///    [`crate::check::Completeness`] from composition-evaluation uniqueness
///    ([`defender_uniqueness`]) and the applied [`crate::convention::ConventionRuleset`].
///    Basic-model detection alone never confirms a defect when Predicate 2 is
///    `Undetermined` or `Futile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FutileStatus {
    /// Proven to belong to `U(x)` (collapses via a checking capture that mates
    /// within `nominal_at_parent` nominal plies).
    Futile,
    /// Proven NOT to belong to `U(x)` (either not an interposition, a moving
    /// interposition with zero checking captures on `mv.to`, or a drop
    /// interposition whose every checking capture was proven not to mate within
    /// `nominal_at_parent`).
    NotFutile,
    /// Membership in `U(x)` could neither be proven nor refuted (budget
    /// exhaustion/cancellation, or a moving interposition with at least one
    /// legal checking capture on `mv.to`).
    Undetermined,
}

impl FutileStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Futile => "futile",
            Self::NotFutile => "not_futile",
            Self::Undetermined => "undetermined",
        }
    }
}

/// Geometric classification of a defender move `mv` on `board` (in check)
/// per `#222 §4` (`I(x) = I_drop(x) ⊔ I_move(x)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpositionKind {
    /// Not a geometric interposition (`mv ∉ I(x)`): king move or capture of
    /// the checking piece.
    None,
    /// Drop interposition (`mv ∈ I_drop(x)`, `mv.from.is_none()`).
    Drop,
    /// Moving interposition (`mv ∈ I_move(x)`, `mv.from.is_some()`).
    Move,
}

/// Classify a legal defender move `mv` on `board` into `InterpositionKind`.
#[inline]
pub fn interposition_kind(board: &Board, mv: Move) -> InterpositionKind {
    if !crate::mudaai::is_interposition(board, mv) {
        InterpositionKind::None
    } else if mv.from.is_none() {
        InterpositionKind::Drop
    } else {
        InterpositionKind::Move
    }
}

/// True if `after_inter` (attacker to move immediately after a defender
/// interposition landing on `inter_to`) has at least one legal checking
/// capture of `inter_to`.
#[inline]
fn has_checking_capture_on(after_inter: &Board, inter_to: crate::board::Square) -> bool {
    checking_moves(after_inter)
        .into_iter()
        .any(|cap| cap.from.is_some() && cap.to == inter_to)
}

/// True if `mv` is a drop interposition (打合) — a geometric interposition
/// dropped from the defender's hand (`mv.from.is_none()`).
#[cfg(test)]
#[inline]
#[allow(dead_code)]
fn is_drop_interposition(board: &Board, mv: Move) -> bool {
    interposition_kind(board, mv) == InterpositionKind::Drop
}

/// Decide whether a geometric interposition (already applied to produce
/// `after_inter`, landing on `inter_to`) collapses to 0 plies under REQ-002.
#[allow(clippy::too_many_arguments)]
fn check_interposition_collapse(
    cascade: &mut DeciderCascade<'_>,
    after_inter: &Board,
    inter_to: crate::board::Square,
    nominal_at_parent: usize,
    fast_budget: u64,
    pool: &mut u64,
    remaining_total: &mut Option<u64>,
    query_nodes: &mut u64,
) -> FutileStatus {
    let mut saw_unknown = false;
    for cap in checking_moves(after_inter) {
        if cap.from.is_none() || cap.to != inter_to {
            continue;
        }
        if cascade.is_cancelled() || *remaining_total == Some(0) {
            return FutileStatus::Undetermined;
        }
        let cap_child = after_inter.apply(cap);
        let eff_fast = remaining_total.map_or(fast_budget, |r| fast_budget.min(r));
        let mut ctx = Ctx::new_controlled(eff_fast, cascade.stop_flag(), cascade.deadline);
        let fast_v = defender_fails_fast(&cap_child, nominal_at_parent, &mut ctx);
        *query_nodes = query_nodes.saturating_add(ctx.nodes);
        if let Some(rem) = remaining_total.as_mut() {
            *rem = rem.saturating_sub(ctx.nodes);
        }
        match fast_v {
            FastVerdict::Yes => return FutileStatus::Futile,
            FastVerdict::NominalNo => continue,
            FastVerdict::StrictOnlyNo | FastVerdict::Unknown => {}
        }
        if cascade.is_cancelled() || *remaining_total == Some(0) {
            return FutileStatus::Undetermined;
        }
        let sub_cap = remaining_total.map_or(*pool, |r| (*pool).min(r));
        if sub_cap == 0 {
            saw_unknown = true;
            continue;
        }
        let mut sub_pool = sub_cap;
        let v =
            cascade.decide_mate_within_nominal(&cap_child, nominal_at_parent, false, &mut sub_pool);
        let used = sub_cap.saturating_sub(sub_pool);
        *pool = pool.saturating_sub(used);
        *query_nodes = query_nodes.saturating_add(used);
        if let Some(rem) = remaining_total.as_mut() {
            *rem = rem.saturating_sub(used);
        }
        match v {
            Verdict::Yes => return FutileStatus::Futile,
            Verdict::No => {}
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        FutileStatus::Undetermined
    } else {
        FutileStatus::NotFutile
    }
}

/// Decide one alternative defence `alt` at the defender node
/// `parent`, where `nominal_at_parent` is the nominal plies
/// remaining counted *from that node* (the chosen defence's
/// remaining plus the one ply the defence itself occupies).
///
/// Returns `(verdict, futile_status)` separating mate existence within nominal
/// remaining plies from composition-evaluation futility `U(x)` (Issue #257 / #222 §4):
/// - `InterpositionKind::None`: ordinary non-interposition defence; `FutileStatus::NotFutile`.
/// - `InterpositionKind::Drop`: collapse (`try_interposition_collapse_checks`) is checked
///   first; proven collapse gives `(Verdict::Yes, FutileStatus::Futile)`. Otherwise
///   non-collapse checks are evaluated (carrying forward `collapse_unknown` as
///   `FutileStatus::Undetermined`).
/// - `InterpositionKind::Move`:
///   - If `after_inter` has NO legal checking capture on `alt.to`, no `(alt, cap)` pair
///     exists so `alt ∉ U(x)` is provably `FutileStatus::NotFutile`, and non-collapse
///     mate decides `Verdict`.
///   - If `after_inter` HAS at least one legal checking capture on `alt.to`, membership
///     in `U(x)` is always `FutileStatus::Undetermined` (per #222 §4 / Issue #257 B改,
///     moving-interposition futility is never silently downgraded to `NotFutile`):
///     - non-collapse `Verdict::Yes` -> `(Verdict::Yes, FutileStatus::Undetermined)`
///       (mates in both worlds `alt ∈ U(x)` and `alt ∉ U(x)`, while `U(x)` stays
///       `Undetermined` so `mate_in` / defect confirmation stay undetermined);
///     - non-collapse `Verdict::No` + collapse `Verdict::Yes | Verdict::Unknown` ->
///       `(Verdict::Unknown, FutileStatus::Undetermined)` (collapse-only case: verdict
///       depends on unresolved `U(x)`, so neither `Yes` nor `No` is asserted);
///     - non-collapse `Verdict::No` + collapse `Verdict::No` ->
///       `(Verdict::No, FutileStatus::Undetermined)` (neither collapsed nor
///       non-collapsed mate holds within nominal remaining plies).
fn try_interposition_collapse_checks(
    cascade: &mut DeciderCascade,
    child: &Board,
    alt_to: crate::board::Square,
    nominal_at_parent: usize,
    pool: &mut u64,
) -> Verdict {
    let mut saw_unknown = false;
    for cap in checking_moves(child) {
        if cap.from.is_none() || cap.to != alt_to {
            continue;
        }
        if *pool == 0 || cascade.is_cancelled() {
            return Verdict::Unknown;
        }
        match cascade.decide_mate_within_nominal(&child.apply(cap), nominal_at_parent, false, pool)
        {
            Verdict::Yes => return Verdict::Yes,
            Verdict::No => {}
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        Verdict::Unknown
    } else {
        Verdict::No
    }
}

fn try_interposition_non_collapse_checks(
    cascade: &mut DeciderCascade,
    child: &Board,
    nominal_at_parent: usize,
    pool: &mut u64,
) -> Verdict {
    if nominal_at_parent < 2 {
        return Verdict::No;
    }
    let mut saw_unknown = false;
    for mv in checking_moves(child) {
        if *pool == 0 || cascade.is_cancelled() {
            return Verdict::Unknown;
        }
        match cascade.decide_mate_within_nominal(
            &child.apply(mv),
            nominal_at_parent - 2,
            false,
            pool,
        ) {
            Verdict::Yes => return Verdict::Yes,
            Verdict::No => {}
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        Verdict::Unknown
    } else {
        Verdict::No
    }
}

fn decide_defence_alternative(
    cascade: &mut DeciderCascade,
    parent: &Board,
    alt: Move,
    nominal_at_parent: usize,
    pool: &mut u64,
) -> (Verdict, FutileStatus) {
    let kind = interposition_kind(parent, alt);
    if *pool == 0 || cascade.is_cancelled() {
        let status = match kind {
            InterpositionKind::None => FutileStatus::NotFutile,
            InterpositionKind::Drop | InterpositionKind::Move => FutileStatus::Undetermined,
        };
        return (Verdict::Unknown, status);
    }
    let child = parent.apply(alt);
    match kind {
        InterpositionKind::None => (
            cascade.decide_mate_within_nominal(&child, nominal_at_parent - 1, true, pool),
            FutileStatus::NotFutile,
        ),
        InterpositionKind::Drop => {
            let collapse_unknown = match try_interposition_collapse_checks(
                cascade,
                &child,
                alt.to,
                nominal_at_parent,
                pool,
            ) {
                Verdict::Yes => return (Verdict::Yes, FutileStatus::Futile),
                Verdict::No => false,
                Verdict::Unknown => {
                    if *pool == 0 || cascade.is_cancelled() {
                        return (Verdict::Unknown, FutileStatus::Undetermined);
                    }
                    true
                }
            };
            match try_interposition_non_collapse_checks(cascade, &child, nominal_at_parent, pool) {
                Verdict::Yes => {
                    let status = if collapse_unknown {
                        FutileStatus::Undetermined
                    } else {
                        FutileStatus::NotFutile
                    };
                    (Verdict::Yes, status)
                }
                Verdict::No if collapse_unknown => (Verdict::Unknown, FutileStatus::Undetermined),
                Verdict::No => (Verdict::No, FutileStatus::NotFutile),
                Verdict::Unknown => (Verdict::Unknown, FutileStatus::Undetermined),
            }
        }
        InterpositionKind::Move => {
            // Moving interposition (移動合): if no checking capture exists on `alt.to`,
            // no pair (alt, cap) can collapse, so `U(x)` is provably `NotFutile`.
            if !has_checking_capture_on(&child, alt.to) {
                let v =
                    try_interposition_non_collapse_checks(cascade, &child, nominal_at_parent, pool);
                return (v, FutileStatus::NotFutile);
            }
            // Checking capture exists: under Issue #257 B改 (#222 §4), moving-interposition
            // membership in `U(x)` is Undetermined and must never silently become NotFutile.
            match try_interposition_non_collapse_checks(cascade, &child, nominal_at_parent, pool) {
                Verdict::Yes => (Verdict::Yes, FutileStatus::Undetermined),
                Verdict::No => {
                    match try_interposition_collapse_checks(
                        cascade,
                        &child,
                        alt.to,
                        nominal_at_parent,
                        pool,
                    ) {
                        // Whether `alt` mates within nominal plies depends on unresolved `U(x)`.
                        Verdict::Yes | Verdict::Unknown => {
                            (Verdict::Unknown, FutileStatus::Undetermined)
                        }
                        Verdict::No => (Verdict::No, FutileStatus::Undetermined),
                    }
                }
                Verdict::Unknown => (Verdict::Unknown, FutileStatus::Undetermined),
            }
        }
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
    cascade: &mut DeciderCascade<'_>,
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
    let mut mod_ctl = Control::new(cascade.stop_flag(), cascade.deadline, Some(*pool));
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
            FastVerdict::Unknown
        } else {
            let mut ctx = Ctx::new_controlled(ev_fast, cascade.stop_flag(), cascade.deadline);
            let v = attacker_mates_fast(&child, nominal_at_parent - 1, &mut ctx);
            let used = ctx.nodes.min(*pool);
            *pool = pool.saturating_sub(used);
            *fast_used = fast_used.saturating_add(used);
            v
        };
        let decided = match fast_verdict {
            FastVerdict::Yes => Verdict::Yes,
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
    let (report, _records, _candidates, usage) =
        verify_sakui_impl(board, line, plan, stop, deadline);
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
    verify_sakui_budgeted_with_candidates(board, line, plan).0
}

/// [`verify_sakui_budgeted`] plus the authoritative per-candidate
/// `(ply, move, verdict)` list produced by the two-stage decider contract.
pub fn verify_sakui_budgeted_with_candidates(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
) -> (BudgetedSakuiReport, Vec<(usize, Move, Verdict)>) {
    let (report, plies, candidates, _usage) = verify_sakui_impl(board, line, plan, None, None);
    (budgeted_report(report, plies), candidates)
}

fn budgeted_report(report: SakuiReport, plies: Vec<PlyAltRecord>) -> BudgetedSakuiReport {
    let undecided_plies = plies
        .iter()
        .filter(|r| !r.decided())
        .map(|r| r.ply)
        .collect();
    BudgetedSakuiReport {
        line_valid: report.line_valid,
        outcome: report.outcome,
        counterexample: report.counterexample,
        plies,
        undecided_plies,
        cache_stats: report.cache_stats,
        cascade_stats: report.cascade_stats,
    }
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
    let (report, plies, _candidates, usage) = verify_sakui_impl(board, line, plan, stop, deadline);
    (budgeted_report(report, plies), usage)
}

#[allow(clippy::type_complexity)]
fn verify_sakui_impl(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (
    SakuiReport,
    Vec<PlyAltRecord>,
    Vec<(usize, Move, Verdict)>,
    VerifySakuiUsage,
) {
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
    let mut candidates: Vec<(usize, Move, Verdict)> = Vec::new();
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
                let fast_verdict = if cascade.is_cancelled() {
                    FastVerdict::Unknown
                } else {
                    let mut ctx = Ctx::new_controlled(eff_fast, stop.as_deref(), deadline);
                    let v = attacker_mates_fast(&child, remaining_after, &mut ctx);
                    fast_used += ctx.nodes;
                    if let Some(rem) = remaining_total.as_mut() {
                        *rem = rem.saturating_sub(ctx.nodes);
                    }
                    v
                };
                let decided = match fast_verdict {
                    FastVerdict::Yes => Verdict::Yes,
                    _ => {
                        let pool_cap = remaining_total.map_or(ply_budget.decider_pool(), |rem| {
                            ply_budget.decider_pool().min(rem)
                        });
                        if pool_cap == 0 || cascade.is_cancelled() {
                            Verdict::Unknown
                        } else {
                            let mut pool = pool_cap;
                            let (v, futile_status) = decide_defence_alternative(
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
                            // prover said this defence escapes (either
                            // `NominalNo` or `StrictOnlyNo`), the
                            // decider proved it still mates. The
                            // decider's verdict is adopted; the
                            // disagreement is recorded (stage 2-1).
                            if fast_verdict.is_strict_no() && v == Verdict::Yes {
                                let kind = if futile_status == FutileStatus::Futile {
                                    DiscrepancyKind::FutileInterpositionFold
                                } else {
                                    DiscrepancyKind::NominalOverturn
                                };
                                discrepancies.push(AltDiscrepancy {
                                    mv: *alt,
                                    fast: Verdict::No,
                                    decider: v,
                                    kind,
                                });
                            }
                            v
                        }
                    }
                };
                candidates.push((i + 1, *alt, decided));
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
                let fast_verdict = if cascade.is_cancelled() {
                    FastVerdict::Unknown
                } else {
                    let mut ctx = Ctx::new_controlled(eff_fast, stop.as_deref(), deadline);
                    let v = defender_fails_fast(&child, remaining_after, &mut ctx);
                    fast_used += ctx.nodes;
                    if let Some(rem) = remaining_total.as_mut() {
                        *rem = rem.saturating_sub(ctx.nodes);
                    }
                    v
                };
                let decided = match fast_verdict {
                    FastVerdict::Yes => Verdict::Yes,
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
                            // does not mate in time (either `NominalNo`
                            // or `StrictOnlyNo`), the decider proved
                            // it does (a mating alternative the fast
                            // prover alone would have missed).
                            if fast_verdict.is_strict_no() && v == Verdict::Yes {
                                discrepancies.push(AltDiscrepancy {
                                    mv: *alt,
                                    fast: Verdict::No,
                                    decider: v,
                                    kind: DiscrepancyKind::NominalOverturn,
                                });
                            }
                            v
                        }
                    }
                };
                candidates.push((i + 1, *alt, decided));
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
        candidates,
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
    /// itself is not counted; for `futile_interposition == true`, this is the
    /// nominal continuation length after the collapsing capture). `None` for
    /// `No`/`Unknown` or when continuation-length measurement ran out of budget.
    pub mate_in: Option<usize>,
    /// True when this is a defender-ply geometric interposition whose
    /// `(interposition + capture)` pair collapsed to 0 plies under REQ-002.
    /// Futile interpositions are excluded from equal-length variation
    /// classification ([`equal_length_variations`] / [`defender_uniqueness`]).
    pub futile_interposition: bool,
    /// True when this is a defender-ply geometric interposition whose
    /// futile-collapse classification could not be determined (the
    /// controlled analysis has no nominal decider to prove or refute the
    /// collapse). Such an alternative must not be treated as a proven
    /// ordinary variation: it neither refutes defender uniqueness nor
    /// counts as a proven equal-length variation, and its `mate_in` is
    /// left `None` because the nominal continuation length depends on
    /// the unresolved collapse.
    pub futile_undetermined: bool,
}

impl AlternativeVerdict {
    /// Return the three-valued Predicate 2 classification (`FutileStatus`:
    /// `U(x) ⊆ I(x)`) for this alternative, checking `futile_undetermined`
    /// before `futile_interposition` so an undecided status is never silently
    /// collapsed into `Futile` or `NotFutile`.
    pub const fn futile_status(&self) -> FutileStatus {
        if self.futile_undetermined {
            FutileStatus::Undetermined
        } else if self.futile_interposition {
            FutileStatus::Futile
        } else {
            FutileStatus::NotFutile
        }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NominalLength {
    Mate(usize),
    NoMateWithinBound,
    Undecided,
}

impl NominalLength {
    fn into_mate(self) -> Option<usize> {
        match self {
            NominalLength::Mate(n) => Some(n),
            NominalLength::NoMateWithinBound | NominalLength::Undecided => None,
        }
    }
}

/// Measure the shortest nominal continuation length from a defender-to-move
/// position `board` within `max_plies`.
///
/// First probes the sound strict prover (`defender_fails`) to establish an
/// upper bound `strict_k <= max_plies` (returning `Mate(0)` immediately if
/// `strict_k == 0`, the global lower bound). Then proves nominal minimality
/// via the nominal decider (`stage3`) over `k = 0, 2, ...` strictly below
/// `strict_k` (or up to `max_plies` if no strict mate was found). If the
/// decider returns `Unknown` at any shorter nominal depth, returns
/// `Undecided` rather than adopting an unproved strict length.
fn nominal_min_mate_after_attacker(
    cascade: &mut DeciderCascade<'_>,
    board: &Board,
    max_plies: usize,
    fast_budget: u64,
    pool: &mut u64,
    remaining_total: &mut Option<u64>,
    query_nodes: &mut u64,
) -> NominalLength {
    let mut strict_upper: Option<usize> = None;
    let mut proven_nominal_no_below: Option<usize> = None;
    let mut sk = 0;
    while sk <= max_plies {
        if cascade.is_cancelled() || *remaining_total == Some(0) {
            return NominalLength::Undecided;
        }
        let eff_fast = remaining_total.map_or(fast_budget, |r| fast_budget.min(r));
        let mut ctx = Ctx::new_controlled(eff_fast, cascade.stop_flag(), cascade.deadline);
        let fv = defender_fails_fast(board, sk, &mut ctx);
        *query_nodes = query_nodes.saturating_add(ctx.nodes);
        if let Some(rem) = remaining_total.as_mut() {
            *rem = rem.saturating_sub(ctx.nodes);
        }
        match fv {
            FastVerdict::Yes => {
                strict_upper = Some(sk);
                break;
            }
            FastVerdict::NominalNo => {
                // Every escaping branch was a real defence with no
                // interposition dependency, so nominal `No` is proved.
                proven_nominal_no_below = Some(sk);
            }
            FastVerdict::StrictOnlyNo | FastVerdict::Unknown => {}
        }
        if ctx.aborted || *remaining_total == Some(0) {
            break;
        }
        sk += 2;
    }
    if let Some(u) = strict_upper {
        if u == 0 || proven_nominal_no_below.is_some_and(|no_d| no_d + 2 >= u) {
            return NominalLength::Mate(u);
        }
    } else if proven_nominal_no_below.is_some_and(|no_d| no_d + 2 > max_plies) {
        return NominalLength::NoMateWithinBound;
    }
    let search_limit = match strict_upper {
        Some(u) => u.saturating_sub(2),
        None => max_plies,
    };
    let mut k = match proven_nominal_no_below {
        Some(no_d) => no_d + 2,
        None => 0,
    };
    while k <= search_limit {
        if cascade.is_cancelled() || *remaining_total == Some(0) {
            return NominalLength::Undecided;
        }
        let sub_cap = remaining_total.map_or(*pool, |r| (*pool).min(r));
        if sub_cap == 0 {
            return NominalLength::Undecided;
        }
        let stop_flag = cascade.stop_arc.as_deref().or(cascade.stop_ref);
        match cascade
            .stage3
            .solve_defender_persistent_with_stop(board, k, sub_cap, stop_flag)
        {
            SolveResult::Mate { plies, nodes, .. } => {
                let used = nodes.min(sub_cap);
                *pool = pool.saturating_sub(used);
                *query_nodes = query_nodes.saturating_add(used);
                if let Some(rem) = remaining_total.as_mut() {
                    *rem = rem.saturating_sub(used);
                }
                return NominalLength::Mate(plies);
            }
            SolveResult::NoMateWithinDepth { nodes } => {
                let used = nodes.min(sub_cap);
                *pool = pool.saturating_sub(used);
                *query_nodes = query_nodes.saturating_add(used);
                if let Some(rem) = remaining_total.as_mut() {
                    *rem = rem.saturating_sub(used);
                }
            }
            SolveResult::Unknown { nodes } => {
                let used = nodes.min(sub_cap);
                *pool = pool.saturating_sub(used);
                *query_nodes = query_nodes.saturating_add(used);
                if let Some(rem) = remaining_total.as_mut() {
                    *rem = rem.saturating_sub(used);
                }
                return NominalLength::Undecided;
            }
        }
        k += 2;
    }
    match strict_upper {
        Some(u) => NominalLength::Mate(u),
        None => NominalLength::NoMateWithinBound,
    }
}

/// Measure the shortest nominal continuation length from an attacker-to-move
/// position `board` within `max_plies`.
///
/// First probes the sound strict prover (`attacker_mates_fast`) to establish
/// an upper bound `strict_k <= max_plies` (returning `Mate(1)` immediately if
/// `strict_k == 1`, or `Mate(strict_k)` if `strict_k - 2` was already refuted
/// via `FastVerdict::NominalNo`). Otherwise proves nominal minimality via
/// `stage3`'s iterative-deepening nominal search strictly below `strict_k` (or
/// up to `max_plies` if no strict mate was found). If `stage3` returns
/// `Unknown`, returns `Undecided` rather than adopting an unproved strict
/// length.
fn nominal_min_mate_after_defender(
    cascade: &mut DeciderCascade<'_>,
    board: &Board,
    max_plies: usize,
    fast_budget: u64,
    pool: &mut u64,
    remaining_total: &mut Option<u64>,
    query_nodes: &mut u64,
) -> NominalLength {
    if max_plies == 0 {
        return NominalLength::NoMateWithinBound;
    }
    let mut strict_upper: Option<usize> = None;
    let mut proven_nominal_no_below: Option<usize> = None;
    let mut sk = 1;
    while sk <= max_plies {
        if cascade.is_cancelled() || *remaining_total == Some(0) {
            return NominalLength::Undecided;
        }
        let eff_fast = remaining_total.map_or(fast_budget, |r| fast_budget.min(r));
        let mut ctx = Ctx::new_controlled(eff_fast, cascade.stop_flag(), cascade.deadline);
        let fv = attacker_mates_fast(board, sk, &mut ctx);
        *query_nodes = query_nodes.saturating_add(ctx.nodes);
        if let Some(rem) = remaining_total.as_mut() {
            *rem = rem.saturating_sub(ctx.nodes);
        }
        match fv {
            FastVerdict::Yes => {
                strict_upper = Some(sk);
                break;
            }
            FastVerdict::NominalNo => {
                // Every checking move failed via real defences with no
                // interposition dependency, so nominal `No` is proved.
                proven_nominal_no_below = Some(sk);
            }
            FastVerdict::StrictOnlyNo | FastVerdict::Unknown => {}
        }
        if ctx.aborted || *remaining_total == Some(0) {
            break;
        }
        sk += 2;
    }
    if let Some(u) = strict_upper {
        if u == 1 || proven_nominal_no_below.is_some_and(|no_d| no_d + 2 >= u) {
            return NominalLength::Mate(u);
        }
    } else if proven_nominal_no_below.is_some_and(|no_d| no_d + 2 > max_plies) {
        return NominalLength::NoMateWithinBound;
    }
    let search_limit = match strict_upper {
        Some(u) => u.saturating_sub(2),
        None => max_plies,
    };
    if search_limit == 0 {
        return match strict_upper {
            Some(u) => NominalLength::Mate(u),
            None => NominalLength::NoMateWithinBound,
        };
    }
    if cascade.is_cancelled() || *remaining_total == Some(0) {
        return NominalLength::Undecided;
    }
    let sub_cap = remaining_total.map_or(*pool, |r| (*pool).min(r));
    if sub_cap == 0 {
        return NominalLength::Undecided;
    }
    let stop_flag = cascade.stop_arc.as_deref().or(cascade.stop_ref);
    match cascade
        .stage3
        .solve_persistent_with_stop(board, search_limit, sub_cap, stop_flag)
    {
        SolveResult::Mate { plies, nodes, .. } => {
            let used = nodes.min(sub_cap);
            *pool = pool.saturating_sub(used);
            *query_nodes = query_nodes.saturating_add(used);
            if let Some(rem) = remaining_total.as_mut() {
                *rem = rem.saturating_sub(used);
            }
            NominalLength::Mate(plies)
        }
        SolveResult::NoMateWithinDepth { nodes } => {
            let used = nodes.min(sub_cap);
            *pool = pool.saturating_sub(used);
            *query_nodes = query_nodes.saturating_add(used);
            if let Some(rem) = remaining_total.as_mut() {
                *rem = rem.saturating_sub(used);
            }
            match strict_upper {
                Some(u) => NominalLength::Mate(u),
                None => NominalLength::NoMateWithinBound,
            }
        }
        SolveResult::Unknown { nodes } => {
            let used = nodes.min(sub_cap);
            *pool = pool.saturating_sub(used);
            *query_nodes = query_nodes.saturating_add(used);
            if let Some(rem) = remaining_total.as_mut() {
                *rem = rem.saturating_sub(used);
            }
            NominalLength::Undecided
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn nominal_min_mate_after_futile_interposition(
    cascade: &mut DeciderCascade<'_>,
    after_inter: &Board,
    inter_to: crate::board::Square,
    nominal_at_parent: usize,
    fast_budget: u64,
    pool: &mut u64,
    remaining_total: &mut Option<u64>,
    query_nodes: &mut u64,
) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut saw_undecided = false;
    for cap in checking_moves(after_inter) {
        if cap.from.is_none() || cap.to != inter_to {
            continue;
        }
        // Once a 0-ply mate after capture is proven, no other capture can be
        // shorter, even if an earlier capture was undecided.
        if best == Some(0) {
            break;
        }
        if cascade.is_cancelled() || *remaining_total == Some(0) {
            saw_undecided = true;
            break;
        }
        // When `best = Some(b)` with `b >= 2`, we only need to check whether
        // this capture mates strictly faster (`<= b - 2`).
        let limit = match best {
            Some(b) => b.saturating_sub(2),
            None => nominal_at_parent,
        };
        match nominal_min_mate_after_attacker(
            cascade,
            &after_inter.apply(cap),
            limit,
            fast_budget,
            pool,
            remaining_total,
            query_nodes,
        ) {
            NominalLength::Mate(len) => {
                best = Some(best.map_or(len, |cur| cur.min(len)));
                if best == Some(0) {
                    return Some(0);
                }
            }
            NominalLength::NoMateWithinBound => {}
            NominalLength::Undecided => {
                saw_undecided = true;
            }
        }
    }
    if saw_undecided {
        None
    } else {
        best
    }
}

/// Analyze every ply of `line` with the nominal (mudaai-filtered) remaining
/// length using the same two-stage decider contract as [`verify_sakui`]
/// (`AltBudgetPlan::uniform(budget)`, including `DECIDER_BUDGET_MULTIPLIER`).
///
/// The fast strict prover runs first; its `Yes` is adopted immediately, while
/// `No` and `Unknown` are delegated to the nominal decider cascade so that
/// `analyze_line` and `verify_sakui` produce identical authoritative verdicts.
/// Callers requiring per-ply budget control can use [`analyze_line_budgeted`].
pub fn analyze_line(board: &Board, line: &[Move], budget: u64) -> LineAnalysis {
    analyze_line_budgeted(board, line, &AltBudgetPlan::uniform(budget))
}

/// [`analyze_line`] with an explicit per-ply [`AltBudgetPlan`].
///
/// Every alternative is decided under the same two-stage contract as
/// [`verify_sakui_budgeted`]: fast strict prover first, then the nominal
/// decider cascade on `No`/`Unknown`. Continuation lengths (`chosen_mate_in`
/// and `mate_in` for `Verdict::Yes` alternatives) are always proved on the
/// same nominal scale via iterative deepening (`No` proved at every shorter
/// nominal depth before adopting `Yes`); budget exhaustion leaves `mate_in`
/// as `None` (so downstream [`defender_uniqueness`] stays `Undetermined`).
pub fn analyze_line_budgeted(board: &Board, line: &[Move], plan: &AltBudgetPlan) -> LineAnalysis {
    analyze_line_impl(board, line, plan, None, None, None, None).0
}

/// Controlled form of [`analyze_line_budgeted`] that honours `plan.total_node_budget`,
/// `stop`, and `deadline` while running the full two-stage decider cascade
/// (including Stage 1/Stage 2/Stage 3 and REQ-002 futile-interposition collapse).
pub fn analyze_line_budgeted_controlled_with_usage(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (LineAnalysis, LineAnalysisUsage) {
    analyze_line_impl(board, line, plan, None, stop, None, deadline)
}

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
    let plan = AltBudgetPlan {
        default: PlyBudget {
            fast_nodes: per_query_budget,
            decider_multiplier: 1,
        },
        per_ply: Vec::new(),
        cascade: DeciderCascadeConfig::default(),
        total_node_budget: total_budget,
    };
    analyze_line_impl(
        board,
        line,
        &plan,
        Some(per_query_budget),
        None,
        stop,
        deadline,
    )
}

fn analyze_line_impl(
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
    per_query_combined_cap: Option<u64>,
    stop_arc: Option<Arc<AtomicBool>>,
    stop_ref: Option<&AtomicBool>,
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
    let stop_flag = stop_arc.as_deref().or(stop_ref);
    // Honour `plan.total_node_budget` strictly (including `Some(0)`) without
    // inflating small budgets above the caller's cap, and charge line
    // verification against the shared remaining budget.
    let mut line_ctl = Control::new(stop_flag, deadline, plan.total_node_budget);
    let line_ok = matches!(
        verify_line_modulo_controlled(board, line, board.turn, &mut line_ctl),
        Ok(true)
    );
    usage.line_verify_nodes = executed_nodes_from_step_control(&line_ctl, plan.total_node_budget);
    if !line_ok {
        return (
            LineAnalysis {
                line_valid: false,
                plies: Vec::new(),
            },
            usage,
        );
    }
    let mut remaining_total = plan
        .total_node_budget
        .map(|b| b.saturating_sub(usage.line_verify_nodes));
    let mut cascade =
        DeciderCascade::new_with_stop(plan.cascade, stop_arc.clone(), stop_ref, deadline);
    let mut positions = vec![board.clone()];
    for mv in line {
        let next = positions.last().expect("root board").apply(*mv);
        positions.push(next);
    }
    let mut plies = Vec::with_capacity(line.len());
    for i in 0..line.len() {
        let pos = &positions[i];
        let attacker = i.is_multiple_of(2);
        let (remaining_res, nom_used) = nominal_remaining_controlled(
            &positions,
            line,
            i,
            &mut remaining_total,
            stop_arc.as_deref().or(stop_ref),
            deadline,
        );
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
                        futile_interposition: false,
                        futile_undetermined: false,
                    })
                    .collect()
            } else {
                all_evasions(pos)
                    .into_iter()
                    .filter(|&mv| mv != line[i])
                    .map(|mv| {
                        let is_inter = interposition_kind(pos, mv) != InterpositionKind::None;
                        AlternativeVerdict {
                            mv,
                            verdict: Verdict::Unknown,
                            mate_in: None,
                            futile_interposition: false,
                            futile_undetermined: is_inter,
                        }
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
        let ply_budget = plan.budget_for(i + 1);
        let chosen_child = pos.apply(line[i]);
        let chosen_mate_in = {
            let (q_fast, mut q_pool, mut query_rem) = match per_query_combined_cap {
                Some(qcap) => {
                    let cap = remaining_total.map_or(qcap, |r| qcap.min(r));
                    (cap, cap, Some(cap))
                }
                None => (
                    ply_budget.fast_nodes,
                    ply_budget.decider_pool(),
                    remaining_total,
                ),
            };
            let before_rem = query_rem;
            let res = if attacker {
                nominal_min_mate_after_attacker(
                    &mut cascade,
                    &chosen_child,
                    remaining,
                    q_fast,
                    &mut q_pool,
                    &mut query_rem,
                    &mut usage.query_nodes,
                )
                .into_mate()
            } else {
                nominal_min_mate_after_defender(
                    &mut cascade,
                    &chosen_child,
                    remaining,
                    q_fast,
                    &mut q_pool,
                    &mut query_rem,
                    &mut usage.query_nodes,
                )
                .into_mate()
            };
            if let (Some(_), Some(before), Some(after)) =
                (per_query_combined_cap, before_rem, query_rem)
            {
                let spent = before.saturating_sub(after);
                if let Some(rem) = remaining_total.as_mut() {
                    *rem = rem.saturating_sub(spent);
                }
            } else {
                remaining_total = query_rem;
            }
            res
        };
        let mut alternatives = Vec::new();
        if attacker {
            let checks = checking_moves(pos);
            for &mv in &checks {
                if same_solution_r0_among_checks(pos, &checks, line[i], mv) {
                    continue;
                }
                let child = pos.apply(mv);
                let (q_fast, mut q_pool, mut query_rem) = match per_query_combined_cap {
                    Some(qcap) => {
                        let cap = remaining_total.map_or(qcap, |r| qcap.min(r));
                        (cap, cap, Some(cap))
                    }
                    None => (
                        ply_budget.fast_nodes,
                        ply_budget.decider_pool(),
                        remaining_total,
                    ),
                };
                let before_rem = query_rem;
                let fast_verdict = if cascade.is_cancelled() || query_rem == Some(0) {
                    FastVerdict::Unknown
                } else {
                    let eff_fast = query_rem.map_or(q_fast, |r| q_fast.min(r));
                    let mut ctx =
                        Ctx::new_controlled(eff_fast, cascade.stop_flag(), cascade.deadline);
                    let v = defender_fails_fast(&child, remaining, &mut ctx);
                    usage.query_nodes = usage.query_nodes.saturating_add(ctx.nodes);
                    if let Some(rem) = query_rem.as_mut() {
                        *rem = rem.saturating_sub(ctx.nodes);
                    }
                    v
                };
                let verdict = match fast_verdict {
                    FastVerdict::Yes => Verdict::Yes,
                    FastVerdict::NominalNo => Verdict::No,
                    FastVerdict::StrictOnlyNo | FastVerdict::Unknown => {
                        let sub_cap = query_rem.map_or(q_pool, |r| q_pool.min(r));
                        if sub_cap == 0 || cascade.is_cancelled() {
                            Verdict::Unknown
                        } else {
                            let mut sub_pool = sub_cap;
                            let mut dummy_fast = 0u64;
                            let v = decide_defender_node(
                                &mut cascade,
                                &child,
                                remaining,
                                q_fast,
                                &mut sub_pool,
                                &mut dummy_fast,
                            );
                            let used = sub_cap.saturating_sub(sub_pool);
                            q_pool = q_pool.saturating_sub(used);
                            usage.query_nodes = usage.query_nodes.saturating_add(used);
                            if let Some(rem) = query_rem.as_mut() {
                                *rem = rem.saturating_sub(used);
                            }
                            v
                        }
                    }
                };
                let mate_in = if verdict == Verdict::Yes {
                    nominal_min_mate_after_attacker(
                        &mut cascade,
                        &child,
                        remaining,
                        q_fast,
                        &mut q_pool,
                        &mut query_rem,
                        &mut usage.query_nodes,
                    )
                    .into_mate()
                } else {
                    None
                };
                if let (Some(_), Some(before), Some(after)) =
                    (per_query_combined_cap, before_rem, query_rem)
                {
                    let spent = before.saturating_sub(after);
                    if let Some(rem) = remaining_total.as_mut() {
                        *rem = rem.saturating_sub(spent);
                    }
                } else {
                    remaining_total = query_rem;
                }
                alternatives.push(AlternativeVerdict {
                    mv,
                    verdict,
                    mate_in,
                    futile_interposition: false,
                    futile_undetermined: false,
                });
            }
        } else {
            for mv in all_evasions(pos) {
                if mv == line[i] {
                    continue;
                }
                let child = pos.apply(mv);
                let (q_fast, mut q_pool, mut query_rem) = match per_query_combined_cap {
                    Some(qcap) => {
                        let cap = remaining_total.map_or(qcap, |r| qcap.min(r));
                        (cap, cap, Some(cap))
                    }
                    None => (
                        ply_budget.fast_nodes,
                        ply_budget.decider_pool(),
                        remaining_total,
                    ),
                };
                let before_rem = query_rem;
                let fast_verdict = if cascade.is_cancelled() || query_rem == Some(0) {
                    FastVerdict::Unknown
                } else {
                    let eff_fast = query_rem.map_or(q_fast, |r| q_fast.min(r));
                    let mut ctx =
                        Ctx::new_controlled(eff_fast, cascade.stop_flag(), cascade.deadline);
                    let v = attacker_mates_fast(&child, remaining, &mut ctx);
                    usage.query_nodes = usage.query_nodes.saturating_add(ctx.nodes);
                    if let Some(rem) = query_rem.as_mut() {
                        *rem = rem.saturating_sub(ctx.nodes);
                    }
                    v
                };
                let inter_kind = interposition_kind(pos, mv);
                let (verdict, futile_status) = match fast_verdict {
                    FastVerdict::Yes => {
                        let status = match inter_kind {
                            InterpositionKind::None => FutileStatus::NotFutile,
                            InterpositionKind::Drop => check_interposition_collapse(
                                &mut cascade,
                                &child,
                                mv.to,
                                remaining + 1,
                                q_fast,
                                &mut q_pool,
                                &mut query_rem,
                                &mut usage.query_nodes,
                            ),
                            InterpositionKind::Move => {
                                if has_checking_capture_on(&child, mv.to) {
                                    FutileStatus::Undetermined
                                } else {
                                    FutileStatus::NotFutile
                                }
                            }
                        };
                        (Verdict::Yes, status)
                    }
                    FastVerdict::NominalNo
                        if inter_kind == InterpositionKind::None
                            || (inter_kind == InterpositionKind::Move
                                && !has_checking_capture_on(&child, mv.to)) =>
                    {
                        (Verdict::No, FutileStatus::NotFutile)
                    }
                    _ => {
                        let sub_cap = query_rem.map_or(q_pool, |r| q_pool.min(r));
                        if sub_cap == 0 || cascade.is_cancelled() {
                            let status = match inter_kind {
                                InterpositionKind::None => FutileStatus::NotFutile,
                                InterpositionKind::Drop | InterpositionKind::Move => {
                                    FutileStatus::Undetermined
                                }
                            };
                            (Verdict::Unknown, status)
                        } else {
                            let mut sub_pool = sub_cap;
                            let res = decide_defence_alternative(
                                &mut cascade,
                                pos,
                                mv,
                                remaining + 1,
                                &mut sub_pool,
                            );
                            let used = sub_cap.saturating_sub(sub_pool);
                            q_pool = q_pool.saturating_sub(used);
                            usage.query_nodes = usage.query_nodes.saturating_add(used);
                            if let Some(rem) = query_rem.as_mut() {
                                *rem = rem.saturating_sub(used);
                            }
                            res
                        }
                    }
                };
                let futile_interposition = futile_status == FutileStatus::Futile;
                let mate_in = if verdict == Verdict::Yes {
                    match futile_status {
                        FutileStatus::Futile => nominal_min_mate_after_futile_interposition(
                            &mut cascade,
                            &child,
                            mv.to,
                            remaining + 1,
                            q_fast,
                            &mut q_pool,
                            &mut query_rem,
                            &mut usage.query_nodes,
                        ),
                        FutileStatus::NotFutile => nominal_min_mate_after_defender(
                            &mut cascade,
                            &child,
                            remaining,
                            q_fast,
                            &mut q_pool,
                            &mut query_rem,
                            &mut usage.query_nodes,
                        )
                        .into_mate(),
                        FutileStatus::Undetermined => None,
                    }
                } else {
                    None
                };
                if let (Some(_), Some(before), Some(after)) =
                    (per_query_combined_cap, before_rem, query_rem)
                {
                    let spent = before.saturating_sub(after);
                    if let Some(rem) = remaining_total.as_mut() {
                        *rem = rem.saturating_sub(spent);
                    }
                } else {
                    remaining_total = query_rem;
                }
                alternatives.push(AlternativeVerdict {
                    mv,
                    verdict,
                    mate_in,
                    futile_interposition,
                    futile_undetermined: futile_status == FutileStatus::Undetermined,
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

/// Composition-evaluation (mudaai-excluded) equal-length defender variations:
/// alternative defences proven `NotFutile` (`mv ∉ U(x)`) whose continuation
/// mate length equals the chosen defence's continuation `(ply, move)`.
///
/// This predicate depends on Predicate 2 ([`FutileStatus`]) and excludes both
/// [`FutileStatus::Futile`] and [`FutileStatus::Undetermined`]. It is kept
/// distinct from Predicate 1 (basic-model equal-length variation detection,
/// [`VariationClassificationReport::basic_equal_length_detection`]).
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
            if a.futile_status() != FutileStatus::NotFutile {
                continue;
            }
            if a.verdict == Verdict::Yes && a.mate_in == Some(chosen_len) {
                out.push((p.ply, a.mv));
            }
        }
    }
    out
}

/// Explicit alias for [`equal_length_variations`] emphasizing that this is the
/// composition-evaluation (mudaai-excluded) equal-length variation list rather
/// than basic-model detection ([`VariationClassificationReport::equal_length_branches`]).
pub fn composition_equal_length_variations(analysis: &LineAnalysis) -> Vec<(usize, Move)> {
    equal_length_variations(analysis)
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

    #[test]
    fn futile_interposition_length_returns_none_when_another_capture_is_undecided() {
        // Defender interposed P*1e against a 9e rook check; attacker has two
        // checking captures of 1e (9e1e rook and 1f1e pawn), each forcing a
        // 4-ply continuation (1d2d, 2e/1d check, 2d3c, S*3d) with no 2-ply mate.
        let after_inter = Board::from_sfen("9/5pppp/5p1pp/5p2k/R7p/5N2P/6N2/9/4K4 b PS 1").unwrap();
        let inter_to = Move::from_usi("P*1e").unwrap().to;
        let caps: Vec<Move> = checking_moves(&after_inter)
            .into_iter()
            .filter(|m| m.from.is_some() && m.to == inter_to)
            .collect();
        assert!(
            caps.len() >= 2,
            "precondition: need >= 2 checking captures of 1e, got {:?}",
            caps
        );

        // With plenty of budget, all captures are decided and the minimum is Some(4).
        let mut cascade = DeciderCascade::new(DeciderCascadeConfig::default(), None, None);
        let mut full_pool = 100_000u64;
        let mut full_rem = None;
        let mut full_nodes = 0u64;
        assert_eq!(
            nominal_min_mate_after_futile_interposition(
                &mut cascade,
                &after_inter,
                inter_to,
                4,
                100_000,
                &mut full_pool,
                &mut full_rem,
                &mut full_nodes,
            ),
            Some(4)
        );

        // Measure exact pool spent by the first capture alone (with fast_budget=0),
        // then run with exactly that pool so the first capture proves Mate(4)
        // while the next capture runs out of pool at limit=2 (Undecided). The
        // function must return None rather than an unproved Some(4).
        let mut probe_cascade = DeciderCascade::new(DeciderCascadeConfig::default(), None, None);
        let mut probe_pool = 100_000u64;
        let mut probe_rem = None;
        let mut probe_nodes = 0u64;
        let first_res = nominal_min_mate_after_attacker(
            &mut probe_cascade,
            &after_inter.apply(caps[0]),
            4,
            0,
            &mut probe_pool,
            &mut probe_rem,
            &mut probe_nodes,
        );
        assert_eq!(first_res, NominalLength::Mate(4));
        let first_spent = 100_000 - probe_pool;
        assert!(first_spent > 0);

        let mut starved_cascade = DeciderCascade::new(DeciderCascadeConfig::default(), None, None);
        let mut starved_pool = first_spent;
        let mut starved_rem = None;
        let mut starved_nodes = 0u64;
        assert_eq!(
            nominal_min_mate_after_futile_interposition(
                &mut starved_cascade,
                &after_inter,
                inter_to,
                4,
                0,
                &mut starved_pool,
                &mut starved_rem,
                &mut starved_nodes,
            ),
            None,
            "undecided sibling capture must prevent returning unproved Some(4)"
        );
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

/// Classify the composition-evaluation (mudaai-excluded) defender uniqueness
/// of `analysis` (Predicate 2 -> Predicate 4 input).
///
/// Unlike Predicate 1 ([`VariationClassificationReport::basic_equal_length_detection`],
/// which detects equal-length defences in the all-legal basic model without
/// futile-interposition exclusion), this function evaluates uniqueness in the
/// composition model using Predicate 2 ([`FutileStatus`]):
/// - `FutileStatus::Futile` alternatives are excluded from refuting uniqueness.
/// - `FutileStatus::Undetermined` alternatives keep uniqueness `Undetermined`
///   (unless another proven `NotFutile` equal-length variation already
///   established `NotUnique`).
/// - `Unique` is returned only when every defender ply was fully determined
///   (including `FutileStatus` and continuation length) and no `NotFutile`
///   equal-length variation exists.
/// - An invalid line proves nothing, so it returns `Undetermined`.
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
                Verdict::Yes => match a.futile_status() {
                    FutileStatus::Futile => continue,
                    FutileStatus::Undetermined => {
                        // Classification in U(x) is unresolved: this may be a
                        // futile interposition (excluded) or an ordinary
                        // equal-length variation (refuting uniqueness), so
                        // composition defender uniqueness stays undetermined.
                        saw_undetermined = true;
                        continue;
                    }
                    FutileStatus::NotFutile => match a.mate_in {
                        Some(n) if n == chosen_len => return DefenderUniqueness::NotUnique,
                        Some(_) => {}
                        None => saw_undetermined = true,
                    },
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

/// Explicit alias for [`defender_uniqueness`] emphasizing that it evaluates
/// composition-evaluation (mudaai-excluded) uniqueness, distinct from Predicate 1
/// ([`VariationClassificationReport::basic_equal_length_detection`]).
pub fn composition_defender_uniqueness(analysis: &LineAnalysis) -> DefenderUniqueness {
    defender_uniqueness(analysis)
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
            let desc = match (a.verdict, a.mate_in, a.futile_status()) {
                (Verdict::Yes, Some(n), _) if p.attacker => {
                    format!("also mates in {n} plies -- non-unique (余詰)")
                }
                (Verdict::Yes, Some(n), FutileStatus::Futile) => {
                    format!("futile interposition (mates in {n} plies after capture)")
                }
                (Verdict::Yes, None, FutileStatus::Futile) => {
                    "futile interposition (collapsed to 0 plies)".to_string()
                }
                (Verdict::Yes, _, FutileStatus::Undetermined) => {
                    "interposition also mates -- futile collapse undetermined".to_string()
                }
                (Verdict::Yes, Some(n), FutileStatus::NotFutile) => {
                    format!("also mates in {n} plies -- variation (変化)")
                }
                (Verdict::Yes, None, FutileStatus::NotFutile) => {
                    "also mates -- non-unique/variation".to_string()
                }
                (Verdict::No, _, _) => "rejected: no mate within the nominal length".to_string(),
                (Verdict::Unknown, _, _) => "unknown (budget exhausted)".to_string(),
            };
            let _ = writeln!(out, "  alt {}: {desc}", a.mv.to_usi());
        }
    }
    out
}

// =====================================================================
// Issue #220 / #222 §3: Variation Classification (変長・変別・変同・変化内別詰)
// ============================================================================

/// Counting model used to evaluate continuation `(n, r)` values (#222 §2 / §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CountingModel {
    /// Basic model (#222 §2): every legal move counts as 1 ply (no futile-interposition exclusion).
    #[default]
    BasicAllLegal,
    /// Branch-exclusion mudaai model (#222 §4).
    MudaaiBranchExclusion,
    /// Zero-cost mudaai model (#222 §4).
    MudaaiZeroCost,
}

impl CountingModel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BasicAllLegal => "basic-all-legal@issue222-sec2",
            Self::MudaaiBranchExclusion => "mudaai-branch-exclusion@issue222-sec4",
            Self::MudaaiZeroCost => "mudaai-zero-cost@issue222-sec4",
        }
    }
}

/// 5-way classification of a defender alternative `m_D` at a composed-line
/// defender state `y` (#222 §3), plus `Undetermined` when evaluation did not
/// close within budget (#220 requirement 4).
///
/// Always compared against the presented composed line's total length `N`
/// (`(N, 1)` and `(N, 0)`), never against `V(y)` (which would miss `変長`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefenderBranchKind {
    /// `E = ∞`: defender escapes forced mate (作意不成立・逃れ).
    Escape,
    /// `(N, 1) < E < ∞`: variable-length defence (変長).
    Hencho {
        /// Whether the attacker still holds surplus pieces at mate (`b_D`).
        surplus: bool,
        /// Whether the variation is exactly 2 plies longer (`p + n_D == N + 2`, 2手長).
        two_ply_longer: bool,
    },
    /// `E = (N, 1)`: equal-length no-surplus variation (変同).
    Hendo {
        /// True when `y` is the final defender reply on the composed line (`p == N - 2`).
        is_final_composed_reply: bool,
        /// Whether the optimal remaining length at `y` is 2 plies (`d(y) == 2`),
        /// `None` if `d(y)` could not be determined.
        optimal_remaining_two: Option<bool>,
    },
    /// `E = (N, 0)`: equal-length variation with surplus attacker hand (同手数駒余り).
    SameLengthSurplus,
    /// `E < (N, 0)`: strictly shorter variation (短手数変化).
    ShortVariation {
        /// Whether the attacker still holds surplus pieces at mate (`b_D`).
        surplus: bool,
    },
    /// Evaluation did not complete within resource limits (未確定).
    Undetermined,
}

impl DefenderBranchKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Escape => "escape",
            Self::Hencho { .. } => "hencho",
            Self::Hendo { .. } => "hendo",
            Self::SameLengthSurplus => "same_length_surplus",
            Self::ShortVariation { .. } => "short_variation",
            Self::Undetermined => "undetermined",
        }
    }
}

/// Classification and witness evidence for one defender alternative `m_D`
/// at ply `branch_ply + 1` (after `branch_ply` plies from the root).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefenderBranchClassification {
    /// Number of plies already played from the root to reach defender state `y` (`p`).
    pub branch_ply: usize,
    /// Alternative defender move `m_D`.
    pub reply: Move,
    /// Composed-line defender move `m_α` at the same state `y`.
    pub composed_reply: Move,
    /// Presented composed-line total length `N` used as the comparison baseline.
    pub composed_total_plies: usize,
    /// Root-referenced `(n, r)` evaluation `E = p ⊕ v_y(m_D)` when proven.
    pub eval: Option<crate::proof::MateValue>,
    /// Five-way classification (or `Undetermined`).
    pub kind: DefenderBranchKind,
    /// Witness mating line starting from `x_1 = y.apply(m_D)` (empty for `Escape`/`Undetermined`).
    pub witness_line: Vec<Move>,
    /// Attacker's hand at the mating leaf of `witness_line` (for surplus evidence).
    pub terminal_attacker_hand: Option<[u8; 7]>,
}

/// Exceedance sub-attribute for `変別` (#222 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HenbetsuExceedance {
    /// `E = (N, 1)`: equal length to composed line with no surplus hand (同手数・駒余らず).
    EqualLengthNoSurplus,
    /// `(N, 1) < E < ∞`: strictly longer than composed line (作意超え長手数).
    LongerThanComposed {
        /// Whether the attacker holds surplus pieces at the mating leaf.
        surplus: bool,
    },
}

/// Level 1 of #222 §3: `変化内別詰` (`|C(x) / ~_x| >= 2` at an attacker state `x`
/// reached by mutually optimal play from `x_1 = y.apply(m_D)` where `E_p(y, m_D) < (N, 1)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InVariationAltMate {
    /// Number of plies from root to defender branch state `y` (`p`).
    pub branch_ply: usize,
    /// Defender alternative `m_D` with `E_p(y, m_D) < (N, 1)`.
    pub defender_reply: Move,
    /// Plies elapsed from `y` to attacker state `x` (`Δ >= 1`).
    pub delta_from_branch: usize,
    /// Optimal play moves from `x_1` to `x` (length `Δ - 1`).
    pub prefix_from_reply: Vec<Move>,
    /// Optimal attacker move `m* ∈ O(x)`.
    pub optimal_move: Move,
    /// Optimal `(n, r)` value `V(x)` at `x`.
    pub optimal_value: crate::proof::MateValue,
    /// Non-equivalent mating move `m ∈ C(x)` (`m ≁_x m*`).
    pub alt_move: Move,
    /// `(n, r)` value `v_x(m)` after choosing `alt_move`.
    pub alt_value: crate::proof::MateValue,
    /// Root-referenced value `(p + Δ) ⊕ v_x(m)`.
    pub alt_eval_from_root: crate::proof::MateValue,
    /// Witness mating line starting with `alt_move`.
    pub alt_witness_line: Vec<Move>,
    /// Attacker's hand at the mating leaf of `alt_witness_line`.
    pub alt_terminal_attacker_hand: [u8; 7],
}

/// Level 3 of #222 §3: `1回逸脱変別` (practical sufficient condition for `変別`):
/// at an attacker state `x` (`Δ >= 1` from `y`) on mutually optimal play from `x_1`,
/// choosing one non-optimal mating move `m ∈ C(x) \ O(x)` followed by mutually
/// optimal play yields `V(x) < v_x(m) < ∞` and `(N, 1) <= (p + Δ) ⊕ v_x(m) < ∞`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OneStepHenbetsu {
    /// Number of plies from root to defender branch state `y` (`p`).
    pub branch_ply: usize,
    /// Defender alternative `m_D` with `E_p(y, m_D) < (N, 1)`.
    pub defender_reply: Move,
    /// Plies elapsed from `y` to attacker state `x` (`Δ >= 1`).
    pub delta_from_branch: usize,
    /// Optimal play moves from `x_1` to `x` (length `Δ - 1`).
    pub prefix_from_reply: Vec<Move>,
    /// Optimal attacker move `m* ∈ O(x)`.
    pub optimal_move: Move,
    /// Optimal `(n, r)` value `V(x)` at `x`.
    pub optimal_value: crate::proof::MateValue,
    /// Non-optimal mating move `m ∈ C(x) \ O(x)`.
    pub deviating_move: Move,
    /// `(n, r)` value `v_x(m)`.
    pub deviating_value: crate::proof::MateValue,
    /// Root-referenced value `E = (p + Δ) ⊕ v_x(m) >= (N, 1)`.
    pub eval_from_root: crate::proof::MateValue,
    /// Presented composed-line total length `N`.
    pub composed_total_plies: usize,
    /// Whether `E == (N, 1)` or `(N, 1) < E < ∞`.
    pub exceedance: HenbetsuExceedance,
    /// Witness mating line starting with `deviating_move`.
    pub witness_line: Vec<Move>,
    /// Attacker's hand at the mating leaf of `witness_line`.
    pub terminal_attacker_hand: [u8; 7],
}

/// Level 2 of #222 §3: status of general `変別` (existence of a finite forced-mate
/// attacker strategy `σ` rooted at `x_1` with `(N, 1) <= (p + 1) ⊕ V_σ < ∞`).
///
/// Because checking only 1-step deviations is a sufficient condition, failing to
/// find a 1-step deviation MUST report `Unknown`, never "absent".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneralHenbetsuStatus {
    /// Proven to exist (e.g. witnessed by at least one `OneStepHenbetsu`).
    ProvenExists,
    /// Not proven (either only 1-step deviations were checked with no hit, or
    /// resource limits prevented exhaustive evaluation). Never claims absence.
    Unknown,
}

impl GeneralHenbetsuStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProvenExists => "proven_exists",
            Self::Unknown => "unknown",
        }
    }
}

/// Predicate 1 (Issue #257 / #222 §2・§3): basic-model equal-length defender
/// variation detection (`CountingModel::BasicAllLegal`).
///
/// Detects whether any legal defence mates in the same total ply count `N` as
/// the presented composed line (`Hendo` `E = (N, 1)` or `SameLengthSurplus`
/// `E = (N, 0)`) in the all-legal basic model, with **no futile-interposition
/// exclusion** (`U(x)`).
///
/// This is strictly a detection fact in the basic model and is kept separate
/// from Predicate 2 ([`FutileStatus`]) and Predicate 4
/// (`crate::check::Defect::NonLimitedDefence` / `Completeness`). In
/// particular, `Detected` here MUST NOT by itself confirm a composition defect
/// when futile-interposition status is `Undetermined` or `Futile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasicEqualLengthDetection {
    /// Proven absence of any equal-length defence in the basic model
    /// (`BasicAllLegal`).
    NotDetected,
    /// At least one legal defence provably mates in the same total ply count `N`
    /// in the basic model (`Hendo` or `SameLengthSurplus`), without futile
    /// exclusion. Once proven, `Detected` is preserved even when other
    /// defender branches remain `Undetermined` or `inspection_completed == false`
    /// (exploration completion state is tracked separately via
    /// [`VariationClassificationReport::inspection_completed`] /
    /// [`VariationClassificationReport::all_defender_branches_determined`]).
    Detected,
    /// Basic-model detection could not be concluded (invalid line under
    /// `BasicAllLegal`, unsupported counting model, or no equal-length branch
    /// found while `!inspection_completed` or at least one defender branch
    /// stayed `Undetermined`).
    Undetermined,
}

impl BasicEqualLengthDetection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotDetected => "not_detected",
            Self::Detected => "detected",
            Self::Undetermined => "undetermined",
        }
    }
}

/// Complete variation-classification report for a composed line (#220 / #222 §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariationClassificationReport {
    /// Counting model applied (default: `CountingModel::BasicAllLegal`, #222 §2).
    pub counting_model: CountingModel,
    /// Versioned composition convention ruleset `R` applied.
    pub ruleset: crate::convention::ConventionRuleset,
    /// Presented composed-line total length `N`.
    pub composed_total_plies: usize,
    /// Whether the presented line itself is valid under `counting_model`.
    ///
    /// Under [`CountingModel::BasicAllLegal`], the line must be non-empty,
    /// legal at every ply, and end in strict checkmate (`is_mated`) with the
    /// defender to move (mudaai-filtered nominal endings are rejected).
    pub line_valid: bool,
    /// Whether `counting_model` is supported by the variation classifier
    /// (currently `true` only for [`CountingModel::BasicAllLegal`]).
    pub model_supported: bool,
    /// Whether Phase 1 defender-branch inspection actually ran to completion
    /// under a supported counting model with positive budgets.
    ///
    /// Prevents vacuous "all determined" verdicts on zero-alternative-reply
    /// lines (e.g. 1-ply mates) when the model is unsupported or budgets are 0.
    pub inspection_completed: bool,
    /// Five-way classification of every defender alternative along the line.
    pub defender_branches: Vec<DefenderBranchClassification>,
    /// Level 1: `変化内別詰` detections (`|C(x) / ~_x| >= 2`).
    pub in_variation_alt_mates: Vec<InVariationAltMate>,
    /// Level 3: `1回逸脱変別` detections (practical sufficient condition).
    pub one_step_henbetsu: Vec<OneStepHenbetsu>,
    /// Level 2: general `変別` status (`ProvenExists` or `Unknown`).
    pub general_henbetsu: GeneralHenbetsuStatus,
    /// Number of attacker candidate checks along representative optimal lines
    /// of short variations (`E < (N, 1)`) that stayed undetermined (Phase 2).
    ///
    /// Distinct from the 5-way defender-branch classification
    /// (`undetermined_defender_branches().len()`): this counter can be positive
    /// even when `all_defender_branches_determined()` is `true`.
    pub undetermined_in_variation_attacker_checks: usize,
}

impl VariationClassificationReport {
    pub fn hencho_branches(&self) -> Vec<&DefenderBranchClassification> {
        self.defender_branches
            .iter()
            .filter(|b| matches!(b.kind, DefenderBranchKind::Hencho { .. }))
            .collect()
    }

    pub fn hendo_branches(&self) -> Vec<&DefenderBranchClassification> {
        self.defender_branches
            .iter()
            .filter(|b| matches!(b.kind, DefenderBranchKind::Hendo { .. }))
            .collect()
    }

    /// Predicate 1 helper: all equal-length defender branches in the basic
    /// model (`Hendo` `E = (N, 1)` or `SameLengthSurplus` `E = (N, 0)`),
    /// without futile-interposition exclusion.
    pub fn equal_length_branches(&self) -> Vec<&DefenderBranchClassification> {
        self.defender_branches
            .iter()
            .filter(|b| {
                matches!(
                    b.kind,
                    DefenderBranchKind::Hendo { .. } | DefenderBranchKind::SameLengthSurplus
                )
            })
            .collect()
    }

    /// Predicate 1 (Issue #257 / #258 / #222 §2・§3): basic-model equal-length
    /// defender variation detection (`CountingModel::BasicAllLegal`), with NO
    /// futile-interposition exclusion.
    ///
    /// Separates existential proof (`Detected`), universal absence
    /// (`NotDetected`), and exploration completion state
    /// (`inspection_completed` / `all_defender_branches_determined`):
    /// - Returns `Undetermined` if `!line_valid` or `!model_supported`.
    /// - Returns `Detected` if at least one `Hendo` or `SameLengthSurplus`
    ///   branch was proven — even if other defender branches remain
    ///   `Undetermined` or `!inspection_completed` (an already-proven
    ///   existential witness is never downgraded by incomplete search
    ///   elsewhere).
    /// - Returns `Undetermined` if no equal-length branch was found and
    ///   (`!inspection_completed` or any defender branch stayed `Undetermined`).
    /// - Returns `NotDetected` otherwise.
    pub fn basic_equal_length_detection(&self) -> BasicEqualLengthDetection {
        if !self.line_valid || !self.model_supported {
            return BasicEqualLengthDetection::Undetermined;
        }
        if !self.equal_length_branches().is_empty() {
            return BasicEqualLengthDetection::Detected;
        }
        if !self.inspection_completed || !self.undetermined_defender_branches().is_empty() {
            return BasicEqualLengthDetection::Undetermined;
        }
        BasicEqualLengthDetection::NotDetected
    }

    pub fn same_length_surplus_branches(&self) -> Vec<&DefenderBranchClassification> {
        self.defender_branches
            .iter()
            .filter(|b| matches!(b.kind, DefenderBranchKind::SameLengthSurplus))
            .collect()
    }

    pub fn short_variation_branches(&self) -> Vec<&DefenderBranchClassification> {
        self.defender_branches
            .iter()
            .filter(|b| matches!(b.kind, DefenderBranchKind::ShortVariation { .. }))
            .collect()
    }

    pub fn escape_branches(&self) -> Vec<&DefenderBranchClassification> {
        self.defender_branches
            .iter()
            .filter(|b| matches!(b.kind, DefenderBranchKind::Escape))
            .collect()
    }

    pub fn undetermined_defender_branches(&self) -> Vec<&DefenderBranchClassification> {
        self.defender_branches
            .iter()
            .filter(|b| matches!(b.kind, DefenderBranchKind::Undetermined))
            .collect()
    }

    /// True iff the line is valid under `counting_model`, the counting model is
    /// supported, defender-branch inspection actually ran to completion with
    /// positive budgets, and no defender alternative remained `Undetermined`.
    pub fn all_defender_branches_determined(&self) -> bool {
        self.line_valid
            && self.model_supported
            && self.inspection_completed
            && !self
                .defender_branches
                .iter()
                .any(|b| matches!(b.kind, DefenderBranchKind::Undetermined))
    }
}

#[derive(Clone)]
enum NrEvalOutcome {
    Exact {
        value: crate::proof::MateValue,
        pv: Vec<Move>,
        terminal_hand: [u8; 7],
    },
    NoMate,
    Unknown,
}

/// Safe maximum ply depth for recursive `(n, r)` evaluation so debug builds
/// with a 2 MiB thread stack never risk stack overflow on deep non-minimal
/// covering proofs. Deeper subtrees conservatively stay `Unknown`.
const MAX_NR_EVAL_PLIES: usize = 63;

fn reconstruct_nr_pv(
    board: &Board,
    attacker: crate::piece::Color,
    val: crate::proof::MateValue,
    exact_memo: &HashMap<crate::proof::ExactBoardKey, (crate::proof::MateValue, Vec<Move>)>,
) -> Option<(Vec<Move>, [u8; 7])> {
    let mut pv = Vec::with_capacity(val.plies);
    let mut cur = board.clone();
    while pv.len() < val.plies {
        let (_, moves) = exact_memo.get(&crate::proof::ExactBoardKey::from_board(&cur))?;
        let &mv = moves.first()?;
        pv.push(mv);
        cur = cur.apply(mv);
    }
    if pv.len() == val.plies
        && cur.turn == attacker.opp()
        && is_mated(&cur)
        && crate::proof::MateValue::terminal(&cur, attacker).no_surplus == val.no_surplus
    {
        Some((pv, *cur.hand(attacker)))
    } else {
        None
    }
}

/// Shared control for variation classification: an optional cumulative
/// executed-node budget plus cancellation/deadline, propagated into every
/// df-pn probe, proof-DAG verification, and `(n, r)` evaluation so the
/// classification never runs outside the caller's budget contract.
/// Exhaustion/cancellation leaves the affected classification
/// `Undetermined`/`Unknown`; already-determined results are kept.
#[derive(Clone, Default)]
struct ClassifyControl {
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    /// Remaining shared executed-node budget (`None` = unbounded).
    remaining: Option<u64>,
    /// Executed nodes charged against `remaining` so far.
    used: u64,
    /// Live cumulative executed-node counter shared across the worker-thread
    /// boundary so budget spent before a worker panic is never lost.
    shared_used: Arc<AtomicU64>,
}

impl ClassifyControl {
    fn cancelled(&self) -> bool {
        is_cancelled_raw(self.stop.as_deref(), self.deadline)
    }

    /// Record executed nodes into the live cross-thread counter so budget
    /// consumption remains visible if the worker thread panics mid-run.
    fn note_live_used(&self, spent: u64) {
        self.shared_used.fetch_add(spent, Ordering::AcqRel);
    }

    /// Reserve up to `cap` nodes from the shared budget for one phase.
    fn take_phase(&mut self, cap: u64) -> u64 {
        match self.remaining {
            Some(rem) => cap.min(rem),
            None => cap,
        }
    }

    /// Charge a finished phase: `granted - leftover` executed nodes.
    fn charge_phase(&mut self, granted: u64, leftover: u64) {
        let spent = granted.saturating_sub(leftover);
        self.used = self.used.saturating_add(spent);
        if let Some(rem) = self.remaining.as_mut() {
            *rem = rem.saturating_sub(spent);
        }
    }
}

/// Evaluate an attacker-to-move position under #222 §2 (`BasicAllLegal`) to get
/// its exact `(n, r)` value, mutually optimal witness PV, and terminal hand.
#[allow(clippy::too_many_arguments)]
fn evaluate_attacker_nr(
    board: &Board,
    attacker: crate::piece::Color,
    per_probe_limit: u64,
    remaining_nodes: &mut u64,
    nr_budget: u64,
    solver: &mut crate::dfpn::DfpnSolver,
    cache: &mut HashMap<crate::proof::ExactBoardKey, NrEvalOutcome>,
    control: &ClassifyControl,
) -> NrEvalOutcome {
    if per_probe_limit == 0 || nr_budget == 0 || control.cancelled() {
        return NrEvalOutcome::Unknown;
    }
    let key = crate::proof::ExactBoardKey::from_board(board);
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let checks = checking_moves(board);
    if checks.is_empty() {
        cache.insert(key, NrEvalOutcome::NoMate);
        return NrEvalOutcome::NoMate;
    }
    // Fast 1-ply mate check before running df-pn.
    let mut mate1_best: Option<(crate::proof::MateValue, Move, [u8; 7])> = None;
    for &mv in &checks {
        let child = board.apply(mv);
        if is_mated(&child) {
            let val = crate::proof::MateValue::terminal(&child, attacker).add_plies(1);
            if mate1_best.as_ref().is_none_or(|(b, _, _)| val < *b) {
                mate1_best = Some((val, mv, *child.hand(attacker)));
            }
        }
    }
    if let Some((value, mv, terminal_hand)) = mate1_best {
        let out = NrEvalOutcome::Exact {
            value,
            pv: vec![mv],
            terminal_hand,
        };
        cache.insert(key, out.clone());
        return out;
    }
    if *remaining_nodes == 0 || control.cancelled() {
        return NrEvalOutcome::Unknown;
    }
    let probe_budget = (*remaining_nodes).min(per_probe_limit);
    solver.set_visit_budget(probe_budget);
    let mut probe_ctl = Control::new(
        control.stop.as_deref(),
        control.deadline,
        Some(probe_budget),
    );
    let outcome = match solver.solve_controlled(board, &mut probe_ctl) {
        crate::dfpn::DfpnResult::NoMate { .. } => {
            let used = executed_nodes_from_step_control(&probe_ctl, Some(probe_budget));
            *remaining_nodes = remaining_nodes.saturating_sub(used);
            control.note_live_used(used);
            NrEvalOutcome::NoMate
        }
        crate::dfpn::DfpnResult::Unknown { .. } => {
            let used = executed_nodes_from_step_control(&probe_ctl, Some(probe_budget));
            *remaining_nodes = remaining_nodes.saturating_sub(used);
            control.note_live_used(used);
            NrEvalOutcome::Unknown
        }
        crate::dfpn::DfpnResult::Mate { .. } => {
            let used = executed_nodes_from_step_control(&probe_ctl, Some(probe_budget));
            *remaining_nodes = remaining_nodes.saturating_sub(used);
            control.note_live_used(used);
            if *remaining_nodes == 0 || control.cancelled() {
                return NrEvalOutcome::Unknown;
            }
            let Some(proven_plies) = solver.last_proven_upper_bound() else {
                return NrEvalOutcome::Unknown;
            };
            if proven_plies > MAX_NR_EVAL_PLIES {
                return NrEvalOutcome::Unknown;
            }
            // The `(n, r)` evaluation draws from the same shared pool:
            // its node cap is the smaller of the per-probe `nr_budget`
            // and what the phase pool has left, and its executed nodes
            // are charged back to the pool.
            let nr_cap = nr_budget.min(*remaining_nodes);
            if nr_cap == 0 || control.cancelled() {
                return NrEvalOutcome::Unknown;
            }
            let mut ctl = Control::new(control.stop.as_deref(), control.deadline, Some(nr_cap));
            let mut exact_memo: HashMap<
                crate::proof::ExactBoardKey,
                (crate::proof::MateValue, Vec<Move>),
            > = HashMap::new();
            let mut none_memo: HashMap<(crate::proof::ExactBoardKey, usize), ()> = HashMap::new();
            let mut work = board.clone();
            let eval_res = crate::derive::eval_nr_rec(
                &mut work,
                attacker,
                proven_plies,
                &mut ctl,
                &mut exact_memo,
                &mut none_memo,
            );
            let nr_used = executed_nodes_from_step_control(&ctl, Some(nr_cap));
            *remaining_nodes = remaining_nodes.saturating_sub(nr_used);
            control.note_live_used(nr_used);
            let Ok(Some(val)) = eval_res else {
                return NrEvalOutcome::Unknown;
            };
            match reconstruct_nr_pv(board, attacker, val, &exact_memo) {
                Some((pv, terminal_hand)) => NrEvalOutcome::Exact {
                    value: val,
                    pv,
                    terminal_hand,
                },
                None => NrEvalOutcome::Unknown,
            }
        }
    };
    if !matches!(outcome, NrEvalOutcome::Unknown) {
        cache.insert(key, outcome.clone());
    }
    outcome
}

/// Evaluate a defender-to-move (in-check) position under #222 §2 (`BasicAllLegal`).
#[allow(clippy::too_many_arguments)]
fn evaluate_defender_nr(
    board: &Board,
    attacker: crate::piece::Color,
    per_probe_limit: u64,
    remaining_nodes: &mut u64,
    nr_budget: u64,
    solver: &mut crate::dfpn::DfpnSolver,
    cache: &mut HashMap<crate::proof::ExactBoardKey, NrEvalOutcome>,
    control: &ClassifyControl,
) -> NrEvalOutcome {
    if control.cancelled() {
        return NrEvalOutcome::Unknown;
    }
    if is_mated(board) {
        return NrEvalOutcome::Exact {
            value: crate::proof::MateValue::terminal(board, attacker),
            pv: Vec::new(),
            terminal_hand: *board.hand(attacker),
        };
    }
    if per_probe_limit == 0 || nr_budget == 0 {
        return NrEvalOutcome::Unknown;
    }
    if !crate::movegen::in_check(board, board.turn) {
        return NrEvalOutcome::NoMate;
    }
    let evasions = crate::derive::defend_moves_sorted(board);
    if evasions.is_empty() {
        return NrEvalOutcome::Exact {
            value: crate::proof::MateValue::terminal(board, attacker),
            pv: Vec::new(),
            terminal_hand: *board.hand(attacker),
        };
    }
    // 0-node fast-refute pre-pass: if any defender evasion leaves the
    // attacker with no checking move (or already cached as `NoMate`), return
    // `NoMate` before spending DFPN budget on earlier evasions.
    let mut pending: Vec<(Move, Board)> = Vec::with_capacity(evasions.len());
    for d in evasions {
        if control.cancelled() {
            return NrEvalOutcome::Unknown;
        }
        let child = board.apply(d);
        let key = crate::proof::ExactBoardKey::from_board(&child);
        if let Some(NrEvalOutcome::NoMate) = cache.get(&key) {
            return NrEvalOutcome::NoMate;
        }
        if checking_moves(&child).is_empty() {
            cache.insert(key, NrEvalOutcome::NoMate);
            return NrEvalOutcome::NoMate;
        }
        pending.push((d, child));
    }
    let mut best: Option<(crate::proof::MateValue, Vec<Move>, [u8; 7])> = None;
    for (d, child) in pending {
        if control.cancelled() {
            return NrEvalOutcome::Unknown;
        }
        match evaluate_attacker_nr(
            &child,
            attacker,
            per_probe_limit,
            remaining_nodes,
            nr_budget,
            solver,
            cache,
            control,
        ) {
            NrEvalOutcome::NoMate => return NrEvalOutcome::NoMate,
            NrEvalOutcome::Unknown => return NrEvalOutcome::Unknown,
            NrEvalOutcome::Exact {
                value,
                pv,
                terminal_hand,
            } => {
                let cand = value.add_plies(1);
                if best.as_ref().is_none_or(|(b_val, _, _)| cand > *b_val) {
                    let mut full_pv = Vec::with_capacity(pv.len() + 1);
                    full_pv.push(d);
                    full_pv.extend(pv);
                    best = Some((cand, full_pv, terminal_hand));
                }
            }
        }
    }
    match best {
        Some((value, pv, terminal_hand)) => NrEvalOutcome::Exact {
            value,
            pv,
            terminal_hand,
        },
        None => NrEvalOutcome::NoMate,
    }
}

/// Classify defender branches (`変長`・`変同`・`同手数駒余り`・`短手数変化`・`逃れ`)
/// and variation-internal alternative mates / `変別` under the default basic model
/// (`CountingModel::BasicAllLegal`, #222 §2/§3) and `ConventionRuleset::DEFAULT`.
pub fn classify_variations(
    board: &Board,
    line: &[Move],
    node_limit: u64,
    nr_budget: u64,
) -> VariationClassificationReport {
    classify_variations_with_options(
        board,
        line,
        node_limit,
        nr_budget,
        CountingModel::BasicAllLegal,
        &crate::convention::ConventionRuleset::DEFAULT,
    )
}

/// [`classify_variations`] with explicit [`CountingModel`] and [`ConventionRuleset`].
pub fn classify_variations_with_options(
    board: &Board,
    line: &[Move],
    node_limit: u64,
    nr_budget: u64,
    counting_model: CountingModel,
    ruleset: &crate::convention::ConventionRuleset,
) -> VariationClassificationReport {
    classify_variations_controlled_with_usage(
        board,
        line,
        node_limit,
        nr_budget,
        counting_model,
        ruleset,
        None,
        None,
        None,
    )
    .0
}

fn finish_classify_worker_join(
    join_result: std::thread::Result<(VariationClassificationReport, u64)>,
    shared_used: &AtomicU64,
    counting_model: CountingModel,
    ruleset: &crate::convention::ConventionRuleset,
    composed_total_plies: usize,
    total_budget: Option<u64>,
) -> (VariationClassificationReport, u64) {
    match join_result {
        Ok(report) => report,
        Err(_) => {
            // Worker panicked after potentially consuming search nodes:
            // never fall back to a fresh uncharged run on the caller thread
            // (which would lose spent budget and could exceed `total_budget`).
            // Return a conservative undetermined report and bill the full
            // bounded cap (since in-flight nodes before panic cannot be
            // recovered) or the live recorded usage when unbounded.
            let recorded = shared_used.load(Ordering::Acquire);
            let charged = total_budget.unwrap_or(recorded);
            (
                VariationClassificationReport {
                    counting_model,
                    ruleset: *ruleset,
                    composed_total_plies,
                    line_valid: false,
                    model_supported: counting_model == CountingModel::BasicAllLegal,
                    inspection_completed: false,
                    defender_branches: Vec::new(),
                    in_variation_alt_mates: Vec::new(),
                    one_step_henbetsu: Vec::new(),
                    general_henbetsu: GeneralHenbetsuStatus::Unknown,
                    undetermined_in_variation_attacker_checks: 0,
                },
                charged,
            )
        }
    }
}

/// Controlled form of [`classify_variations_with_options`]: the whole
/// classification (both phases, every df-pn probe, proof-DAG verification,
/// and `(n, r)` evaluation) draws from the shared cumulative executed-node
/// budget `total_budget` and honours `stop`/`deadline`, including across
/// the worker-thread boundary. Budget exhaustion, cancellation, or
/// deadline arrival leaves not-yet-determined branches `Undetermined`
/// (and `inspection_completed == false`) while keeping already-determined
/// results. Returns the report and the executed nodes charged against
/// `total_budget` (`<= total_budget` when it is `Some`).
#[allow(clippy::too_many_arguments)]
pub fn classify_variations_controlled_with_usage(
    board: &Board,
    line: &[Move],
    node_limit: u64,
    nr_budget: u64,
    counting_model: CountingModel,
    ruleset: &crate::convention::ConventionRuleset,
    total_budget: Option<u64>,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
) -> (VariationClassificationReport, u64) {
    let control = ClassifyControl {
        stop,
        deadline,
        remaining: total_budget,
        used: 0,
        shared_used: Arc::new(AtomicU64::new(0)),
    };
    // Run active df-pn classification on a 16 MiB stack so callers on small
    // threads (e.g. Rust's default 2 MiB test threads in debug builds) never
    // hit stack overflow on deep corridor variations. The shared control
    // (budget, stop flag, deadline) moves into the worker thread so
    // cancellation and the budget cap apply there too.
    if node_limit > 0
        && nr_budget > 0
        && counting_model == CountingModel::BasicAllLegal
        && total_budget != Some(0)
        && !control.cancelled()
    {
        let board_owned = board.clone();
        let line_owned = line.to_vec();
        let ruleset_copy = *ruleset;
        let shared_used = Arc::clone(&control.shared_used);
        let control_owned = control.clone();
        if let Ok(handle) = std::thread::Builder::new()
            .name("classify-variations".to_string())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                classify_variations_inner(
                    &board_owned,
                    &line_owned,
                    node_limit,
                    nr_budget,
                    counting_model,
                    &ruleset_copy,
                    control_owned,
                )
            })
        {
            return finish_classify_worker_join(
                handle.join(),
                &shared_used,
                counting_model,
                ruleset,
                line.len(),
                total_budget,
            );
        }
    }
    classify_variations_inner(
        board,
        line,
        node_limit,
        nr_budget,
        counting_model,
        ruleset,
        control,
    )
}

/// Strict all-legal line verification for [`CountingModel::BasicAllLegal`] (#222 §2):
/// non-empty, every attacker move is a legal checking move, every defender move
/// is legal, and the final position has the defender to move in strict checkmate
/// (`is_mated`). Lines ending only in mate modulo mudaai are rejected so a
/// shorter nominal length can never be adopted as the basic-model baseline `N`.
fn verify_line_strict(board: &Board, line: &[Move], attacker: crate::piece::Color) -> bool {
    if line.is_empty() {
        return false;
    }
    let mut cur = board.clone();
    for mv in line {
        let legal = if cur.turn == attacker {
            checking_moves(&cur)
        } else {
            crate::movegen::legal_moves(&cur)
        };
        if !legal.contains(mv) {
            return false;
        }
        cur = cur.apply(*mv);
    }
    cur.turn == attacker.opp() && is_mated(&cur)
}

fn classify_variations_inner(
    board: &Board,
    line: &[Move],
    node_limit: u64,
    nr_budget: u64,
    counting_model: CountingModel,
    ruleset: &crate::convention::ConventionRuleset,
    mut control: ClassifyControl,
) -> (VariationClassificationReport, u64) {
    let composed_total_plies = line.len();
    let attacker = board.turn;
    let model_supported = counting_model == CountingModel::BasicAllLegal;
    let line_valid = if model_supported {
        verify_line_strict(board, line, attacker)
    } else {
        let mut ctl = Control::new(control.stop.as_deref(), control.deadline, control.remaining);
        let ok = matches!(
            verify_line_modulo_controlled(board, line, attacker, &mut ctl),
            Ok(true)
        );
        let used = executed_nodes_from_step_control(&ctl, control.remaining);
        control.used = control.used.saturating_add(used);
        if let Some(rem) = control.remaining.as_mut() {
            *rem = rem.saturating_sub(used);
        }
        control.note_live_used(used);
        ok
    };
    if !line_valid {
        return (
            VariationClassificationReport {
                counting_model,
                ruleset: *ruleset,
                composed_total_plies,
                line_valid: false,
                model_supported,
                inspection_completed: false,
                defender_branches: Vec::new(),
                in_variation_alt_mates: Vec::new(),
                one_step_henbetsu: Vec::new(),
                general_henbetsu: GeneralHenbetsuStatus::Unknown,
                undetermined_in_variation_attacker_checks: 0,
            },
            control.used,
        );
    }

    let mut positions = Vec::with_capacity(line.len() + 1);
    positions.push(board.clone());
    for &mv in line {
        let next = positions.last().expect("root").apply(mv);
        positions.push(next);
    }

    let baseline_clean = crate::proof::MateValue {
        plies: composed_total_plies,
        no_surplus: true,
    };
    let baseline_surplus = crate::proof::MateValue {
        plies: composed_total_plies,
        no_surplus: false,
    };

    let mut defender_branches = Vec::new();
    let mut in_variation_alt_mates = Vec::new();
    let mut one_step_henbetsu = Vec::new();
    let mut undetermined_in_variation_attacker_checks = 0usize;
    let mut eval_cache: HashMap<crate::proof::ExactBoardKey, NrEvalOutcome> = HashMap::new();
    let mut solver = Box::new(crate::dfpn::DfpnSolver::new(node_limit));
    solver.set_cancellation(control.stop.clone(), control.deadline);
    solver.set_tt_mb(2);
    solver.set_solve_mode(crate::dfpn::SolveMode::ProofOnly);

    // Shared visit pools: Phase 1 (defender branch 5-way classification) runs
    // first with its own pool so Phase 2 (variation-internal alternative-mate
    // and 1-step henbetsu checks) can never starve defender-branch verdicts.
    let phase1_granted = control.take_phase(node_limit.saturating_mul(32));
    let mut phase1_remaining = phase1_granted;
    let mut short_var_targets: Vec<(usize, Move, Board, crate::proof::MateValue, Vec<Move>)> =
        Vec::new();

    // Non-basic mudaai counting models (#222 §4) or zero budgets: until
    // dedicated mudaai `(n, r)` evaluators are certified (and whenever budgets
    // are zero), keep branches conservatively Undetermined and mark
    // `inspection_completed = false` even when zero alternative replies exist.
    let can_inspect = model_supported
        && node_limit > 0
        && nr_budget > 0
        && phase1_granted > 0
        && !control.cancelled();
    let mut any_chosen_unknown = false;

    for p in (1..line.len()).step_by(2) {
        let y = &positions[p];
        let composed_reply = line[p];
        let evasions = crate::derive::defend_moves_sorted(y);

        if !can_inspect || control.cancelled() {
            for mv in evasions {
                if mv == composed_reply {
                    continue;
                }
                defender_branches.push(DefenderBranchClassification {
                    branch_ply: p,
                    reply: mv,
                    composed_reply,
                    composed_total_plies,
                    eval: None,
                    kind: DefenderBranchKind::Undetermined,
                    witness_line: Vec::new(),
                    terminal_attacker_hand: None,
                });
            }
            continue;
        }

        // First evaluate the composed reply `m_α` at `y` as well so we can compute
        // `d(y) == 2` accurately for `Hendo` without ever replacing the `N` baseline.
        let chosen_eval = evaluate_attacker_nr(
            &y.apply(composed_reply),
            attacker,
            node_limit,
            &mut phase1_remaining,
            nr_budget,
            &mut solver,
            &mut eval_cache,
            &control,
        );
        let mut max_reply_plies: Option<usize> = match &chosen_eval {
            NrEvalOutcome::Exact { value, .. } => Some(value.plies + 1),
            NrEvalOutcome::NoMate => Some(usize::MAX),
            NrEvalOutcome::Unknown => None,
        };
        let mut any_reply_unknown_at_y = matches!(chosen_eval, NrEvalOutcome::Unknown);
        if any_reply_unknown_at_y {
            any_chosen_unknown = true;
        }

        struct PendingBranchEntry {
            reply: Move,
            eval: Option<crate::proof::MateValue>,
            kind: DefenderBranchKind,
            witness_line: Vec<Move>,
            terminal_attacker_hand: Option<[u8; 7]>,
        }
        let mut ply_entries: Vec<PendingBranchEntry> = Vec::new();

        for mv in evasions {
            if mv == composed_reply {
                continue;
            }
            let x1 = y.apply(mv);
            match evaluate_attacker_nr(
                &x1,
                attacker,
                node_limit,
                &mut phase1_remaining,
                nr_budget,
                &mut solver,
                &mut eval_cache,
                &control,
            ) {
                NrEvalOutcome::NoMate => {
                    max_reply_plies = Some(usize::MAX);
                    ply_entries.push(PendingBranchEntry {
                        reply: mv,
                        eval: None,
                        kind: DefenderBranchKind::Escape,
                        witness_line: Vec::new(),
                        terminal_attacker_hand: None,
                    });
                }
                NrEvalOutcome::Unknown => {
                    any_reply_unknown_at_y = true;
                    ply_entries.push(PendingBranchEntry {
                        reply: mv,
                        eval: None,
                        kind: DefenderBranchKind::Undetermined,
                        witness_line: Vec::new(),
                        terminal_attacker_hand: None,
                    });
                }
                NrEvalOutcome::Exact {
                    value: v_x1,
                    pv: pv_x1,
                    terminal_hand,
                } => {
                    let n_d = v_x1.plies + 1;
                    max_reply_plies = Some(max_reply_plies.map_or(n_d, |cur| cur.max(n_d)));
                    let eval = v_x1.add_plies(p + 1); // E = p ⊕ (1 ⊕ V(x1))
                    let surplus = eval.has_surplus();
                    let kind = if eval > baseline_clean {
                        DefenderBranchKind::Hencho {
                            surplus,
                            two_ply_longer: eval.plies == composed_total_plies + 2,
                        }
                    } else if eval == baseline_clean {
                        DefenderBranchKind::Hendo {
                            is_final_composed_reply: p + 2 == composed_total_plies,
                            optimal_remaining_two: None, // filled once all replies at `y` are known
                        }
                    } else if eval == baseline_surplus {
                        DefenderBranchKind::SameLengthSurplus
                    } else {
                        DefenderBranchKind::ShortVariation { surplus }
                    };

                    if eval < baseline_clean {
                        short_var_targets.push((p, mv, x1, v_x1, pv_x1.clone()));
                    }

                    ply_entries.push(PendingBranchEntry {
                        reply: mv,
                        eval: Some(eval),
                        kind,
                        witness_line: pv_x1,
                        terminal_attacker_hand: Some(terminal_hand),
                    });
                }
            }
        }

        // Fill `optimal_remaining_two` (`d(y) == 2`) for any `Hendo` entries at `y`.
        let opt_rem_two = match max_reply_plies {
            Some(m) if m > 2 => Some(false),
            Some(2) if !any_reply_unknown_at_y => Some(true),
            Some(m) if m < 2 && !any_reply_unknown_at_y => Some(false),
            _ => None,
        };
        for mut entry in ply_entries {
            if let DefenderBranchKind::Hendo {
                ref mut optimal_remaining_two,
                ..
            } = entry.kind
            {
                *optimal_remaining_two = opt_rem_two;
            }
            defender_branches.push(DefenderBranchClassification {
                branch_ply: p,
                reply: entry.reply,
                composed_reply,
                composed_total_plies,
                eval: entry.eval,
                kind: entry.kind,
                witness_line: entry.witness_line,
                terminal_attacker_hand: entry.terminal_attacker_hand,
            });
        }
    }

    let phase1_cancelled = control.cancelled();
    control.charge_phase(phase1_granted, phase1_remaining);
    let phase2_granted = control.take_phase(node_limit.saturating_mul(16));
    let mut phase2_remaining = phase2_granted;

    let mut remaining_phase2_cands: usize = 0;
    for (_, _, x1, _, pv_x1) in &short_var_targets {
        let mut cur = x1.clone();
        for &opt_mv in pv_x1 {
            if cur.turn == attacker {
                let checks = checking_moves(&cur);
                remaining_phase2_cands += checks
                    .iter()
                    .filter(|&&cand_mv| {
                        !same_solution_r0_among_checks(&cur, &checks, opt_mv, cand_mv)
                    })
                    .count();
            }
            cur = cur.apply(opt_mv);
        }
    }

    // Phase 2 (Requirement 2, #222 §3): for each defender branch with
    // `E < (N, 1)` (ShortVariation or SameLengthSurplus), walk mutually
    // optimal play from `x1` and inspect attacker states `x` for `変化内別詰`
    // and `1回逸脱変別`.
    'phase2: for (p, mv, x1, v_x1, pv_x1) in short_var_targets {
        if control.cancelled() {
            undetermined_in_variation_attacker_checks += 1;
            break;
        }
        let mut cur = x1;
        let mut step = 0usize;
        while step < pv_x1.len() {
            if control.cancelled() {
                undetermined_in_variation_attacker_checks += 1;
                break 'phase2;
            }
            if cur.turn == attacker {
                let delta = step + 1; // Δ >= 1 from defender state `y`
                let optimal_move = pv_x1[step];
                let optimal_value = crate::proof::MateValue {
                    plies: v_x1.plies - step,
                    no_surplus: v_x1.no_surplus,
                };
                let checks = checking_moves(&cur);
                let mut seen_alt_moves: Vec<Move> = Vec::new();
                for &cand_mv in &checks {
                    if same_solution_r0_among_checks(&cur, &checks, optimal_move, cand_mv) {
                        continue;
                    }
                    let cands_left = remaining_phase2_cands.max(1);
                    remaining_phase2_cands = remaining_phase2_cands.saturating_sub(1);
                    if seen_alt_moves
                        .iter()
                        .any(|&prev| same_solution_r0_among_checks(&cur, &checks, prev, cand_mv))
                    {
                        continue;
                    }
                    if control.cancelled() {
                        undetermined_in_variation_attacker_checks += 1;
                        break 'phase2;
                    }
                    let cand_budget = if phase2_remaining == 0 {
                        0
                    } else {
                        (phase2_remaining / cands_left as u64)
                            .saturating_mul(4)
                            .clamp(1, phase2_remaining)
                    };
                    let mut cand_remaining = cand_budget;
                    let after_cand = cur.apply(cand_mv);
                    let eval_outcome = evaluate_defender_nr(
                        &after_cand,
                        attacker,
                        node_limit,
                        &mut cand_remaining,
                        nr_budget,
                        &mut solver,
                        &mut eval_cache,
                        &control,
                    );
                    let cand_spent = cand_budget.saturating_sub(cand_remaining);
                    phase2_remaining = phase2_remaining.saturating_sub(cand_spent);
                    match eval_outcome {
                        NrEvalOutcome::NoMate => {}
                        NrEvalOutcome::Unknown => {
                            undetermined_in_variation_attacker_checks += 1;
                        }
                        NrEvalOutcome::Exact {
                            value: sub_val,
                            pv: sub_pv,
                            terminal_hand: alt_hand,
                        } => {
                            seen_alt_moves.push(cand_mv);
                            let alt_val = sub_val.add_plies(1);
                            let alt_eval_from_root = alt_val.add_plies(p + delta);
                            let mut alt_witness = Vec::with_capacity(sub_pv.len() + 1);
                            alt_witness.push(cand_mv);
                            alt_witness.extend(sub_pv);
                            let prefix = pv_x1[..step].to_vec();

                            in_variation_alt_mates.push(InVariationAltMate {
                                branch_ply: p,
                                defender_reply: mv,
                                delta_from_branch: delta,
                                prefix_from_reply: prefix.clone(),
                                optimal_move,
                                optimal_value,
                                alt_move: cand_mv,
                                alt_value: alt_val,
                                alt_eval_from_root,
                                alt_witness_line: alt_witness.clone(),
                                alt_terminal_attacker_hand: alt_hand,
                            });

                            // 1-step deviation henbetsu (#222 §3):
                            // V(x) < v_x(m) < ∞ and (N, 1) <= (p + Δ) ⊕ v_x(m) < ∞
                            if alt_val > optimal_value && alt_eval_from_root >= baseline_clean {
                                let exceedance = if alt_eval_from_root == baseline_clean {
                                    HenbetsuExceedance::EqualLengthNoSurplus
                                } else {
                                    HenbetsuExceedance::LongerThanComposed {
                                        surplus: alt_eval_from_root.has_surplus(),
                                    }
                                };
                                one_step_henbetsu.push(OneStepHenbetsu {
                                    branch_ply: p,
                                    defender_reply: mv,
                                    delta_from_branch: delta,
                                    prefix_from_reply: prefix,
                                    optimal_move,
                                    optimal_value,
                                    deviating_move: cand_mv,
                                    deviating_value: alt_val,
                                    eval_from_root: alt_eval_from_root,
                                    composed_total_plies,
                                    exceedance,
                                    witness_line: alt_witness,
                                    terminal_attacker_hand: alt_hand,
                                });
                            }
                        }
                    }
                }
            }
            cur = cur.apply(pv_x1[step]);
            step += 1;
        }
    }

    let general_henbetsu = if !one_step_henbetsu.is_empty() {
        GeneralHenbetsuStatus::ProvenExists
    } else {
        GeneralHenbetsuStatus::Unknown
    };
    control.charge_phase(phase2_granted, phase2_remaining);
    let inspection_completed = can_inspect
        && !phase1_cancelled
        && !any_chosen_unknown
        && !defender_branches
            .iter()
            .any(|b| matches!(b.kind, DefenderBranchKind::Undetermined));

    (
        VariationClassificationReport {
            counting_model,
            ruleset: *ruleset,
            composed_total_plies,
            line_valid: true,
            model_supported,
            inspection_completed,
            defender_branches,
            in_variation_alt_mates,
            one_step_henbetsu,
            general_henbetsu,
            undetermined_in_variation_attacker_checks,
        },
        control.used,
    )
}

fn format_hand_summary(hand: &[u8; 7]) -> String {
    const LABELS: [&str; 7] = ["P", "L", "N", "S", "G", "B", "R"];
    let mut parts = Vec::new();
    for (i, &c) in hand.iter().enumerate() {
        if c == 1 {
            parts.push(LABELS[i].to_string());
        } else if c > 1 {
            parts.push(format!("{c}{}", LABELS[i]));
        }
    }
    if parts.is_empty() {
        "empty".to_string()
    } else {
        parts.join(" ")
    }
}

/// Human-readable report for [`VariationClassificationReport`] including the
/// counting model, convention ruleset, witness lines, branch sub-attributes,
/// variation prefixes, terminal attacker hands on surplus, and undetermined
/// counts (#220 requirement 3 & 4).
pub fn render_variation_classification(report: &VariationClassificationReport) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "counting_model={} ruleset={} composed_total_plies={} line_valid={} model_supported={} inspection_completed={}",
        report.counting_model.as_str(),
        report.ruleset.label(),
        report.composed_total_plies,
        report.line_valid,
        report.model_supported,
        report.inspection_completed,
    );
    if !report.line_valid {
        return out;
    }
    for b in &report.defender_branches {
        let eval_s = match b.eval {
            Some(v) => format!("({}, {})", v.plies, u8::from(v.no_surplus)),
            None => "none".to_string(),
        };
        let attrs_s = match b.kind {
            DefenderBranchKind::Hencho {
                surplus,
                two_ply_longer,
            } => format!(" attrs=(surplus={surplus}, two_ply_longer={two_ply_longer})"),
            DefenderBranchKind::Hendo {
                is_final_composed_reply,
                optimal_remaining_two,
            } => {
                let opt_rem_s = match optimal_remaining_two {
                    Some(true) => "true",
                    Some(false) => "false",
                    None => "unknown",
                };
                format!(
                    " attrs=(is_final_composed_reply={is_final_composed_reply}, optimal_remaining_two={opt_rem_s})"
                )
            }
            DefenderBranchKind::ShortVariation { surplus } => {
                format!(" attrs=(surplus={surplus})")
            }
            DefenderBranchKind::Escape
            | DefenderBranchKind::SameLengthSurplus
            | DefenderBranchKind::Undetermined => String::new(),
        };
        let pv_s: Vec<String> = b.witness_line.iter().map(|m| m.to_usi()).collect();
        let hand_s = b
            .terminal_attacker_hand
            .map(|h| format!(" hand=[{}]", format_hand_summary(&h)))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "branch p={} reply={} vs composed={} (N={}): kind={}{} eval={} pv=[{}]{}",
            b.branch_ply,
            b.reply.to_usi(),
            b.composed_reply.to_usi(),
            b.composed_total_plies,
            b.kind.as_str(),
            attrs_s,
            eval_s,
            pv_s.join(" "),
            hand_s,
        );
    }
    for m in &report.in_variation_alt_mates {
        let prefix_s: Vec<String> = m.prefix_from_reply.iter().map(|mv| mv.to_usi()).collect();
        let pv_s: Vec<String> = m.alt_witness_line.iter().map(|mv| mv.to_usi()).collect();
        let _ = writeln!(
            out,
            "in_variation_alt_mate p={} reply={} delta={} prefix=[{}] opt={} alt={} eval=({}, {}) pv=[{}] hand=[{}]",
            m.branch_ply,
            m.defender_reply.to_usi(),
            m.delta_from_branch,
            prefix_s.join(" "),
            m.optimal_move.to_usi(),
            m.alt_move.to_usi(),
            m.alt_eval_from_root.plies,
            u8::from(m.alt_eval_from_root.no_surplus),
            pv_s.join(" "),
            format_hand_summary(&m.alt_terminal_attacker_hand),
        );
    }
    for h in &report.one_step_henbetsu {
        let prefix_s: Vec<String> = h.prefix_from_reply.iter().map(|mv| mv.to_usi()).collect();
        let pv_s: Vec<String> = h.witness_line.iter().map(|mv| mv.to_usi()).collect();
        let exc = match h.exceedance {
            HenbetsuExceedance::EqualLengthNoSurplus => "equal_length_no_surplus",
            HenbetsuExceedance::LongerThanComposed { surplus: true } => {
                "longer_than_composed_surplus"
            }
            HenbetsuExceedance::LongerThanComposed { surplus: false } => {
                "longer_than_composed_clean"
            }
        };
        let _ = writeln!(
            out,
            "one_step_henbetsu p={} reply={} delta={} prefix=[{}] opt={} dev={} eval=({}, {}) vs N={} ({}) pv=[{}] hand=[{}]",
            h.branch_ply,
            h.defender_reply.to_usi(),
            h.delta_from_branch,
            prefix_s.join(" "),
            h.optimal_move.to_usi(),
            h.deviating_move.to_usi(),
            h.eval_from_root.plies,
            u8::from(h.eval_from_root.no_surplus),
            h.composed_total_plies,
            exc,
            pv_s.join(" "),
            format_hand_summary(&h.terminal_attacker_hand),
        );
    }
    let _ = writeln!(
        out,
        "general_henbetsu={} defender_branches_undetermined={} undetermined_in_variation_attacker_checks={}",
        report.general_henbetsu.as_str(),
        report.undetermined_defender_branches().len(),
        report.undetermined_in_variation_attacker_checks,
    );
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

        let mut cascade = DeciderCascade::new(DeciderCascadeConfig::default(), None, None);
        let mut pool = 1u64;
        let mut rem = Some(10_000u64);
        let mut qnodes = 0u64;
        let res = nominal_min_mate_after_defender(
            &mut cascade,
            &board,
            3,
            b,
            &mut pool,
            &mut rem,
            &mut qnodes,
        );
        assert_eq!(
            res,
            NominalLength::Undecided,
            "nominal_min_mate_after_defender must not skip k=1 Unknown to return Some(3) at budget={b}"
        );
        assert!(
            rem.unwrap() > 0,
            "total budget must still remain non-zero so the test isolates per-query Unknown"
        );
    }

    #[test]
    fn min_mate_after_attacker_never_skips_unknown_smaller_depth() {
        // Same invariant for `nominal_min_mate_after_attacker`: if `k = 0`
        // (modulo check) returns `Verdict::Unknown` under `fast_budget=1`
        // while `remaining_total > 0`, it must return `Undecided` immediately
        // instead of advancing to larger `k`.
        let board = Board::from_sfen("3R5/9/9/9/3p1p3/3pkp3/3NpN3/4G4/4K4 b s 1").unwrap();
        let child = board.apply(Move::from_usi("6a5a").unwrap());

        let mut c0 = Ctx::new(1);
        assert_eq!(
            defender_fails(&child, 0, &mut c0),
            Verdict::Unknown,
            "k=0 modulo check must be Unknown at per_query_budget=1"
        );

        let mut cascade = DeciderCascade::new(DeciderCascadeConfig::default(), None, None);
        let mut pool = 1u64;
        let mut rem = Some(10_000u64);
        let mut qnodes = 0u64;
        let res = nominal_min_mate_after_attacker(
            &mut cascade,
            &child,
            4,
            1,
            &mut pool,
            &mut rem,
            &mut qnodes,
        );
        assert_eq!(
            res,
            NominalLength::Undecided,
            "nominal_min_mate_after_attacker must return Undecided immediately on k=0 Unknown"
        );
        assert!(rem.unwrap() > 0);
    }

    #[test]
    fn executed_nodes_from_step_control_preserves_rejected_probe_across_external_stops() {
        let mut ctl_cancel = Control::new(None, None, Some(5));
        for _ in 0..5 {
            assert_eq!(ctl_cancel.step(), Ok(()));
        }
        assert_eq!(
            ctl_cancel.step(),
            Err(crate::control::StopReason::NodeBudget)
        );
        let stop = AtomicBool::new(true);
        let mut child_cancel = Control::new(Some(&stop), None, Some(5));
        assert_eq!(
            child_cancel.check_now(),
            Err(crate::control::StopReason::Cancelled)
        );
        ctl_cancel.absorb_child(&child_cancel);
        assert_eq!(
            ctl_cancel.stop_reason(),
            Some(crate::control::StopReason::Cancelled)
        );
        assert_eq!(executed_nodes_from_step_control(&ctl_cancel, Some(10)), 5);

        let mut ctl_deadline = Control::new(None, None, Some(5));
        for _ in 0..5 {
            assert_eq!(ctl_deadline.step(), Ok(()));
        }
        assert_eq!(
            ctl_deadline.step(),
            Err(crate::control::StopReason::NodeBudget)
        );
        let past = Instant::now() - std::time::Duration::from_millis(1);
        let mut child_deadline = Control::new(None, Some(past), Some(5));
        assert_eq!(
            child_deadline.check_now(),
            Err(crate::control::StopReason::Deadline)
        );
        ctl_deadline.absorb_child(&child_deadline);
        assert_eq!(
            ctl_deadline.stop_reason(),
            Some(crate::control::StopReason::Deadline)
        );
        assert_eq!(executed_nodes_from_step_control(&ctl_deadline, Some(10)), 5);

        let mut ctl_mem = Control::new(None, None, Some(5));
        for _ in 0..5 {
            assert_eq!(ctl_mem.step(), Ok(()));
        }
        assert_eq!(ctl_mem.step(), Err(crate::control::StopReason::NodeBudget));
        let mut child_mem = Control::new(None, None, Some(5)).with_memory_budget(100);
        assert_eq!(
            child_mem.check_memory(200),
            Err(crate::control::StopReason::MemoryBudget)
        );
        ctl_mem.absorb_child(&child_mem);
        assert_eq!(
            ctl_mem.stop_reason(),
            Some(crate::control::StopReason::MemoryBudget)
        );
        assert_eq!(executed_nodes_from_step_control(&ctl_mem, Some(10)), 5);
    }

    #[test]
    fn classify_worker_panic_does_not_rerun_or_lose_budget() {
        let mut control = ClassifyControl {
            stop: None,
            deadline: None,
            remaining: Some(500),
            used: 0,
            shared_used: Arc::new(AtomicU64::new(0)),
        };
        let granted = control.take_phase(400);
        let worker_control = control.clone();
        let shared_used = Arc::clone(&control.shared_used);
        let handle = std::thread::spawn(move || -> (VariationClassificationReport, u64) {
            worker_control.note_live_used(123);
            panic!("injected classify worker panic");
        });
        let join_res = handle.join();

        let (bounded_report, bounded_charged) = finish_classify_worker_join(
            join_res,
            &shared_used,
            CountingModel::BasicAllLegal,
            &crate::convention::ConventionRuleset::DEFAULT,
            3,
            Some(500),
        );
        assert_eq!(bounded_charged, 500);
        assert!(!bounded_report.line_valid);
        assert!(!bounded_report.inspection_completed);
        assert!(!bounded_report.all_defender_branches_determined());
        assert_eq!(
            bounded_report.general_henbetsu,
            GeneralHenbetsuStatus::Unknown
        );

        let handle_unbounded =
            std::thread::spawn(move || -> (VariationClassificationReport, u64) {
                panic!("injected classify worker panic (unbounded)");
            });
        let (unbounded_report, unbounded_charged) = finish_classify_worker_join(
            handle_unbounded.join(),
            &shared_used,
            CountingModel::BasicAllLegal,
            &crate::convention::ConventionRuleset::DEFAULT,
            3,
            None,
        );
        assert_eq!(unbounded_charged, 123);
        assert!(!unbounded_report.line_valid);
        assert!(!unbounded_report.inspection_completed);
        assert_eq!(
            unbounded_report.general_henbetsu,
            GeneralHenbetsuStatus::Unknown
        );

        control.charge_phase(granted, granted - 123);
        assert_eq!(control.used, 123);
        assert_eq!(control.remaining, Some(377));
    }
}
