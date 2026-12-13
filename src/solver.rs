use crate::board::{Board, Move};
use crate::control::Control;
use crate::movegen::{checking_moves, evasion_moves, is_mated, legal_moves};
use crate::piece::Color;
use crate::proof::ExactBoardKey;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq)]
pub enum SolveResult {
    Mate {
        plies: usize,
        pv: Vec<Move>,
        nodes: u64,
    },
    NoMateWithinDepth {
        nodes: u64,
    },
    Unknown {
        nodes: u64,
    },
}

/// Diagnostic counters for the PV-verification safety-net re-search
/// (PR #229 fix9 item 1). The safety net re-runs a failed-PV search once
/// with the transposition table disabled; these counters let tests (and
/// diagnostics) observe that a re-search ran and how the two passes
/// split the node budget. All fields stay zero unless a re-search is
/// actually triggered, so they carry no production cost or behaviour.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RetryTelemetry {
    /// How many times the safety-net re-search was triggered.
    pub retries: usize,
    /// Nodes consumed by the most recent first (table-enabled) pass.
    pub first_pass_nodes: u64,
    /// Nodes consumed by the most recent re-search (table-disabled) pass.
    pub retry_pass_nodes: u64,
}

/// Pack a move into a u32 for memo keys.
fn move_pack(m: &Move) -> u32 {
    let from = m.from.map(|s| s as u32).unwrap_or(81);
    let drop = m.drop_kind.map(|k| k as u32 + 1).unwrap_or(0);
    (from << 16) | ((m.to as u32) << 8) | (drop << 1) | (m.promote as u32)
}

/// One futility-cache entry: the smallest mate length the
/// interposition was proven not to exceed, together with the
/// ambient path (position keys from the root to the defender node,
/// sorted) under which that bound was proven.
///
/// Sennichite guard (Issue #23 S5): a bound proven under a path is
/// only valid under paths that are subsets of the proving path.
/// Under a smaller path the defender has fewer repetition escapes
/// and the attacker's proof strategy stays executable, so the bound
/// carries over (path monotonicity); under any other path it may
/// not, and the entry must not be reused. The guard in
/// `eval_interposition` enforces exactly this condition and falls
/// back to re-search whenever it does not hold. In particular the
/// guard does not rest on whether a repetition happened to be
/// observed during the proving search: an escape square that only
/// becomes an ancestor on the *current* path is invisible to such
/// an observation-based rule.
struct FutileEntry {
    bound: usize,
    path: Vec<u64>,
}

/// Outcome of judging one interposition at a defender node.
enum Inter {
    /// 無駄合: does not extend the mate; excluded from the PV.
    Futile,
    /// 中合: extends the mate; enters the PV with all plies counted.
    Meaningful(Vec<Move>),
    /// No response mates: the defender escapes with this move.
    Escape,
    /// Search aborted (budget / cancellation).
    Aborted,
}

/// Cache reuse telemetry accumulated across persistent `Solver` calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SolverCacheStats {
    pub fail_lookups: u64,
    pub fail_hits: u64,
    pub mate_lookups: u64,
    pub mate_hits: u64,
    pub futile_lookups: u64,
    pub futile_hits: u64,
    pub persistent_calls: u64,
    pub cache_clears: u64,
}

impl SolverCacheStats {
    pub fn total_lookups(&self) -> u64 {
        self.fail_lookups + self.mate_lookups + self.futile_lookups
    }

    pub fn total_hits(&self) -> u64 {
        self.fail_hits + self.mate_hits + self.futile_hits
    }

    pub fn hit_rate(&self) -> f64 {
        let total = self.total_lookups();
        if total == 0 {
            0.0
        } else {
            self.total_hits() as f64 / total as f64
        }
    }
}

pub struct Solver {
    pub node_limit: u64,
    nodes: u64,
    aborted: bool,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    /// Mudaai-exclusion mode (無駄合排除), the default since 2026-12-01 at the user's
    /// direction: the PV never contains a futile interposition. A
    /// defender node whose defences are all futile interpositions is
    /// mate (mate modulo mudaai), and an interposition that appears
    /// alongside real defences is verified futile on a side branch
    /// (interposition + capture counts as 0 plies) instead of entering
    /// the PV. Set to false for the mudaai-allowing search (無駄合許容), whose PV
    /// counts every interposition and its capture.
    exclude_mudaai: bool,
    /// v2 futility cache: (exact defender position, packed interposition)
    /// -> the smallest mate length the interposition was proven not
    /// to exceed, with the ambient path it was proven under.
    /// Keyed by `ExactBoardKey` (zero hash-collision trust) and reusable
    /// whenever a later query's yardstick `l0` is at least that value
    /// *and* the sennichite guard's path condition holds (see `FutileEntry`).
    futile_cache: std::collections::HashMap<(ExactBoardKey, u32), FutileEntry>,
    /// Sennichite guard for `futile_cache` (Issue #23 S5): when on
    /// (the default), a cached bound is reused only if the current
    /// ambient path is a subset of the path the bound was proven
    /// under; otherwise the interposition is re-judged by search.
    /// Turning it off restores the pre-guard behaviour and is meant
    /// for measurement and bisection only.
    futile_guard: bool,
    /// Master switch for `futile_cache` (measurement ablation: the
    /// cache-disabled configuration). On by default.
    use_futile_cache: bool,
    /// Exact-keyed transposition tables for the AND/OR search:
    /// `mate_memo` stores the tightest proven `(pv.len(), first_move)` per
    /// `ExactBoardKey`; `fail_memo` stores the largest `plies_left` for which
    /// "no mate within that many plies" was established with zero repetition
    /// events and zero undecided mate-modulo events (`rep_events == rep0`,
    /// `undecided_events == und0`). Bound to `cached_attacker` and invalidated
    /// automatically on any configuration or attacker-color change.
    mate_memo: std::collections::HashMap<ExactBoardKey, (usize, Option<Move>)>,
    fail_memo: std::collections::HashMap<ExactBoardKey, usize>,
    cached_attacker: Option<Color>,
    cache_stats: SolverCacheStats,
    rep_events: u64,
    /// Count of defender nodes in the current deepening pass whose
    /// mate-modulo verdict stayed undecided (the funded check ran
    /// out of budget / depth). Mirrors `rep_events`: a fail verdict
    /// whose subtree contains such a node may rest on "not mate
    /// modulo", which is exactly what could not be decided, so it
    /// must neither be cached (`note_fail` checks the snapshot) nor
    /// reported as a definite `NoMateWithinDepth` — the pass result
    /// is downgraded to `Unknown` instead. Reset per deepening pass,
    /// like `aborted`.
    undecided_events: u64,
    use_tt: bool,
    /// Test seam (default off): force the PV-verification safety net to
    /// treat the first search's PV as unverified, exercising the
    /// table-disabled re-search deterministically. This simulates a
    /// transposition-table defect and has no effect when `false` (the
    /// only value production code ever sets).
    force_safety_net_retry: bool,
    /// Re-search diagnostics (PR #229 fix9 item 1). See [`RetryTelemetry`].
    retry_telemetry: RetryTelemetry,
}

impl Solver {
    pub fn new(node_limit: u64) -> Solver {
        Solver {
            node_limit,
            nodes: 0,
            aborted: false,
            stop: None,
            deadline: None,
            exclude_mudaai: true,
            futile_cache: std::collections::HashMap::new(),
            futile_guard: true,
            use_futile_cache: true,
            mate_memo: std::collections::HashMap::new(),
            fail_memo: std::collections::HashMap::new(),
            cached_attacker: None,
            cache_stats: SolverCacheStats::default(),
            rep_events: 0,
            undecided_events: 0,
            use_tt: true,
            force_safety_net_retry: false,
            retry_telemetry: RetryTelemetry::default(),
        }
    }

    pub fn cache_stats(&self) -> SolverCacheStats {
        self.cache_stats
    }

    pub fn clear_caches(&mut self) {
        self.mate_memo.clear();
        self.fail_memo.clear();
        self.futile_cache.clear();
        self.cached_attacker = None;
        self.cache_stats.cache_clears += 1;
    }

    fn ensure_cache_attacker(&mut self, attacker: Color) {
        if self.cached_attacker != Some(attacker) {
            self.clear_caches();
            self.cached_attacker = Some(attacker);
        }
    }

    pub fn set_exclude_mudaai(&mut self, exclude_mudaai: bool) {
        if self.exclude_mudaai != exclude_mudaai {
            self.exclude_mudaai = exclude_mudaai;
            self.clear_caches();
        }
    }

    /// Enable/disable the transposition table (diagnostics and
    /// benchmarks; the table is on by default).
    pub fn set_use_tt(&mut self, use_tt: bool) {
        self.use_tt = use_tt;
    }

    /// Enable/disable the sennichite guard on the futility cache
    /// (Issue #23 S5; the guard is on by default). Disabling it
    /// restores the pre-guard cross-path reuse and is meant for
    /// measurement and bisection only.
    pub fn set_futile_guard(&mut self, futile_guard: bool) {
        if self.futile_guard != futile_guard {
            self.futile_guard = futile_guard;
            self.clear_caches();
        }
    }

    /// Enable/disable the futility cache itself (on by default).
    /// Disabling it is the cache-off ablation configuration for
    /// measurements; every interposition is then judged by search.
    pub fn set_use_futile_cache(&mut self, use_futile_cache: bool) {
        if self.use_futile_cache != use_futile_cache {
            self.use_futile_cache = use_futile_cache;
            self.clear_caches();
        }
    }

    pub fn exclude_mudaai(&self) -> bool {
        self.exclude_mudaai
    }

    /// Re-search diagnostics from the PV-verification safety net
    /// (PR #229 fix9 item 1). See [`RetryTelemetry`]; all fields are
    /// zero unless a re-search actually ran.
    pub fn retry_telemetry(&self) -> RetryTelemetry {
        self.retry_telemetry
    }

    /// test-only: force the PV-verification safety net to treat the
    /// first search's PV as unverified, so the table-disabled re-search
    /// runs deterministically. Production code never sets this, and it
    /// has no effect on a search that did not return `Mate`.
    pub fn set_force_safety_net_retry(&mut self, force: bool) {
        self.force_safety_net_retry = force;
    }

    /// Cooperative cancellation for the USI loop: when `stop` becomes
    /// true or `deadline` passes, the search aborts and `solve` returns
    /// `Unknown` (never a false mate / no-mate).
    pub fn set_cancellation(&mut self, stop: Option<Arc<AtomicBool>>, deadline: Option<Instant>) {
        self.stop = stop;
        self.deadline = deadline;
    }

    /// Cooperative cancellation check against an explicitly supplied
    /// stop flag (plus the solver's own deadline). It does *not* fall
    /// back to `self.stop`: the caller decides which flag governs, so a
    /// shared `Control`'s borrowed stop flag (PR #229 fix8 item 2) can
    /// cancel an AND/OR search without being silently replaced by the
    /// solver's own `Arc`.
    fn cancelled(&self, stop: Option<&AtomicBool>) -> bool {
        if let Some(s) = stop {
            if s.load(Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(d) = self.deadline {
            if Instant::now() >= d {
                return true;
            }
        }
        false
    }

    fn tt_fail_hit(&mut self, key: &ExactBoardKey, plies_left: usize) -> bool {
        if !self.use_tt {
            return false;
        }
        self.cache_stats.fail_lookups += 1;
        if self.fail_memo.get(key).is_some_and(|&d| d >= plies_left) {
            self.cache_stats.fail_hits += 1;
            true
        } else {
            false
        }
    }

    fn note_fail(
        &mut self,
        key: ExactBoardKey,
        plies_left: usize,
        rep_snapshot: u64,
        und_snapshot: u64,
    ) {
        if !self.use_tt || self.aborted || plies_left == 0 {
            return;
        }
        if self.rep_events != rep_snapshot {
            return; // the fail may have been caused by the current path
        }
        if self.undecided_events != und_snapshot {
            return; // the fail may rest on an undecided mate-modulo verdict
        }
        if let Some(e) = self.fail_memo.get_mut(&key) {
            if plies_left > *e {
                *e = plies_left;
            }
        } else {
            if self.fail_memo.len() >= 180_000 {
                self.fail_memo.clear();
                self.cache_stats.cache_clears += 1;
            }
            self.fail_memo.insert(key, plies_left);
        }
    }

    /// Mate-modulo verdict for an interposition-only defender node,
    /// funded by this search's own remaining node budget and sharing
    /// its stop flag and deadline (`mudaai::is_mate_modulo_funded`).
    /// The work the check performs is charged back to `self.nodes`,
    /// so the search's node limit governs the total work including
    /// checks. `None` means the check itself stayed undecided (the
    /// shared budget or deadline ran out, or the modulo tree exceeded
    /// the check's depth cap): callers must treat the node as
    /// undecided, never as "not mate modulo".
    fn mate_modulo_verdict(&mut self, board: &Board, stop: Option<&AtomicBool>) -> Option<bool> {
        let remaining = self.node_limit.saturating_sub(self.nodes);
        let mut ctl = Control::new(stop, self.deadline, Some(remaining));
        let verdict = crate::mudaai::is_mate_modulo_funded(board, &mut ctl).ok();
        self.nodes = self.nodes.saturating_add(ctl.executed_nodes());
        if ctl.is_aborted_externally() {
            self.aborted = true;
        }
        verdict
    }

    fn note_mate(&mut self, key: ExactBoardKey, pv: &[Move]) {
        if !self.use_tt {
            return;
        }
        if let Some(&(cur_len, _)) = self.mate_memo.get(&key) {
            if cur_len <= pv.len() {
                return;
            }
        } else if self.mate_memo.len() >= 180_000 {
            self.mate_memo.clear();
            self.cache_stats.cache_clears += 1;
        }
        self.mate_memo.insert(key, (pv.len(), pv.first().copied()));
    }

    /// Rebuild a PV of exactly `len` plies by walking mate entries, rejecting
    /// any line that revisits a position already on `path`.
    fn reconstruct_pv(
        &self,
        board: &Board,
        mut len: usize,
        path: &HashSet<u64>,
    ) -> Option<Vec<Move>> {
        let mut cur = board.clone();
        let mut out = Vec::with_capacity(len);
        while len > 0 {
            let &(l, mv) = self.mate_memo.get(&ExactBoardKey::from_board(&cur))?;
            if l != len {
                return None;
            }
            let mv = mv?;
            cur = cur.try_apply(mv)?;
            if path.contains(&cur.key()) {
                return None;
            }
            out.push(mv);
            len -= 1;
        }
        Some(out)
    }

    fn tt_mate_pv(
        &mut self,
        board: &Board,
        key: &ExactBoardKey,
        plies_left: usize,
        attacker: bool,
        path: &HashSet<u64>,
    ) -> Option<Vec<Move>> {
        if !self.use_tt {
            return None;
        }
        self.cache_stats.mate_lookups += 1;
        let &(len, _) = self.mate_memo.get(key)?;
        if len == 0 || len > plies_left {
            return None;
        }
        if (len % 2 == 1) != attacker {
            return None;
        }
        let pv = self.reconstruct_pv(board, len, path)?;
        self.cache_stats.mate_hits += 1;
        Some(pv)
    }

    pub fn solve(&mut self, board: &Board, max_plies: usize) -> SolveResult {
        let stop = self.stop.clone();
        self.solve_with_cache_policy(board, max_plies, true, stop.as_deref())
    }

    /// [`Solver::solve`] driven by an explicit (borrowed) stop flag
    /// instead of `self.stop` (PR #229 fix8 item 2). The deadline, node
    /// limit, and cache configuration still come from the solver; only
    /// the cancellation flag is supplied by the caller, so a shared
    /// `Control`'s stop flag can cancel the search in progress without
    /// being aliased to this solver's own `Arc<AtomicBool>`.
    pub fn solve_with_stop(
        &mut self,
        board: &Board,
        max_plies: usize,
        stop: Option<&AtomicBool>,
    ) -> SolveResult {
        self.solve_with_cache_policy(board, max_plies, true, stop)
    }

    /// Persistent-cache form of [`Solver::solve`]: reuses `ExactBoardKey`-keyed
    /// `mate_memo`, `fail_memo`, and S5-guarded `futile_cache` across calls
    /// sharing the same `(attacker, exclude_mudaai, futile_guard)` contract,
    /// while resetting per-call `node_limit`, `nodes`, `aborted`, and event
    /// counters. Any attacker-color or configuration mismatch automatically
    /// clears all caches before searching.
    pub fn solve_persistent(
        &mut self,
        board: &Board,
        max_plies: usize,
        node_limit: u64,
    ) -> SolveResult {
        let stop = self.stop.clone();
        self.solve_persistent_with_stop(board, max_plies, node_limit, stop.as_deref())
    }

    /// Crate-internal persistent-cache solve driven by an explicit borrowed
    /// stop flag (mirroring [`Solver::solve_with_stop`]).
    pub(crate) fn solve_persistent_with_stop(
        &mut self,
        board: &Board,
        max_plies: usize,
        node_limit: u64,
        stop: Option<&AtomicBool>,
    ) -> SolveResult {
        self.node_limit = node_limit;
        self.cache_stats.persistent_calls += 1;
        self.solve_with_cache_policy(board, max_plies, false, stop)
    }

    fn solve_with_cache_policy(
        &mut self,
        board: &Board,
        max_plies: usize,
        clear_caches: bool,
        stop: Option<&AtomicBool>,
    ) -> SolveResult {
        let result = self.run_deepening(board, max_plies, clear_caches, stop);
        // Safety net: a returned PV is verified independently; if a
        // transposition-table defect ever produced a bad line, redo
        // the search once with the table disabled (preserving `use_tt`).
        //
        // PR #229 fix9 item 1: the re-search must not get a fresh full
        // `node_limit` on top of the first pass. The first pass's
        // consumption is held and the re-search runs within the
        // remaining budget (`node_limit - first.nodes`), and every exit
        // reports the *sum* of the two passes so callers (dfpn refining
        // with a shared Control) charge the whole work, never just the
        // re-search.
        if let SolveResult::Mate { pv, nodes, .. } = &result {
            let ok = !self.force_safety_net_retry
                && if self.exclude_mudaai {
                    verify_pv_excl(board, pv)
                } else {
                    verify_pv(board, pv)
                };
            if !ok {
                if !self.use_tt {
                    return SolveResult::Unknown { nodes: *nodes };
                }
                let first_nodes = *nodes;
                let retry_limit = self.node_limit.saturating_sub(first_nodes);
                self.retry_telemetry.retries += 1;
                self.retry_telemetry.first_pass_nodes = first_nodes;
                let prev_limit = self.node_limit;
                let prev_use_tt = self.use_tt;
                self.node_limit = retry_limit;
                self.use_tt = false;
                let retry = self.run_deepening(board, max_plies, true, stop);
                self.node_limit = prev_limit;
                self.use_tt = prev_use_tt;
                let retry_nodes = match &retry {
                    SolveResult::Mate { nodes, .. } => *nodes,
                    SolveResult::NoMateWithinDepth { nodes } => *nodes,
                    SolveResult::Unknown { nodes } => *nodes,
                };
                self.retry_telemetry.retry_pass_nodes = retry_nodes;
                if let SolveResult::Mate { pv, nodes, .. } = &retry {
                    let ok2 = if self.exclude_mudaai {
                        verify_pv_excl(board, pv)
                    } else {
                        verify_pv(board, pv)
                    };
                    if !ok2 {
                        // Never present an unverified line as mate.
                        return SolveResult::Unknown {
                            nodes: first_nodes + *nodes,
                        };
                    }
                }
                return match retry {
                    SolveResult::Mate { plies, pv, nodes } => SolveResult::Mate {
                        plies,
                        pv,
                        nodes: first_nodes + nodes,
                    },
                    SolveResult::NoMateWithinDepth { nodes } => SolveResult::NoMateWithinDepth {
                        nodes: first_nodes + nodes,
                    },
                    SolveResult::Unknown { nodes } => SolveResult::Unknown {
                        nodes: first_nodes + nodes,
                    },
                };
            }
        }
        result
    }

    fn run_deepening(
        &mut self,
        board: &Board,
        max_plies: usize,
        clear_caches: bool,
        stop: Option<&AtomicBool>,
    ) -> SolveResult {
        if clear_caches {
            self.clear_caches();
            self.cached_attacker = Some(board.turn);
        } else {
            self.ensure_cache_attacker(board.turn);
        }
        self.rep_events = 0;
        self.undecided_events = 0;
        // One node budget spans all iterative-deepening passes (review P2:
        // go nodes N used to reset the counter per depth).
        self.nodes = 0;
        let mut depth = 1;
        let mut last_nodes = 0;
        while depth <= max_plies {
            self.aborted = false;
            self.undecided_events = 0;
            let mut path = HashSet::new();
            path.insert(board.key());
            let found = if self.exclude_mudaai {
                self.search_excl_attacker(board, depth, stop, &mut path)
            } else {
                self.search(board, depth, true, stop, &mut path)
            };
            if let Some(pv) = found {
                return SolveResult::Mate {
                    plies: pv.len(),
                    pv,
                    nodes: self.nodes,
                };
            }
            last_nodes = self.nodes;
            if self.aborted {
                return SolveResult::Unknown { nodes: self.nodes };
            }
            depth += 2;
        }
        if self.undecided_events > 0 {
            // The deepest pass contains a defender node whose
            // mate-modulo verdict stayed undecided; a definite
            // "no mate within depth" could rest on that node, so
            // report Unknown instead (never confuse undecided with
            // refuted).
            return SolveResult::Unknown { nodes: self.nodes };
        }
        SolveResult::NoMateWithinDepth { nodes: last_nodes }
    }

    /// Defender-root form of [`Solver::solve`]: the side to move is
    /// the defender, and `board` must be in check. `Mate` means every
    /// defence ends in mate within `max_plies` plies counted from
    /// this node, under the same accounting the search applies below
    /// an attacker move; `NoMateWithinDepth` means some defence
    /// provably escapes that bound; `Unknown` means the node budget
    /// ran out first. The PV of a `Mate` result starts with a defence
    /// and may be empty (the position is already strict mate or mate
    /// modulo mudaai).
    ///
    /// This entry point exists so callers holding a defender node
    /// (the sakui decider, Issue #55) can delegate the nominal
    /// predicate to the exclusion search instead of re-implementing
    /// its counting. It adds no semantics of its own.
    pub fn solve_defender(&mut self, board: &Board, max_plies: usize) -> SolveResult {
        let stop = self.stop.clone();
        self.solve_defender_with_cache_policy(board, max_plies, true, stop.as_deref())
    }

    /// Persistent-cache form of [`Solver::solve_defender`].
    pub fn solve_defender_persistent(
        &mut self,
        board: &Board,
        max_plies: usize,
        node_limit: u64,
    ) -> SolveResult {
        let stop = self.stop.clone();
        self.solve_defender_persistent_with_stop(board, max_plies, node_limit, stop.as_deref())
    }

    /// Crate-internal persistent-cache defender solve driven by an explicit
    /// borrowed stop flag.
    pub(crate) fn solve_defender_persistent_with_stop(
        &mut self,
        board: &Board,
        max_plies: usize,
        node_limit: u64,
        stop: Option<&AtomicBool>,
    ) -> SolveResult {
        self.node_limit = node_limit;
        self.cache_stats.persistent_calls += 1;
        self.solve_defender_with_cache_policy(board, max_plies, false, stop)
    }

    fn solve_defender_with_cache_policy(
        &mut self,
        board: &Board,
        max_plies: usize,
        clear_caches: bool,
        stop: Option<&AtomicBool>,
    ) -> SolveResult {
        let exclude_mudaai = self.exclude_mudaai;
        let verify_def = |pv: &[Move]| {
            if exclude_mudaai {
                verify_defender_pv(board, pv)
            } else {
                verify_pv_for(board, pv, board.turn.opp())
            }
        };
        let result = self.run_defender(board, max_plies, clear_caches, stop);
        // Safety net, mirroring `solve`: a returned PV is verified
        // independently; if a transposition-table defect ever
        // produced a bad line, redo the search once with the table
        // disabled (preserving `use_tt`), capped to the remaining
        // budget and billing the sum of both passes.
        if let SolveResult::Mate { pv, nodes, .. } = &result {
            let ok = !self.force_safety_net_retry && verify_def(pv);
            if !ok {
                if !self.use_tt {
                    return SolveResult::Unknown { nodes: *nodes };
                }
                let first_nodes = *nodes;
                let retry_limit = self.node_limit.saturating_sub(first_nodes);
                self.retry_telemetry.retries += 1;
                self.retry_telemetry.first_pass_nodes = first_nodes;
                let prev_limit = self.node_limit;
                let prev_use_tt = self.use_tt;
                self.node_limit = retry_limit;
                self.use_tt = false;
                let retry = self.run_defender(board, max_plies, true, stop);
                self.node_limit = prev_limit;
                self.use_tt = prev_use_tt;
                let retry_nodes = match &retry {
                    SolveResult::Mate { nodes, .. } => *nodes,
                    SolveResult::NoMateWithinDepth { nodes } => *nodes,
                    SolveResult::Unknown { nodes } => *nodes,
                };
                self.retry_telemetry.retry_pass_nodes = retry_nodes;
                if let SolveResult::Mate { pv: pv2, nodes, .. } = &retry {
                    if !verify_def(pv2) {
                        return SolveResult::Unknown {
                            nodes: first_nodes + *nodes,
                        };
                    }
                }
                return match retry {
                    SolveResult::Mate { plies, pv, nodes } => SolveResult::Mate {
                        plies,
                        pv,
                        nodes: first_nodes + nodes,
                    },
                    SolveResult::NoMateWithinDepth { nodes } => SolveResult::NoMateWithinDepth {
                        nodes: first_nodes + nodes,
                    },
                    SolveResult::Unknown { nodes } => SolveResult::Unknown {
                        nodes: first_nodes + nodes,
                    },
                };
            }
        }
        result
    }

    fn run_defender(
        &mut self,
        board: &Board,
        max_plies: usize,
        clear_caches: bool,
        stop: Option<&AtomicBool>,
    ) -> SolveResult {
        if clear_caches {
            self.clear_caches();
            self.cached_attacker = Some(board.turn.opp());
        } else {
            self.ensure_cache_attacker(board.turn.opp());
        }
        self.rep_events = 0;
        self.undecided_events = 0;
        self.nodes = 0;
        self.aborted = false;
        let mut path = HashSet::new();
        path.insert(board.key());
        let found = if self.exclude_mudaai {
            self.search_excl_defender(board, max_plies, stop, &mut path)
        } else {
            self.search(board, max_plies, false, stop, &mut path)
        };
        match found {
            Some(pv) => SolveResult::Mate {
                plies: pv.len(),
                pv,
                nodes: self.nodes,
            },
            None if self.aborted || self.undecided_events > 0 => {
                SolveResult::Unknown { nodes: self.nodes }
            }
            None => SolveResult::NoMateWithinDepth { nodes: self.nodes },
        }
    }

    fn count_node(&mut self, stop: Option<&AtomicBool>) -> bool {
        self.nodes += 1;
        if self.nodes > self.node_limit {
            self.aborted = true;
            return false;
        }
        if self.nodes.is_multiple_of(1024) && self.cancelled(stop) {
            self.aborted = true;
            return false;
        }
        true
    }

    /// Nominal attacker node (OR): a checking move wins if the
    /// resulting defender node is mate (mudaai-exclusion) within `plies_left - 1`.
    fn search_excl_attacker(
        &mut self,
        board: &Board,
        plies_left: usize,
        stop: Option<&AtomicBool>,
        path: &mut HashSet<u64>,
    ) -> Option<Vec<Move>> {
        if !self.count_node(stop) {
            return None;
        }
        if plies_left == 0 {
            return None;
        }
        let key0 = ExactBoardKey::from_board(board);
        let rep0 = self.rep_events;
        let und0 = self.undecided_events;
        if self.tt_fail_hit(&key0, plies_left) {
            return None;
        }
        if let Some(pv) = self.tt_mate_pv(board, &key0, plies_left, true, path) {
            return Some(pv);
        }
        for mv in checking_moves(board) {
            let next = board.apply(mv);
            let key = next.key();
            if path.contains(&key) {
                self.rep_events += 1;
                continue; // repetition = attacker failure on this branch
            }
            path.insert(key);
            let sub = self.search_excl_defender(&next, plies_left - 1, stop, path);
            path.remove(&key);
            if self.aborted {
                return None;
            }
            if let Some(mut pv) = sub {
                let mut out = vec![mv];
                out.append(&mut pv);
                self.note_mate(key0, &out);
                return Some(out);
            }
        }
        self.note_fail(key0, plies_left, rep0, und0);
        None
    }

    /// Mudaai-exclusion defender node (AND), board in check.
    /// `plies_left` is the number of plies remaining starting with
    /// the defender's move.
    ///
    /// Semantics (v2, 2026-12-01, after the user pointed out that
    /// meaningful interpositions -- 中合 -- exist): a geometric
    /// interposition is *not* automatically excluded. For every
    /// interposition the search computes what it is worth:
    ///   - futile (無駄合): capturing it (the pair counting as
    ///     0 plies) still mates within the length the node's real
    ///     defences already force, or even counting it in full it
    ///     does not extend that length. Futile interpositions never
    ///     enter the PV; they are side-proven not to help.
    ///   - meaningful (中合): it extends the mate beyond the real
    ///     defences' length. It is then an ordinary defence: it
    ///     enters the PV together with the attacker's best response,
    ///     with all plies counted.
    ///   - escaping: no response mates -- the node is not mate.
    ///
    /// A node whose defences are all futile interpositions ends the
    /// PV only under the capture-collapsible criterion of
    /// `mudaai::is_mate_modulo` (the same criterion the independent
    /// verifier uses), never merely because blocks are ignorable:
    /// an ignorable block still costs real plies to answer, so
    /// ending the PV there would understate the length.
    fn search_excl_defender(
        &mut self,
        board: &Board,
        plies_left: usize,
        stop: Option<&AtomicBool>,
        path: &mut HashSet<u64>,
    ) -> Option<Vec<Move>> {
        if !self.count_node(stop) {
            return None;
        }
        let key0 = ExactBoardKey::from_board(board);
        let rep0 = self.rep_events;
        let und0 = self.undecided_events;
        if is_mated(board) {
            self.note_mate(key0, &[]);
            return Some(Vec::new());
        }
        if self.tt_fail_hit(&key0, plies_left) {
            return None;
        }
        if self.use_tt {
            self.cache_stats.mate_lookups += 1;
            if let Some(&(len, _)) = self.mate_memo.get(&key0) {
                if len == 0 {
                    self.cache_stats.mate_hits += 1;
                    return Some(Vec::new());
                }
                if len <= plies_left && len % 2 == 0 {
                    if let Some(pv) = self.reconstruct_pv(board, len, path) {
                        self.cache_stats.mate_hits += 1;
                        return Some(pv);
                    }
                }
            }
        }
        // Direct evasion generation: king moves and captures of the
        // checking piece are the real defences; moves and drops on
        // the checking ray are the interpositions. Exactly the legal
        // moves, partitioned, without filtering the full move list.
        let (real, inters) = evasion_moves(board);
        if real.is_empty() && inters.is_empty() {
            self.note_mate(key0, &[]);
            return Some(Vec::new());
        }
        // With no real defences, whether this node may end the PV
        // here (0 plies) is decided by the mate-modulo criterion, so
        // ask for the funded verdict (funded by this search's own
        // remaining budget: `mate_modulo_verdict`). `None` means the
        // modulo check itself stayed undecided: the position may
        // still be mate modulo mudaai, which the ply-counting
        // judgements below cannot be trusted to refute. In that case
        // keep looking for a concrete mating line, but any verdict
        // that would rest on "not mate modulo" (the 0-ply fail just
        // below, an escaping interposition in pass 2, the all-futile
        // termination) must stay undecided for this branch instead
        // of becoming a definite (and possibly cached) fail: the
        // node is marked via `undecided_events`, sibling branches
        // keep being explored, and the pass result is downgraded to
        // Unknown only if its verdict would rest on such a node.
        let mut modulo_undecided = false;
        if real.is_empty() {
            match self.mate_modulo_verdict(board, stop) {
                Some(true) => {
                    // Mate modulo mudaai costs 0 plies by definition, so it
                    // holds even with no plies left; check it before the
                    // budget guard and before judging blocks one by one.
                    self.note_mate(key0, &[]);
                    return Some(Vec::new());
                }
                Some(false) => {}
                None => modulo_undecided = true,
            }
        }
        if plies_left == 0 {
            if modulo_undecided {
                self.undecided_events += 1;
                return None;
            }
            self.note_fail(key0, plies_left, rep0, und0);
            return None;
        }
        // Pass 1: real defences. Every one must mate; the PV follows
        // the longest. L0 is the length the real defences force --
        // the yardstick for judging interpositions.
        let mut best: Option<Vec<Move>> = None;
        let mut best_len = 0usize;
        for mv in &real {
            let next = board.apply(*mv);
            let key = next.key();
            if path.contains(&key) {
                self.rep_events += 1;
                return None; // defender can repeat -> escapes mate
            }
            path.insert(key);
            let sub = self.search_excl_attacker(&next, plies_left - 1, stop, path);
            path.remove(&key);
            if self.aborted {
                return None;
            }
            match sub {
                None => {
                    self.note_fail(key0, plies_left, rep0, und0);
                    return None;
                }
                Some(mut pv) => {
                    let mut line = vec![*mv];
                    line.append(&mut pv);
                    if line.len() > best_len {
                        best_len = line.len();
                        best = Some(line);
                    }
                }
            }
        }
        let l0 = best_len;
        // Pass 2: interpositions, judged one by one.
        for d in &inters {
            match self.eval_interposition(board, key0, *d, plies_left, l0, stop, path) {
                Inter::Futile => {}
                Inter::Meaningful(pv) => {
                    if pv.len() > best_len {
                        best_len = pv.len();
                        best = Some(pv);
                    }
                }
                Inter::Escape => {
                    if modulo_undecided {
                        // The escape only proves "not mate within
                        // plies_left" if the position is not mate
                        // modulo, which is exactly what could not
                        // be decided. Keep this branch undecided.
                        self.undecided_events += 1;
                        return None;
                    }
                    self.note_fail(key0, plies_left, rep0, und0);
                    return None;
                }
                Inter::Aborted => return None,
            }
            if self.aborted {
                return None;
            }
        }
        if best.is_none() {
            // No real defences and every interposition futile: the
            // PV may end here only if the position is mate modulo
            // mudaai under the capture-collapsible criterion. Use
            // the funded verdict: if the modulo check stayed
            // undecided, the node is undecided -- never record or
            // return a definite fail for it.
            return match self.mate_modulo_verdict(board, stop) {
                Some(true) => {
                    self.note_mate(key0, &[]);
                    Some(Vec::new())
                }
                Some(false) => {
                    self.note_fail(key0, plies_left, rep0, und0);
                    None
                }
                None => {
                    self.undecided_events += 1;
                    None
                }
            };
        }
        let pv = best.unwrap_or_default();
        self.note_mate(key0, &pv);
        Some(pv)
    }

    /// Record a proven futility bound for interposition `d` at the
    /// defender node `node_key`, tagged with the ambient path the
    /// proof ran under (`path_snapshot`, taken at the entry of
    /// `eval_interposition`). No-op when the cache is disabled.
    fn record_futile(
        &mut self,
        node_key: ExactBoardKey,
        d: &Move,
        bound: usize,
        path_snapshot: &[u64],
    ) {
        if !self.use_futile_cache {
            return;
        }
        let key = (node_key, move_pack(d));
        if self.futile_cache.len() >= 80_000 && !self.futile_cache.contains_key(&key) {
            self.futile_cache.clear();
            self.cache_stats.cache_clears += 1;
        }
        self.futile_cache.insert(
            key,
            FutileEntry {
                bound,
                path: path_snapshot.to_vec(),
            },
        );
    }

    /// Judge one interposition `d` at a defender node whose real
    /// defences force a mate of length `l0` (0 when there are none).
    ///
    /// The sub-searches are bounded by what the judgement needs:
    /// the collapsed test only asks whether capturing mates within
    /// `l0`, and the futility probe of the full branch only whether
    /// it stays within `l0`. The unbounded branch value is computed
    /// only for an interposition that turns out meaningful.
    #[allow(clippy::too_many_arguments)]
    fn eval_interposition(
        &mut self,
        board: &Board,
        node_key: ExactBoardKey,
        d: Move,
        plies_left: usize,
        l0: usize,
        stop: Option<&AtomicBool>,
        path: &mut HashSet<u64>,
    ) -> Inter {
        // Ambient path at this node (root..=node), snapshotted once:
        // the guard's subset check and any entry recorded below are
        // both stated against it. The branch keys inserted during
        // the sub-searches are functions of (node, interposition,
        // response), so they are not part of the stored path.
        let path_snapshot: Vec<u64> = if self.use_futile_cache && self.futile_guard {
            let mut v: Vec<u64> = path.iter().copied().collect();
            v.sort_unstable();
            v
        } else {
            Vec::new()
        };
        if self.use_futile_cache {
            self.cache_stats.futile_lookups += 1;
            if let Some(e) = self.futile_cache.get(&(node_key, move_pack(&d))) {
                // Sennichite guard (Issue #23 S5): reuse the bound
                // only when it covers the yardstick *and* the
                // current path is a subset of the proving path.
                // Otherwise fall through and re-judge by search.
                if e.bound <= l0
                    && (!self.futile_guard || path.iter().all(|k| e.path.binary_search(k).is_ok()))
                {
                    self.cache_stats.futile_hits += 1;
                    return Inter::Futile;
                }
            }
        }
        let after = board.apply(d);
        let akey = after.key();
        if path.contains(&akey) {
            self.rep_events += 1;
            return Inter::Escape; // defender repeats -> not mate here
        }
        path.insert(akey);
        // Collapsed test (pair counts as 0 plies), bounded by l0:
        // some checking capture of the interposed piece leaves a
        // defender node mating within l0.
        let probe = l0.min(plies_left);
        for cap in checking_moves(&after) {
            if cap.from.is_none() || cap.to != d.to {
                continue;
            }
            let after_cap = after.apply(cap);
            let ckey = after_cap.key();
            if path.contains(&ckey) {
                self.rep_events += 1;
                continue;
            }
            path.insert(ckey);
            let sub = self.search_excl_defender(&after_cap, probe, stop, path);
            path.remove(&ckey);
            if self.aborted {
                path.remove(&akey);
                return Inter::Aborted;
            }
            if let Some(pv) = sub {
                self.record_futile(node_key, &d, pv.len(), &path_snapshot);
                path.remove(&akey);
                return Inter::Futile;
            }
        }
        // Futility probe of the full branch, bounded by l0: some
        // checking response mates with 2 + length <= l0.
        if l0 >= 2 {
            let sub_probe = (l0 - 2).min(plies_left - 2);
            for r in checking_moves(&after) {
                let after_r = after.apply(r);
                let rkey = after_r.key();
                if path.contains(&rkey) {
                    self.rep_events += 1;
                    continue;
                }
                path.insert(rkey);
                let sub = self.search_excl_defender(&after_r, sub_probe, stop, path);
                path.remove(&rkey);
                if self.aborted {
                    path.remove(&akey);
                    return Inter::Aborted;
                }
                if let Some(pv) = sub {
                    self.record_futile(node_key, &d, pv.len() + 2, &path_snapshot);
                    path.remove(&akey);
                    return Inter::Futile;
                }
            }
        }
        // Full branch at the node's real budget: the attacker
        // answers with the checking move that mates fastest.
        let mut best_full: Option<Vec<Move>> = None;
        if plies_left >= 2 {
            for r in checking_moves(&after) {
                let after_r = after.apply(r);
                let rkey = after_r.key();
                if path.contains(&rkey) {
                    self.rep_events += 1;
                    continue;
                }
                path.insert(rkey);
                let sub = self.search_excl_defender(&after_r, plies_left - 2, stop, path);
                path.remove(&rkey);
                if self.aborted {
                    path.remove(&akey);
                    return Inter::Aborted;
                }
                if let Some(mut subpv) = sub {
                    let mut line = vec![d, r];
                    line.append(&mut subpv);
                    if best_full
                        .as_ref()
                        .is_none_or(|b: &Vec<Move>| line.len() < b.len())
                    {
                        best_full = Some(line);
                        if best_full.as_ref().is_some_and(|b| b.len() <= 2) {
                            break; // cannot do better than block + mate
                        }
                    }
                }
            }
        }
        path.remove(&akey);
        match best_full {
            Some(pv) if pv.len() <= l0 => {
                self.record_futile(node_key, &d, pv.len(), &path_snapshot);
                Inter::Futile
            }
            Some(pv) => Inter::Meaningful(pv),
            None => Inter::Escape,
        }
    }

    /// AND/OR search. `attacker_turn` is true at OR nodes (checking side),
    /// false at AND nodes (defending side, currently in check).
    /// Returns the principal variation from this node if mate is forced
    /// within `plies_left`, assuming the defender chooses the longest defence.
    fn search(
        &mut self,
        board: &Board,
        plies_left: usize,
        attacker_turn: bool,
        stop: Option<&AtomicBool>,
        path: &mut HashSet<u64>,
    ) -> Option<Vec<Move>> {
        self.nodes += 1;
        if self.nodes > self.node_limit {
            self.aborted = true;
            return None;
        }
        if self.nodes.is_multiple_of(1024) && self.cancelled(stop) {
            self.aborted = true;
            return None;
        }
        let key0 = ExactBoardKey::from_board(board);
        let rep0 = self.rep_events;
        let und0 = self.undecided_events;
        if self.tt_fail_hit(&key0, plies_left) {
            return None;
        }
        if let Some(pv) = self.tt_mate_pv(board, &key0, plies_left, attacker_turn, path) {
            return Some(pv);
        }
        if attacker_turn {
            if plies_left == 0 {
                return None;
            }
            for mv in checking_moves(board) {
                let next = board.apply(mv);
                let key = next.key();
                if path.contains(&key) {
                    self.rep_events += 1;
                    continue; // repetition = attacker failure on this branch
                }
                if is_mated(&next) {
                    let out = vec![mv];
                    self.note_mate(key0, &out);
                    return Some(out);
                }
                if plies_left >= 2 {
                    path.insert(key);
                    let sub = self.search(&next, plies_left - 1, false, stop, path);
                    path.remove(&key);
                    if self.aborted {
                        return None;
                    }
                    if let Some(mut pv) = sub {
                        let mut out = vec![mv];
                        out.append(&mut pv);
                        self.note_mate(key0, &out);
                        return Some(out);
                    }
                }
            }
            self.note_fail(key0, plies_left, rep0, und0);
            None
        } else {
            // Defender node: board is in check by construction.
            // Direct evasion generation (king moves, captures of the
            // checker, interpositions) instead of filtering all moves.
            let (mut evasions, inters) = evasion_moves(board);
            evasions.extend(inters);
            if evasions.is_empty() {
                self.note_mate(key0, &[]);
                return Some(Vec::new()); // mated
            }
            if plies_left == 0 {
                return None;
            }
            // AND node: every evasion must lead to mate. Keep the longest
            // defence as the principal variation.
            let mut best: Option<Vec<Move>> = None;
            for mv in evasions {
                let next = board.apply(mv);
                let key = next.key();
                if path.contains(&key) {
                    self.rep_events += 1;
                    return None; // defender can repeat -> escapes mate
                }
                path.insert(key);
                let sub = self.search(&next, plies_left - 1, true, stop, path);
                path.remove(&key);
                if self.aborted {
                    return None;
                }
                match sub {
                    None => {
                        self.note_fail(key0, plies_left, rep0, und0);
                        return None; // this evasion escapes
                    }
                    Some(mut pv) => {
                        let mut line = vec![mv];
                        line.append(&mut pv);
                        if best.as_ref().is_none_or(|b| line.len() > b.len()) {
                            best = Some(line);
                        }
                    }
                }
            }
            if let Some(pv) = &best {
                let pv = pv.clone();
                self.note_mate(key0, &pv);
            }
            best
        }
    }
}

/// Independently verify a claimed mate (mudaai-exclusion) line: every attacker
/// move is a legal checking move, every defender move is legal, and
/// the final position is strict mate or mate modulo mudaai. This is
/// the verification for PVs produced in mudaai-exclusion mode.
pub fn verify_pv_excl(board: &Board, pv: &[Move]) -> bool {
    crate::mudaai::verify_line_modulo(board, pv)
}

/// Independent verification of a PV returned from a defender node
/// ([`Solver::solve_defender`]): the attacker is the side *not* to
/// move at `board`. An empty PV claims the position is already
/// strict mate or mate modulo mudaai; a non-empty PV must replay to
/// strict mate or mate modulo under the role-explicit line verifier.
fn verify_defender_pv(board: &Board, pv: &[Move]) -> bool {
    if pv.is_empty() {
        return is_mated(board) || crate::mudaai::is_mate_modulo(board);
    }
    crate::mudaai::verify_line_modulo_for(board, pv, board.turn.opp())
}

/// Independently verify a claimed mate line: every attacker move is a
/// legal checking move, every defender move is legal, and the final
/// position is mate. The attacker is the side to move at `board`.
pub fn verify_pv(board: &Board, pv: &[Move]) -> bool {
    verify_pv_for(board, pv, board.turn)
}

/// Role-explicit form of [`verify_pv`] (plan 0-2): `attacker` is the
/// attacking colour, which need not be the side to move -- a line can
/// start at a defender-to-move position. Whether a move counts as an
/// attacking move is decided by the actual side to move at each step,
/// not by index parity.
pub fn verify_pv_for(board: &Board, pv: &[Move], attacker: Color) -> bool {
    let mut cur = board.clone();
    for mv in pv {
        let legal = if cur.turn == attacker {
            checking_moves(&cur)
        } else {
            legal_moves(&cur)
        };
        if !legal.contains(mv) {
            return false;
        }
        cur = cur.apply(*mv);
    }
    // The mated king must be the defender's: a line that ends with
    // the *attacker* mated by a reverse check is not a mate line
    // (Phase 0.1-4).
    cur.turn == attacker.opp() && is_mated(&cur)
}
