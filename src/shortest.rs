//! Phase S: KomoringHeights v1.1.0-inspired depth-bounded df-pn+
//! shortest-mate search with upper/lower ply-bound transposition tables,
//! finite vs unconditional disproof separation, GHI-safe repetition
//! provenance, and `ProofDag` guidance.

use crate::board::{Board, Move, Z_SQ, Z_TURN};
use crate::control::{Control, StopReason};
use crate::dfpn::frontier_witness::FrontierHints;
use crate::dfpn::{gen_moves, order_checking_moves, INF};
use crate::movegen::{checking_moves, in_check, is_mated};
use crate::piece::{Color, Piece};
use crate::proof::{
    check_proof_dag_for_controlled, copy_subdag_into, index_proof_dag_controlled,
    verify_and_index_proof_dag_strict, verify_proof_dag_covering, ExactBoardKey, Proof, ProofDag,
    ProofId,
};
use crate::solver::verify_pv_for;
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[path = "shortest_tt.rs"]
pub(crate) mod shortest_tt;

const EST_DEPTH: usize = 3;
const EST_BUDGET: u64 = 1200;
const EST_CLAMP: u32 = 1_000_000;
const BATCH: usize = 6;
const DEFAULT_ARENA_CAP: usize = 2_000_000;

fn sat_add(a: u32, b: u32) -> u32 {
    a.saturating_add(b).min(INF)
}

fn board_only_key(board: &Board) -> u64 {
    let mut h = 0u64;
    for (i, sq) in board.squares.iter().enumerate() {
        if let Some(p) = sq {
            h ^= Z_SQ[p.kind.index() * 2 + (p.color == Color::White) as usize][i];
        }
    }
    if board.turn == Color::White {
        h ^= Z_TURN;
    }
    h
}

fn hand_leq(a: &[u8; 7], b: &[u8; 7]) -> bool {
    a.iter().zip(b.iter()).all(|(&x, &y)| x <= y)
}

/// Depth / mate-length encoding modelled on KomoringHeights `MateLen`.
/// Internally stores `len + 1` so `-1` (`MINUS_1`), `0` (`ZERO`), finite
/// depths `1..UNBOUNDED_MAX`, and infinity (`UNBOUNDED`) share a single total order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MateLen(u16);

impl MateLen {
    pub const UNBOUNDED_MAX: usize = 60_000;
    pub const MINUS_1: Self = Self(0);
    pub const ZERO: Self = Self(1);
    pub const UNBOUNDED: Self = Self(Self::UNBOUNDED_MAX as u16 + 1);
    pub const UNBOUNDED_PLUS_1: Self = Self(Self::UNBOUNDED_MAX as u16 + 2);

    /// Encode `plies` (`>= UNBOUNDED_MAX` saturates to `UNBOUNDED`).
    pub fn from_plies(plies: usize) -> Self {
        if plies >= Self::UNBOUNDED_MAX {
            Self::UNBOUNDED
        } else {
            Self(plies as u16 + 1)
        }
    }

    /// True if this represents unbounded (`+infinity`).
    pub fn is_unbounded(self) -> bool {
        self.0 >= Self::UNBOUNDED.0
    }

    /// Returns finite ply count, or `None` for `MINUS_1` and `UNBOUNDED`.
    pub fn plies(self) -> Option<usize> {
        if self == Self::MINUS_1 || self.is_unbounded() {
            None
        } else {
            Some((self.0 - 1) as usize)
        }
    }

    /// Add `k` plies, preserving `UNBOUNDED` as a fixed point.
    pub fn add_plies(self, k: u16) -> Self {
        if self.is_unbounded() {
            self
        } else {
            Self(self.0.saturating_add(k).min(Self::UNBOUNDED.0))
        }
    }

    /// Subtract `k` plies, preserving `UNBOUNDED - k == UNBOUNDED` (KH invariant).
    pub fn sub_plies(self, k: u16) -> Self {
        if self.is_unbounded() {
            Self::UNBOUNDED
        } else {
            Self(self.0.saturating_sub(k))
        }
    }
}

/// Strategy controlling shortest-mate post-proof minimization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MinimizationPolicy {
    /// Phase S default: KH bounded df-pn+ seeded with `ProofDag` interior
    /// proven upper bounds + attack move-ordering hints (no pruning of
    /// shorter lines outside the initial DAG).
    #[default]
    ProofDagGuided,
    /// KomoringHeights-equivalent baseline: bounded df-pn+ with shared
    /// upper/lower TT bounds and hand dominance, without `ProofDag` seeding
    /// or move-ordering hints.
    KhBoundedDfpn,
    /// Legacy exhaustive AND/OR iterative deepening (`Solver::solve`),
    /// retained for controlled ablation.
    LegacyAndOr,
}

/// Policy controlling whether certified acyclic disproofs from the initial
/// df-pn arena may be seeded into `SharedBounds` before shortening (Item 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisproofSeedPolicy {
    /// Default: start minimization with an empty disproof table (completely immune
    /// to C5 stale/history-dependent flag leakage from initial df-pn).
    #[default]
    Off,
    /// Seed only strictly acyclic checkless-terminal fixpoint disproofs from the
    /// initial df-pn arena (never trusting `history_dependent`, `dom`, or `tt`).
    CertifiedAcyclic,
}

/// Statistics collected across bounded shortening iterations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShortestStats {
    pub iterations: usize,
    pub bounded_visits: u64,
    pub bounded_nodes: usize,
    pub est_nodes: u64,
    pub proof_reuse_hits: u64,
    pub disproof_reuse_hits: u64,
    pub disproof_entries: usize,
    pub proof_entries: usize,
    pub ghi_aborts: u64,
    pub ghi_repairs: u64,
    pub seeded_disproofs: usize,
}

/// Outcome of `minimize_strict_mate_*`.
#[derive(Debug, Clone)]
pub enum ShortestOutcome {
    /// `strict_plies` is proven both achievable (`proof_dag` strictly valid
    /// with max plies `== strict_plies`) and minimal (`strict_plies == 1` or
    /// path-independently disproven at `strict_plies - 2`).
    ExactMinimal {
        strict_plies: usize,
        pv: Vec<Move>,
        proof_dag: Arc<ProofDag>,
        stats: ShortestStats,
    },
    /// Minimization stopped before certifying minimality (resource cap,
    /// cancellation, deadline, GHI ambiguity, or invalid entry state).
    Incomplete {
        best_plies: usize,
        best_pv: Option<Vec<Move>>,
        best_proof: Option<Arc<ProofDag>>,
        stop_reason: Option<StopReason>,
        stats: ShortestStats,
    },
}

#[derive(Clone, Copy, Debug)]
struct BoundEntry {
    disproven_len: MateLen,
    proven_len: MateLen,
}

impl Default for BoundEntry {
    fn default() -> Self {
        Self {
            disproven_len: MateLen::MINUS_1,
            proven_len: MateLen::UNBOUNDED_PLUS_1,
        }
    }
}

#[derive(Clone)]
struct BoundedDomEntry {
    squares: [Option<Piece>; 81],
    turn: Color,
    atk: [u8; 7],
    def: [u8; 7],
    disproven_len: MateLen,
}

#[derive(Clone)]
struct IndexedProof {
    exact_plies: usize,
    dag: Arc<ProofDag>,
    proof_id: ProofId,
    attack_move: Option<Move>,
}

/// Persistent `(disproven_len, proven_len)` transposition table plus finite/unbounded
/// dominance disproof cache bound to a single `attacker: Color`.
///
/// Unverified external disproof insertion is intentionally disallowed: external callers
/// must use [`SharedBounds::record_verified_disproof`].
/// A certified unbounded disproof fact transferred verbatim from the
/// proof TT (Method A). Keyed by board hashes with attacker-relative
/// packed hand bounds, exactly as stored in the proof TT entry: the
/// fact covers a query position with the same board whose attacker
/// hand is component-wise `<= hand_atk` and whose defender hand is
/// component-wise `>= hand_def` (the proof TT's own dominance
/// coverage rule). The bounds are never widened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransferredDisproof {
    pub key_lo: u64,
    pub key_hi: u64,
    pub is_or: bool,
    pub hand_atk: u32,
    pub hand_def: u32,
}

#[cfg(test)]
thread_local! {
    static INJECT_RECONCILE_FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static INJECT_CLONE_WORKER_PANIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static INJECT_SHRINK_BUDGET_SQUEEZE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub struct SharedBounds {
    attacker: Color,
    entries: HashMap<ExactBoardKey, BoundEntry>,
    dom: HashMap<u64, Vec<BoundedDomEntry>>,
    proofs: HashMap<ExactBoardKey, IndexedProof>,
    entries_tracker: crate::proof::HashMemTracker,
    dom_tracker: crate::proof::HashMemTracker,
    proofs_tracker: crate::proof::HashMemTracker,
    use_dominance: bool,
    transferred: Vec<TransferredDisproof>,
    mem_budget: Option<Arc<shortest_tt::SharedMemBudget>>,
    reserved_bytes: usize,
    #[cfg(test)]
    rollback_count: usize,
    #[cfg(test)]
    last_shrink_pre_reserved: usize,
    #[cfg(test)]
    shrink_skipped_count: usize,
}

impl SharedBounds {
    pub fn new(attacker: Color, use_dominance: bool) -> Self {
        Self {
            attacker,
            entries: HashMap::new(),
            dom: HashMap::new(),
            proofs: HashMap::new(),
            entries_tracker: crate::proof::HashMemTracker::new(),
            dom_tracker: crate::proof::HashMemTracker::new(),
            proofs_tracker: crate::proof::HashMemTracker::new(),
            use_dominance,
            transferred: Vec::new(),
            mem_budget: None,
            reserved_bytes: 0,
            #[cfg(test)]
            rollback_count: 0,
            #[cfg(test)]
            last_shrink_pre_reserved: 0,
            #[cfg(test)]
            shrink_skipped_count: 0,
        }
    }

    /// Record a certified unbounded disproof transferred verbatim
    /// from the proof TT (Method A). The only producer is
    /// `TtSolver::export_disproof_facts`, which exports live terminal
    /// (`dn == 0`, `pn != 0`) entries only, so no estimate ever enters
    /// through this path.
    ///
    /// Soundness basis: a `dn == 0` entry is stored only from a clear
    /// aggregation (every child certified with `dh` present and no
    /// history dependence) or from a true leaf, and the store path
    /// forces the history-dependence flag off for terminal values, so
    /// repetition-derived disproofs — generated history-dependent and
    /// never satisfying the clear condition — cannot be among the
    /// exported facts. The facts are seeded into every minimization
    /// iteration's `BoundedTt` by `seed_bounds_into_tt` with
    /// `disproven_len = MateLen::UNBOUNDED`, under the same dominance
    /// coverage rule the proof TT itself used; the bounds are never
    /// widened.
    ///
    /// Residual risk: unlike [`SharedBounds::record_verified_disproof`]
    /// and the `CertifiedAcyclic` seeding path, this transfer performs
    /// no independent certificate re-verification at record time; it
    /// relies on the proof TT's store discipline — the same trust the
    /// engine itself places in its internal disproof lookups, but
    /// weaker than the root `NoMate` verification boundary, which
    /// re-verifies a `DisproofCertificate` without consulting the TT.
    /// If the proof TT's history-dependence propagation or hand-bounds
    /// composition contained an implementation error, this path has no
    /// independent check that would catch it. The exposure is limited
    /// to the minimality claim (L2): the root verdict (mate existence,
    /// L1) and the certified upper bound never depend on the seeds,
    /// because every bound improvement in the minimization loop still
    /// passes the proof-DAG verification; a wrong seed can only make
    /// the bounded search report a disproof at `best - 2` that does
    /// not hold, i.e. corrupt `pv_minimal`. Note also that
    /// dominance-routed disproofs are conditionally sound under the
    /// GHI stopgap (AGENTS.md Theorem 2 caveat).
    ///
    /// The transfer is gated by `DfpnSolver::set_tt_disproof_transfer`
    /// (default on, adopted after the 50-problem benchmark in
    /// Issue #25 comment 7391190509).
    pub(crate) fn record_transferred_disproof(&mut self, fact: TransferredDisproof) {
        self.transferred.push(fact);
    }

    pub(crate) fn transferred_disproofs(&self) -> &[TransferredDisproof] {
        &self.transferred
    }

    pub fn attacker(&self) -> Color {
        self.attacker
    }

    pub(crate) fn use_dominance(&self) -> bool {
        self.use_dominance
    }

    /// Verify `board` cannot force mate for `self.attacker` within `dlen` plies
    /// (for finite `dlen`: via an isolated path-independent bounded search; for
    /// `MateLen::UNBOUNDED`: only when `board.turn == self.attacker` has zero legal
    /// checking moves), and record it only if verified.
    pub fn record_verified_disproof(
        &mut self,
        board: &Board,
        dlen: MateLen,
        ctl: &mut Control,
    ) -> Result<bool, StopReason> {
        ctl.check_now()?;
        if dlen == MateLen::MINUS_1 {
            return Ok(false);
        }
        if dlen.is_unbounded() {
            if board.turn == self.attacker && checking_moves(board).is_empty() {
                self.record_disproof(board, MateLen::UNBOUNDED);
                return Ok(true);
            }
            return Ok(false);
        }

        let root_is_attacker = board.turn == self.attacker;
        let mut isolated = SharedBounds::new(self.attacker, self.use_dominance);
        let mut checker =
            BoundedDfpn::new(board, root_is_attacker, dlen, &mut isolated, false, ctl);
        if checker.nodes[0].state != NodeState::Terminal && !checker.aborted {
            checker.search(0, INF, INF);
        }
        if let Some(reason) = checker.stop_reason {
            return Err(reason);
        }
        let verified = checker.nodes[0].dn == 0 && checker.nodes[0].rep_deps.is_empty();
        if verified {
            let final_dlen = checker.nodes[0].disproven_len.max(dlen);
            self.record_disproof(board, final_dlen);
        }
        Ok(verified)
    }

    pub(crate) fn record_certified_unbounded_disproof(&mut self, board: &Board) {
        self.record_disproof(board, MateLen::UNBOUNDED);
    }

    fn record_unbounded_disproof(&mut self, board: &Board) {
        self.record_disproof(board, MateLen::UNBOUNDED);
    }

    /// Default maximum non-root disproof entries retained in `SharedBounds`
    /// (matching Method A's transfer cap). With persistent `BoundedTt`
    /// (Track A), the TT itself retains millions of disproofs in fixed memory;
    /// capping `SharedBounds` prevents unbounded `ExactBoardKey` +
    /// `BoundedDomEntry` heap growth (e.g., `z038` reaching 561 MiB RSS in 20s).
    /// Override via `RT_SHARED_BOUNDS_CAP` for speed/memory ablation experiments.
    const DEFAULT_MAX_NON_ROOT_DISPROOFS: usize = 16_384;

    pub(super) fn max_non_root_disproofs() -> usize {
        use std::sync::OnceLock;
        static CAP: OnceLock<usize> = OnceLock::new();
        *CAP.get_or_init(|| {
            std::env::var("RT_SHARED_BOUNDS_CAP")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(Self::DEFAULT_MAX_NON_ROOT_DISPROOFS)
        })
    }

    #[inline]
    fn sb_vec_growth_peak<T>(len: usize, cap: usize) -> usize {
        if len == cap {
            cap.max(4)
                .saturating_mul(2)
                .saturating_mul(std::mem::size_of::<T>())
        } else {
            0
        }
    }

    fn ensure_budget_for_growth(&mut self, extra_bytes: usize) -> bool {
        let target = self.own_estimated_bytes().saturating_add(extra_bytes);
        if target > self.reserved_bytes {
            let delta = target - self.reserved_bytes;
            if let Some(ref mb) = self.mem_budget {
                if !mb.try_reserve(delta) {
                    return false;
                }
            }
            self.reserved_bytes = target;
        }
        true
    }

    fn sync_reserved_down(&mut self) {
        let actual = self.own_estimated_bytes();
        if self.reserved_bytes > actual {
            let release = self.reserved_bytes - actual;
            if let Some(ref mb) = self.mem_budget {
                mb.release(release);
            }
            self.reserved_bytes = actual;
        }
    }

    fn reconcile_or_rollback(&mut self) -> bool {
        #[cfg(test)]
        if INJECT_RECONCILE_FAIL.with(|f| f.replace(false)) {
            return false;
        }
        let actual = self.own_estimated_bytes();
        if actual > self.reserved_bytes {
            let delta = actual - self.reserved_bytes;
            if let Some(ref mb) = self.mem_budget {
                if !mb.try_reserve(delta) {
                    return false;
                }
            }
            self.reserved_bytes = actual;
        } else if self.reserved_bytes > actual {
            let release = self.reserved_bytes - actual;
            if let Some(ref mb) = self.mem_budget {
                mb.release(release);
            }
            self.reserved_bytes = actual;
        }
        true
    }

    fn record_disproof(&mut self, board: &Board, dlen: MateLen) {
        self.record_disproof_with_priority(board, dlen, true);
    }

    fn record_disproof_non_root(&mut self, board: &Board, dlen: MateLen) {
        self.record_disproof_with_priority(board, dlen, false);
    }

    fn record_disproof_with_priority(&mut self, board: &Board, dlen: MateLen, force: bool) {
        if dlen == MateLen::MINUS_1 {
            return;
        }
        let key = ExactBoardKey::from_board(board);
        let is_new_entry = !self.entries.contains_key(&key);
        if !force && self.entries.len() >= Self::max_non_root_disproofs() && is_new_entry {
            return;
        }
        if is_new_entry {
            let old_entries_cap = self.entries.capacity();
            let old_entries_hwm = self.entries_tracker.bytes();
            if self.mem_budget.is_some() {
                let extra = self
                    .entries_tracker
                    .growth_peak::<(ExactBoardKey, BoundEntry)>(
                        self.entries.len(),
                        old_entries_cap,
                    );
                if !self.ensure_budget_for_growth(extra) {
                    // Skip caching rather than exceeding the shared memory budget.
                    return;
                }
            }
            self.entries.insert(
                key,
                BoundEntry {
                    disproven_len: dlen,
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                },
            );
            self.entries_tracker
                .observe::<(ExactBoardKey, BoundEntry)>(self.entries.capacity());
            if self.mem_budget.is_some() && !self.reconcile_or_rollback() {
                #[cfg(test)]
                {
                    self.rollback_count += 1;
                }
                self.entries.remove(&key);
                if self.entries.is_empty() {
                    self.entries = HashMap::new();
                    self.entries_tracker.reset();
                } else if self.entries_tracker.bytes() > old_entries_hwm
                    && self.reserve_for_rollback_shrink(old_entries_hwm)
                {
                    let cap_before_shrink = self.entries.capacity();
                    self.entries.shrink_to(old_entries_cap);
                    if self.entries.capacity() < cap_before_shrink {
                        self.entries_tracker
                            .set_after_shrink::<(ExactBoardKey, BoundEntry)>(
                                self.entries.capacity(),
                            );
                    }
                }
                self.sync_reserved_down();
                return;
            }
        } else {
            let entry = self.entries.get_mut(&key).expect("contains_key was true");
            if entry.proven_len <= dlen {
                // Never violate disproven_len < proven_len.
                return;
            }
            if dlen > entry.disproven_len {
                entry.disproven_len = dlen;
            }
        }
        if self.use_dominance {
            let bkey = board_only_key(board);
            let atk = *board.hand(self.attacker);
            let def = *board.hand(self.attacker.opp());
            let is_new_bkey = !self.dom.contains_key(&bkey);
            if is_new_bkey {
                let old_dom_cap = self.dom.capacity();
                let old_dom_hwm = self.dom_tracker.bytes();
                if self.mem_budget.is_some() {
                    let outer_extra = self
                        .dom_tracker
                        .growth_peak::<(u64, Vec<BoundedDomEntry>)>(self.dom.len(), old_dom_cap);
                    let vec_initial = Self::sb_vec_growth_peak::<BoundedDomEntry>(0, 0);
                    if !self.ensure_budget_for_growth(outer_extra.saturating_add(vec_initial)) {
                        return;
                    }
                }
                self.dom.insert(
                    bkey,
                    vec![BoundedDomEntry {
                        squares: board.squares,
                        turn: board.turn,
                        atk,
                        def,
                        disproven_len: dlen,
                    }],
                );
                self.dom_tracker
                    .observe::<(u64, Vec<BoundedDomEntry>)>(self.dom.capacity());
                if self.mem_budget.is_some() && !self.reconcile_or_rollback() {
                    #[cfg(test)]
                    {
                        self.rollback_count += 1;
                    }
                    self.dom.remove(&bkey);
                    if self.dom.is_empty() {
                        self.dom = HashMap::new();
                        self.dom_tracker.reset();
                    } else if self.dom_tracker.bytes() > old_dom_hwm
                        && self.reserve_for_rollback_shrink(old_dom_hwm)
                    {
                        let cap_before_shrink = self.dom.capacity();
                        self.dom.shrink_to(old_dom_cap);
                        if self.dom.capacity() < cap_before_shrink {
                            self.dom_tracker
                                .set_after_shrink::<(u64, Vec<BoundedDomEntry>)>(
                                    self.dom.capacity(),
                                );
                        }
                    }
                    self.sync_reserved_down();
                }
            } else {
                let mut need_push = false;
                if let Some(list) = self.dom.get_mut(&bkey) {
                    for existing in list.iter_mut() {
                        if existing.turn == board.turn
                            && existing.squares == board.squares
                            && existing.atk == atk
                            && existing.def == def
                        {
                            if dlen > existing.disproven_len {
                                existing.disproven_len = dlen;
                            }
                            return;
                        }
                    }
                    if list.len() < 16 {
                        need_push = true;
                    }
                }
                if need_push {
                    let old_list_cap = self.dom.get(&bkey).map_or(0, |list| list.capacity());
                    if self.mem_budget.is_some() {
                        let extra = self.dom.get(&bkey).map_or(0, |list| {
                            Self::sb_vec_growth_peak::<BoundedDomEntry>(list.len(), old_list_cap)
                        });
                        if !self.ensure_budget_for_growth(extra) {
                            return;
                        }
                    }
                    if let Some(list) = self.dom.get_mut(&bkey) {
                        list.push(BoundedDomEntry {
                            squares: board.squares,
                            turn: board.turn,
                            atk,
                            def,
                            disproven_len: dlen,
                        });
                    }
                    if self.mem_budget.is_some() && !self.reconcile_or_rollback() {
                        #[cfg(test)]
                        {
                            self.rollback_count += 1;
                        }
                        let need_shrink = if let Some(list) = self.dom.get_mut(&bkey) {
                            list.pop();
                            list.capacity() > old_list_cap
                        } else {
                            false
                        };
                        if need_shrink {
                            let old_list_bytes =
                                old_list_cap.saturating_mul(std::mem::size_of::<BoundedDomEntry>());
                            if self.reserve_for_rollback_shrink(old_list_bytes) {
                                if let Some(list) = self.dom.get_mut(&bkey) {
                                    list.shrink_to(old_list_cap);
                                }
                            }
                        }
                        self.sync_reserved_down();
                    }
                }
            }
        }
    }

    fn record_proven(
        &mut self,
        key: ExactBoardKey,
        plen: MateLen,
        dag: Option<(Arc<ProofDag>, ProofId, Option<Move>)>,
    ) {
        if plen.is_unbounded() {
            return;
        }
        if !self.entries.contains_key(&key) {
            let old_entries_cap = self.entries.capacity();
            let old_entries_hwm = self.entries_tracker.bytes();
            if self.mem_budget.is_some() {
                let extra = self
                    .entries_tracker
                    .growth_peak::<(ExactBoardKey, BoundEntry)>(
                        self.entries.len(),
                        old_entries_cap,
                    );
                if !self.ensure_budget_for_growth(extra) {
                    return;
                }
            }
            self.entries.insert(
                key,
                BoundEntry {
                    disproven_len: MateLen::MINUS_1,
                    proven_len: plen,
                },
            );
            self.entries_tracker
                .observe::<(ExactBoardKey, BoundEntry)>(self.entries.capacity());
            if self.mem_budget.is_some() && !self.reconcile_or_rollback() {
                #[cfg(test)]
                {
                    self.rollback_count += 1;
                }
                self.entries.remove(&key);
                if self.entries.is_empty() {
                    self.entries = HashMap::new();
                    self.entries_tracker.reset();
                } else if self.entries_tracker.bytes() > old_entries_hwm
                    && self.reserve_for_rollback_shrink(old_entries_hwm)
                {
                    let cap_before_shrink = self.entries.capacity();
                    self.entries.shrink_to(old_entries_cap);
                    if self.entries.capacity() < cap_before_shrink {
                        self.entries_tracker
                            .set_after_shrink::<(ExactBoardKey, BoundEntry)>(
                                self.entries.capacity(),
                            );
                    }
                }
                self.sync_reserved_down();
                return;
            }
        } else {
            let entry = self.entries.get_mut(&key).expect("contains_key was true");
            if plen <= entry.disproven_len {
                return;
            }
            if plen < entry.proven_len {
                entry.proven_len = plen;
            }
        }
        if let (Some(p), Some((dag, proof_id, attack_move))) = (plen.plies(), dag) {
            if !self.proofs.contains_key(&key) {
                let old_proofs_cap = self.proofs.capacity();
                let old_proofs_hwm = self.proofs_tracker.bytes();
                if self.mem_budget.is_some() {
                    let extra = self
                        .proofs_tracker
                        .growth_peak::<(ExactBoardKey, IndexedProof)>(
                            self.proofs.len(),
                            old_proofs_cap,
                        );
                    if !self.ensure_budget_for_growth(extra) {
                        return;
                    }
                }
                self.proofs.insert(
                    key,
                    IndexedProof {
                        exact_plies: p,
                        dag,
                        proof_id,
                        attack_move,
                    },
                );
                self.proofs_tracker
                    .observe::<(ExactBoardKey, IndexedProof)>(self.proofs.capacity());
                if self.mem_budget.is_some() && !self.reconcile_or_rollback() {
                    #[cfg(test)]
                    {
                        self.rollback_count += 1;
                    }
                    self.proofs.remove(&key);
                    if self.proofs.is_empty() {
                        self.proofs = HashMap::new();
                        self.proofs_tracker.reset();
                    } else if self.proofs_tracker.bytes() > old_proofs_hwm
                        && self.reserve_for_rollback_shrink(old_proofs_hwm)
                    {
                        let cap_before_shrink = self.proofs.capacity();
                        self.proofs.shrink_to(old_proofs_cap);
                        if self.proofs.capacity() < cap_before_shrink {
                            self.proofs_tracker
                                .set_after_shrink::<(ExactBoardKey, IndexedProof)>(
                                    self.proofs.capacity(),
                                );
                        }
                    }
                    self.sync_reserved_down();
                }
            } else if let Some(cur) = self.proofs.get_mut(&key) {
                if p < cur.exact_plies {
                    *cur = IndexedProof {
                        exact_plies: p,
                        dag: Arc::clone(&dag),
                        proof_id,
                        attack_move,
                    };
                }
            }
        }
    }

    /// Current known `(disproven_len, proven_len)` interval at `board` (`FinalRange`).
    /// Returns unknown interval if `attacker != self.attacker`.
    pub fn final_range(&self, board: &Board, attacker: Color) -> (MateLen, MateLen) {
        if attacker != self.attacker {
            return (MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1);
        }
        let key = ExactBoardKey::from_board(board);
        let (mut dlen, plen) = self
            .entries
            .get(&key)
            .map_or((MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1), |e| {
                (e.disproven_len, e.proven_len)
            });
        if self.use_dominance {
            let bkey = board_only_key(board);
            if let Some(list) = self.dom.get(&bkey) {
                let atk = board.hand(self.attacker);
                let def = board.hand(self.attacker.opp());
                for e in list {
                    if e.turn == board.turn
                        && e.squares == board.squares
                        && hand_leq(atk, &e.atk)
                        && hand_leq(&e.def, def)
                        && e.disproven_len > dlen
                    {
                        dlen = e.disproven_len;
                    }
                }
            }
        }
        (dlen, plen)
    }

    fn disproven_bound(&self, board: &Board, key: &ExactBoardKey) -> MateLen {
        let mut best = self
            .entries
            .get(key)
            .map_or(MateLen::MINUS_1, |e| e.disproven_len);
        if self.use_dominance {
            let bkey = board_only_key(board);
            if let Some(list) = self.dom.get(&bkey) {
                let atk = board.hand(self.attacker);
                let def = board.hand(self.attacker.opp());
                for e in list {
                    if e.turn == board.turn
                        && e.squares == board.squares
                        && hand_leq(atk, &e.atk)
                        && hand_leq(&e.def, def)
                        && e.disproven_len > best
                    {
                        best = e.disproven_len;
                    }
                }
            }
        }
        best
    }

    pub fn disproof_entries(&self) -> usize {
        self.entries
            .values()
            .filter(|e| e.disproven_len > MateLen::MINUS_1)
            .count()
    }

    pub fn proof_entries(&self) -> usize {
        self.proofs.len()
    }

    /// Lightweight per-worker `SharedBounds` clone: carries `attacker`,
    /// `use_dominance`, and (when `include_proofs` is true) shallow `Arc`
    /// clones of indexed proofs, while leaving `entries`/`dom`/`transferred`
    /// empty because worker `BoundedTt` tables are seeded directly from the
    /// parent `SharedBounds`.
    fn clone_for_worker(
        &self,
        include_proofs: bool,
        mem_budget: Option<Arc<shortest_tt::SharedMemBudget>>,
    ) -> Result<Self, StopReason> {
        let (proofs, proofs_tracker, reserved_bytes) = if include_proofs {
            let map_bytes = self.proofs_map_bytes();
            let mut guard =
                shortest_tt::BudgetReservationGuard::try_reserve(mem_budget.clone(), map_bytes)?;
            let cloned = self.proofs.clone();
            let actual_tracker = crate::proof::HashMemTracker::from_cap::<(
                ExactBoardKey,
                IndexedProof,
            )>(cloned.capacity());
            let actual_bytes = actual_tracker.bytes();
            if actual_bytes > map_bytes {
                if let Err(e) = guard.try_reserve_additional(actual_bytes - map_bytes) {
                    drop(cloned);
                    return Err(e);
                }
            } else if map_bytes > actual_bytes {
                guard.release(map_bytes - actual_bytes);
            }
            #[cfg(test)]
            if INJECT_CLONE_WORKER_PANIC.with(|f| f.replace(false)) {
                panic!("injected clone_for_worker panic");
            }
            guard.disarm();
            (cloned, actual_tracker, actual_bytes)
        } else {
            (HashMap::new(), crate::proof::HashMemTracker::new(), 0)
        };
        Ok(Self {
            attacker: self.attacker,
            entries: HashMap::new(),
            dom: HashMap::new(),
            proofs,
            entries_tracker: crate::proof::HashMemTracker::new(),
            dom_tracker: crate::proof::HashMemTracker::new(),
            proofs_tracker,
            use_dominance: self.use_dominance,
            transferred: Vec::new(),
            mem_budget,
            reserved_bytes,
            #[cfg(test)]
            rollback_count: 0,
            #[cfg(test)]
            last_shrink_pre_reserved: 0,
            #[cfg(test)]
            shrink_skipped_count: 0,
        })
    }

    /// Releases pre-insert growth headroom down to the post-insert footprint,
    /// then reserves `old_bytes` for old+new coexistence during `shrink_to`.
    /// Returns `true` only when the coexistence reservation succeeds.
    fn reserve_for_rollback_shrink(&mut self, old_bytes: usize) -> bool {
        self.sync_reserved_down();
        #[cfg(test)]
        let _squeeze_guard = if INJECT_SHRINK_BUDGET_SQUEEZE.with(|f| f.replace(false)) {
            self.mem_budget.as_ref().and_then(|mb| {
                let rem = mb
                    .limit_bytes
                    .saturating_sub(mb.used_bytes.load(Ordering::Acquire));
                shortest_tt::BudgetReservationGuard::try_reserve(Some(Arc::clone(mb)), rem).ok()
            })
        } else {
            None
        };
        let ok = self.ensure_budget_for_growth(old_bytes);
        #[cfg(test)]
        if ok {
            self.last_shrink_pre_reserved =
                self.mem_budget.as_ref().map_or(self.reserved_bytes, |mb| {
                    mb.used_bytes.load(Ordering::Acquire)
                });
        } else {
            self.shrink_skipped_count += 1;
        }
        #[cfg(test)]
        drop(_squeeze_guard);
        ok
    }

    pub(super) fn proofs_map_bytes(&self) -> usize {
        self.proofs_tracker.bytes()
    }

    pub(crate) fn own_estimated_bytes(&self) -> usize {
        let entries_bytes = self.entries_tracker.bytes();
        let dom_outer = self.dom_tracker.bytes();
        let dom_inner: usize = self
            .dom
            .values()
            .map(|v| v.capacity() * std::mem::size_of::<BoundedDomEntry>())
            .sum();
        let proofs_map = self.proofs_map_bytes();
        let transferred_bytes =
            self.transferred.capacity() * std::mem::size_of::<TransferredDisproof>();
        entries_bytes
            .saturating_add(dom_outer)
            .saturating_add(dom_inner)
            .saturating_add(proofs_map)
            .saturating_add(transferred_bytes)
    }

    pub(crate) fn estimated_bytes(&self) -> usize {
        let mut seen_dags: HashSet<usize> = HashSet::new();
        let mut proofs_dags = 0usize;
        for ip in self.proofs.values() {
            let ptr = Arc::as_ptr(&ip.dag) as usize;
            if seen_dags.insert(ptr) {
                proofs_dags = proofs_dags.saturating_add(ip.dag.estimated_bytes());
            }
        }
        self.own_estimated_bytes().saturating_add(proofs_dags)
    }
}

impl Drop for SharedBounds {
    fn drop(&mut self) {
        if let Some(ref mb) = self.mem_budget {
            mb.release(self.reserved_bytes);
        }
    }
}

// Payloads are consumed by `BoundedDfpn::extract_proof_dag`, retained for
// the arena engine's verifier role (see the note on `extract_proof_dag`).
#[allow(dead_code)]
#[derive(Clone)]
enum BoundedLeafProof {
    Mated,
    OnePly(Move),
    Tree(Proof),
    SubDag(Arc<ProofDag>, ProofId),
}

#[derive(Clone, PartialEq)]
enum NodeState {
    Unexpanded,
    Expanded {
        moves: Vec<Move>,
        children: Vec<(Move, usize)>,
    },
    Terminal,
}

#[derive(Clone)]
struct BNode {
    board: Board,
    key: ExactBoardKey,
    rem: MateLen,
    attacker: bool,
    pn: u32,
    dn: u32,
    state: NodeState,
    proven_len: MateLen,
    disproven_len: MateLen,
    /// Sorted-free set of `(recursion_depth, exact_board_key)` ancestors on the
    /// active stack whose path-repetition leaves contributed to this disproof.
    /// Empty iff the disproof is independent of all ancestors above this node.
    rep_deps: Vec<(usize, ExactBoardKey)>,
    leaf_proof: Option<BoundedLeafProof>,
}

struct EstOut {
    pn: u32,
    dn: u32,
    proof: Option<(usize, Proof)>,
    rep_deps: Vec<(usize, ExactBoardKey)>,
}

#[allow(clippy::too_many_arguments)]
fn bounded_estimate(
    board: &Board,
    attacker: bool,
    rem: MateLen,
    depth: usize,
    ctl: &mut Control,
    path_keys: &mut Vec<ExactBoardKey>,
    bounds: &SharedBounds,
    hints: &mut FrontierHints,
) -> EstOut {
    if ctl.step().is_err() {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    let bkey = ExactBoardKey::from_board(board);
    if let Some(rd) = path_keys.iter().position(|&k| k == bkey) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: vec![(rd, bkey)],
        };
    }
    if !attacker && is_mated(board) {
        return EstOut {
            pn: 0,
            dn: INF,
            proof: Some((0, Proof::Mated)),
            rep_deps: Vec::new(),
        };
    }
    if rem <= MateLen::ZERO {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if rem <= bounds.disproven_bound(board, &bkey) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if cfg!(feature = "research-frontier-witness")
        && depth == 0
        && rem > MateLen::ZERO
        && hints.has_witness(board, attacker)
    {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    let moves = gen_moves(board, attacker);
    hints.generated += 1;
    if cfg!(feature = "research-frontier-witness") && depth == 0 {
        hints.remember(board, attacker, &moves);
    }
    if moves.is_empty() {
        return if attacker {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: Vec::new(),
            }
        } else if in_check(board, board.turn) {
            EstOut {
                pn: 0,
                dn: INF,
                proof: Some((0, Proof::Mated)),
                rep_deps: Vec::new(),
            }
        } else {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: Vec::new(),
            }
        };
    }
    if !attacker && rem <= MateLen::from_plies(1) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if depth == 0 {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }

    let cur_depth = path_keys.len();
    path_keys.push(bkey);
    let rem_c = rem.sub_plies(1);
    let mut out = if attacker {
        let mut pn = INF;
        let mut dn = 0u32;
        let mut proven: Option<(usize, Proof)> = None;
        let mut all_reps: Vec<(usize, ExactBoardKey)> = Vec::new();
        let mut aborted_loop = false;
        for mv in moves {
            if ctl.stop_reason().is_some() {
                aborted_loop = true;
                break;
            }
            let cb = board.apply(mv);
            let c = bounded_estimate(&cb, false, rem_c, depth - 1, ctl, path_keys, bounds, hints);
            for dep in c.rep_deps {
                if dep.0 < cur_depth && !all_reps.contains(&dep) {
                    all_reps.push(dep);
                }
            }
            if ctl.stop_reason().is_some() {
                aborted_loop = true;
                break;
            }
            if c.pn == 0 {
                if let Some((cp, cproof)) = c.proof {
                    let cand = (
                        1 + cp,
                        Proof::Attack {
                            mv,
                            child: Box::new(cproof),
                        },
                    );
                    if proven.as_ref().is_none_or(|(bp, _)| cand.0 < *bp) {
                        proven = Some(cand);
                    }
                }
                pn = 0;
                dn = INF;
                break;
            }
            if c.pn < pn {
                pn = c.pn;
            }
            dn = sat_add(dn, c.dn);
        }
        if pn == 0 {
            EstOut {
                pn: 0,
                dn: INF,
                proof: proven,
                rep_deps: Vec::new(),
            }
        } else if dn == 0 && !aborted_loop {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: all_reps,
            }
        } else {
            EstOut {
                pn: pn.clamp(1, EST_CLAMP),
                dn: dn.clamp(1, EST_CLAMP),
                proof: None,
                rep_deps: Vec::new(),
            }
        }
    } else {
        let mut pn = 0u32;
        let mut dn = INF;
        let mut disproven_reps: Option<Vec<(usize, ExactBoardKey)>> = None;
        let mut all_proven = true;
        let mut max_plies = 0usize;
        let mut replies: Vec<(Move, Proof)> = Vec::with_capacity(moves.len());
        for mv in moves {
            if ctl.stop_reason().is_some() {
                all_proven = false;
                break;
            }
            let cb = board.apply(mv);
            let c = bounded_estimate(&cb, true, rem_c, depth - 1, ctl, path_keys, bounds, hints);
            if ctl.stop_reason().is_some() {
                all_proven = false;
                break;
            }
            if c.dn == 0 {
                let mut deps = Vec::new();
                for dep in c.rep_deps {
                    if dep.0 < cur_depth && !deps.contains(&dep) {
                        deps.push(dep);
                    }
                }
                disproven_reps = Some(deps);
                all_proven = false;
                break;
            }
            if c.dn < dn {
                dn = c.dn;
            }
            pn = sat_add(pn, c.pn);
            if c.pn == 0 {
                if let Some((cp, cproof)) = c.proof {
                    if 1 + cp > max_plies {
                        max_plies = 1 + cp;
                    }
                    replies.push((mv, cproof));
                } else {
                    all_proven = false;
                }
            } else {
                all_proven = false;
            }
        }
        if let Some(deps) = disproven_reps {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: deps,
            }
        } else if all_proven {
            EstOut {
                pn: 0,
                dn: INF,
                proof: Some((max_plies, Proof::Defend { replies })),
                rep_deps: Vec::new(),
            }
        } else {
            EstOut {
                pn: pn.clamp(1, EST_CLAMP),
                dn: dn.clamp(1, EST_CLAMP),
                proof: None,
                rep_deps: Vec::new(),
            }
        }
    };
    path_keys.pop();
    if out.pn == 0 && out.proof.is_none() {
        out.pn = 1;
        out.dn = 1;
    }
    out
}

struct BoundedDfpn<'a, 'c> {
    nodes: Vec<BNode>,
    arena_index: HashMap<(ExactBoardKey, MateLen), usize>,
    on_path: HashSet<usize>,
    path_keys: Vec<ExactBoardKey>,
    bounds: &'a mut SharedBounds,
    use_proof_guidance: bool,
    hints: FrontierHints,
    ctl: &'a mut Control<'c>,
    visits: u64,
    est_nodes: u64,
    proof_reuse_hits: u64,
    disproof_reuse_hits: u64,
    // Read by the minimization loop before the BoundedTtDfpn port; the TT
    // engine folds path-guard aborts into its `hd` result flag instead.
    #[allow(dead_code)]
    ghi_aborts: u64,
    ghi_repairs: u64,
    aborted: bool,
    stop_reason: Option<StopReason>,
}

impl<'a, 'c> BoundedDfpn<'a, 'c> {
    fn new(
        board: &Board,
        root_is_attacker: bool,
        rem: MateLen,
        bounds: &'a mut SharedBounds,
        use_proof_guidance: bool,
        ctl: &'a mut Control<'c>,
    ) -> Self {
        let mut s = Self {
            nodes: Vec::new(),
            arena_index: HashMap::new(),
            on_path: HashSet::new(),
            path_keys: Vec::new(),
            bounds,
            use_proof_guidance,
            hints: FrontierHints::default(),
            ctl,
            visits: 0,
            est_nodes: 0,
            proof_reuse_hits: 0,
            disproof_reuse_hits: 0,
            ghi_aborts: 0,
            ghi_repairs: 0,
            aborted: false,
            stop_reason: None,
        };
        let root_idx = s.create_node(board.clone(), root_is_attacker, rem, true);
        debug_assert_eq!(root_idx, 0);
        s
    }

    fn check_budget(&mut self) -> bool {
        if self.aborted {
            return false;
        }
        if self.nodes.len() > DEFAULT_ARENA_CAP {
            self.aborted = true;
            self.stop_reason = Some(StopReason::MemoryBudget);
            return false;
        }
        if let Err(reason) = self.ctl.step() {
            self.aborted = true;
            self.stop_reason = Some(reason);
            return false;
        }
        true
    }

    fn rep_deps_match_path(&self, deps: &[(usize, ExactBoardKey)]) -> bool {
        deps.iter()
            .all(|(rd, rkey)| self.path_keys.get(*rd) == Some(rkey))
    }

    fn get_or_make_child(&mut self, parent_idx: usize, mv: Move) -> usize {
        let child_board = self.nodes[parent_idx].board.apply(mv);
        let attacker = !self.nodes[parent_idx].attacker;
        let rem = self.nodes[parent_idx].rem.sub_plies(1);
        let key = ExactBoardKey::from_board(&child_board);

        // Path repetition takes precedence: repetition on current stack is a
        // path-dependent leaf anchored at its ancestor depth.
        if let Some(rd) = self.path_keys.iter().position(|&k| k == key) {
            let idx = self.nodes.len();
            self.nodes.push(BNode {
                board: child_board,
                key,
                rem,
                attacker,
                pn: INF,
                dn: 0,
                state: NodeState::Terminal,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: rem,
                rep_deps: vec![(rd, key)],
                leaf_proof: None,
            });
            return idx;
        }

        if let Some(&existing) = self.arena_index.get(&(key, rem)) {
            if self.nodes[existing].attacker == attacker {
                let valid =
                    if self.nodes[existing].dn == 0 && !self.nodes[existing].rep_deps.is_empty() {
                        self.rep_deps_match_path(&self.nodes[existing].rep_deps)
                    } else {
                        true
                    };
                if valid {
                    return existing;
                }
                // Cross-path repetition mismatch: create unshared node on this path.
                self.ghi_repairs += 1;
                return self.create_node(child_board, attacker, rem, false);
            }
        }

        self.create_node(child_board, attacker, rem, true)
    }

    fn create_node(&mut self, board: Board, attacker: bool, rem: MateLen, register: bool) -> usize {
        let key = ExactBoardKey::from_board(&board);
        let idx = self.nodes.len();

        let (
            mut pn,
            mut dn,
            mut state,
            mut proven_len,
            mut disproven_len,
            mut rep_deps,
            mut leaf_proof,
        ) = (
            1u32,
            1u32,
            NodeState::Unexpanded,
            MateLen::UNBOUNDED_PLUS_1,
            MateLen::MINUS_1,
            Vec::new(),
            None,
        );

        if !attacker && is_mated(&board) {
            pn = 0;
            dn = INF;
            state = NodeState::Terminal;
            proven_len = MateLen::ZERO;
            leaf_proof = Some(BoundedLeafProof::Mated);
        } else if rem <= MateLen::ZERO {
            pn = INF;
            dn = 0;
            state = NodeState::Terminal;
            disproven_len = MateLen::ZERO;
        } else if !attacker && rem <= MateLen::from_plies(1) {
            // Defender node has legal evasions only if not mated; wait: if mated
            // we returned above! Could defender stalemate without check? In tsume
            // defender is always in check at defender nodes, still double check `in_check`.
            let legal = crate::movegen::legal_moves(&board);
            if legal.is_empty() && in_check(&board, board.turn) {
                pn = 0;
                dn = INF;
                state = NodeState::Terminal;
                proven_len = MateLen::ZERO;
                leaf_proof = Some(BoundedLeafProof::Mated);
            } else {
                pn = INF;
                dn = 0;
                state = NodeState::Terminal;
                disproven_len = MateLen::from_plies(1);
            }
        } else if let Some(ip) = self.bounds.proofs.get(&key) {
            let ip_len = MateLen::from_plies(ip.exact_plies);
            if ip_len <= rem {
                pn = 0;
                dn = INF;
                state = NodeState::Terminal;
                proven_len = ip_len;
                leaf_proof = Some(BoundedLeafProof::SubDag(Arc::clone(&ip.dag), ip.proof_id));
                self.proof_reuse_hits += 1;
            }
        }

        if state == NodeState::Unexpanded {
            let dbound = self.bounds.disproven_bound(&board, &key);
            if rem <= dbound {
                pn = INF;
                dn = 0;
                state = NodeState::Terminal;
                disproven_len = dbound;
                self.disproof_reuse_hits += 1;
            } else if attacker && rem == MateLen::from_plies(1) {
                let checks = checking_moves(&board);
                let has_checks = !checks.is_empty();
                let mut found_mate = None;
                for mv in checks {
                    let nb = board.apply(mv);
                    if is_mated(&nb) {
                        found_mate = Some(mv);
                        break;
                    }
                }
                state = NodeState::Terminal;
                if let Some(mv) = found_mate {
                    pn = 0;
                    dn = INF;
                    proven_len = MateLen::from_plies(1);
                    leaf_proof = Some(BoundedLeafProof::OnePly(mv));
                } else {
                    pn = INF;
                    dn = 0;
                    if has_checks {
                        disproven_len = MateLen::from_plies(1);
                        if register {
                            self.bounds.record_disproof(&board, disproven_len);
                        }
                    } else {
                        disproven_len = MateLen::UNBOUNDED;
                        if register {
                            self.bounds.record_unbounded_disproof(&board);
                        }
                    }
                }
            } else if let Some(rem_plies) = rem.plies().or(Some(EST_DEPTH)) {
                let depth_cap = EST_DEPTH.min(rem_plies);
                let mut est_ctl = self.ctl.sub_budget(EST_BUDGET);
                let est = bounded_estimate(
                    &board,
                    attacker,
                    rem,
                    depth_cap,
                    &mut est_ctl,
                    &mut self.path_keys,
                    self.bounds,
                    &mut self.hints,
                );
                self.est_nodes += est_ctl.nodes_used();
                self.ctl.absorb_child(&est_ctl);
                if let Some(reason) = self.ctl.stop_reason() {
                    self.aborted = true;
                    self.stop_reason = Some(reason);
                }
                pn = est.pn;
                dn = est.dn;
                if pn == 0 {
                    if let Some((plies, p)) = est.proof {
                        let plen = MateLen::from_plies(plies);
                        if plen <= rem {
                            state = NodeState::Terminal;
                            proven_len = plen;
                            leaf_proof = Some(BoundedLeafProof::Tree(p));
                        } else {
                            pn = 1;
                            dn = 1;
                        }
                    } else {
                        pn = 1;
                        dn = 1;
                    }
                } else if dn == 0 {
                    let depth_here = self.path_keys.len();
                    let deps: Vec<_> = est
                        .rep_deps
                        .into_iter()
                        .filter(|&(rd, _)| rd < depth_here)
                        .collect();
                    rep_deps = deps;
                    state = NodeState::Terminal;
                    disproven_len = rem;
                    if rep_deps.is_empty() && register {
                        self.bounds.record_disproof(&board, disproven_len);
                    }
                }
            }
        }

        self.nodes.push(BNode {
            board,
            key,
            rem,
            attacker,
            pn,
            dn,
            state,
            proven_len,
            disproven_len,
            rep_deps,
            leaf_proof,
        });
        if register {
            self.arena_index.insert((key, rem), idx);
        }
        idx
    }

    fn expand(&mut self, idx: usize) {
        let board = self.nodes[idx].board.clone();
        let attacker = self.nodes[idx].attacker;
        let rem = self.nodes[idx].rem;
        let key = self.nodes[idx].key;
        let mut moves = gen_moves(&board, attacker);
        if moves.is_empty() {
            if !attacker && in_check(&board, board.turn) {
                self.nodes[idx].pn = 0;
                self.nodes[idx].dn = INF;
                self.nodes[idx].proven_len = MateLen::ZERO;
                self.nodes[idx].leaf_proof = Some(BoundedLeafProof::Mated);
            } else {
                self.nodes[idx].pn = INF;
                self.nodes[idx].dn = 0;
                self.nodes[idx].disproven_len = MateLen::UNBOUNDED;
                self.bounds.record_unbounded_disproof(&board);
            }
            self.nodes[idx].state = NodeState::Terminal;
            return;
        }
        if attacker && self.use_proof_guidance {
            if let Some(ip) = self.bounds.proofs.get(&key) {
                if let Some(hint_mv) = ip.attack_move {
                    if let Some(pos) = moves.iter().position(|&m| m == hint_mv) {
                        if pos != 0 {
                            moves.swap(0, pos);
                        }
                    }
                }
            }
        }
        // Extra safety: non-mated defender with <= 1 ply left cannot mate.
        if !attacker && rem <= MateLen::from_plies(1) {
            self.nodes[idx].pn = INF;
            self.nodes[idx].dn = 0;
            self.nodes[idx].disproven_len = rem;
            self.nodes[idx].state = NodeState::Terminal;
            self.bounds.record_disproof(&board, rem);
            return;
        }

        let first_n = moves.len().min(BATCH);
        let mut children = Vec::with_capacity(first_n);
        for &mv in &moves[..first_n] {
            let c = self.get_or_make_child(idx, mv);
            children.push((mv, c));
        }
        self.nodes[idx].state = NodeState::Expanded { moves, children };
    }

    fn create_batch(&mut self, idx: usize) {
        let (start, end, batch) = match &self.nodes[idx].state {
            NodeState::Expanded { moves, children } => {
                let s = children.len();
                let e = moves.len().min(s + BATCH);
                (s, e, moves[s..e].to_vec())
            }
            _ => return,
        };
        if start >= end {
            return;
        }
        let mut added = Vec::with_capacity(batch.len());
        for mv in batch {
            let c = self.get_or_make_child(idx, mv);
            added.push((mv, c));
        }
        if let NodeState::Expanded { children, .. } = &mut self.nodes[idx].state {
            children.extend(added);
        }
    }

    fn search(&mut self, idx: usize, thpn: u32, thdn: u32) {
        self.visits += 1;
        if !self.check_budget() {
            return;
        }
        if self.nodes[idx].state == NodeState::Terminal
            || self.nodes[idx].pn == 0
            || (self.nodes[idx].dn == 0 && self.rep_deps_match_path(&self.nodes[idx].rep_deps))
        {
            return;
        }
        let key = self.nodes[idx].key;
        self.path_keys.push(key);
        self.on_path.insert(idx);
        self.search_inner(idx, thpn, thdn);
        self.on_path.remove(&idx);
        self.path_keys.pop();
    }

    fn search_inner(&mut self, idx: usize, thpn: u32, thdn: u32) {
        let attacker = self.nodes[idx].attacker;
        let rem = self.nodes[idx].rem;
        let my_depth = self.path_keys.len() - 1;

        loop {
            if !self.check_budget() {
                return;
            }
            if self.nodes[idx].state == NodeState::Unexpanded {
                self.expand(idx);
                if self.nodes[idx].state == NodeState::Terminal {
                    return;
                }
            }

            // Verify any cached/shared dn==0 children that depended on repetition
            // ancestors still match the active path.
            let mut repaired = false;
            if let NodeState::Expanded { children, .. } = &self.nodes[idx].state {
                let snapshot: Vec<(usize, Move, usize)> = children
                    .iter()
                    .enumerate()
                    .map(|(i, &(m, c))| (i, m, c))
                    .collect();
                for (slot, mv, c) in snapshot {
                    if self.nodes[c].dn == 0
                        && !self.nodes[c].rep_deps.is_empty()
                        && !self.rep_deps_match_path(&self.nodes[c].rep_deps)
                    {
                        let child_board = self.nodes[idx].board.apply(mv);
                        let rem_c = rem.sub_plies(1);
                        self.ghi_repairs += 1;
                        let fresh = self.create_node(child_board, !attacker, rem_c, false);
                        if let NodeState::Expanded { children, .. } = &mut self.nodes[idx].state {
                            children[slot].1 = fresh;
                        }
                        repaired = true;
                        break;
                    }
                }
            }
            if repaired {
                continue;
            }

            let (total_moves, children) = match &self.nodes[idx].state {
                NodeState::Expanded { moves, children } => (moves.len(), children.clone()),
                NodeState::Terminal => return,
                NodeState::Unexpanded => unreachable!(),
            };
            let pending = total_moves - children.len();

            // Treat any child whose key already appears on the active path as a
            // virtual repetition leaf (pn = INF, dn = 0, finite disproof = rem - 1)
            // without mutating shared arena entries.
            let (mut pn_n, mut dn_n) = if attacker {
                let mut min_pn = INF;
                let mut sum_dn = 0u32;
                for &(_, c) in &children {
                    if self.path_keys.contains(&self.nodes[c].key) {
                        min_pn = min_pn.min(INF);
                        sum_dn = sat_add(sum_dn, 0);
                    } else {
                        min_pn = min_pn.min(self.nodes[c].pn);
                        sum_dn = sat_add(sum_dn, self.nodes[c].dn);
                    }
                }
                for _ in 0..pending {
                    min_pn = min_pn.min(1);
                    sum_dn = sat_add(sum_dn, 1);
                }
                (min_pn, sum_dn)
            } else {
                let mut sum_pn = 0u32;
                let mut min_dn = INF;
                for &(_, c) in &children {
                    if self.path_keys.contains(&self.nodes[c].key) {
                        sum_pn = INF;
                        min_dn = 0;
                    } else {
                        sum_pn = sat_add(sum_pn, self.nodes[c].pn);
                        min_dn = min_dn.min(self.nodes[c].dn);
                    }
                }
                for _ in 0..pending {
                    sum_pn = sat_add(sum_pn, 1);
                    min_dn = min_dn.min(1);
                }
                (sum_pn, min_dn)
            };

            // If every generated child on an OR node failed with dn == 0 while
            // pending == 0, aggregate rep_deps + bounded disproven_len.
            if pn_n == 0 {
                let plen = if attacker {
                    children
                        .iter()
                        .filter(|&&(_, c)| {
                            self.nodes[c].pn == 0 && !self.path_keys.contains(&self.nodes[c].key)
                        })
                        .map(|&(_, c)| self.nodes[c].proven_len.add_plies(1))
                        .min()
                        .unwrap_or(rem)
                } else {
                    children
                        .iter()
                        .map(|&(_, c)| self.nodes[c].proven_len.add_plies(1))
                        .max()
                        .unwrap_or(rem)
                };
                self.nodes[idx].pn = 0;
                self.nodes[idx].dn = INF;
                self.nodes[idx].proven_len = plen;
                self.nodes[idx].rep_deps.clear();
                self.bounds.record_proven(self.nodes[idx].key, plen, None);
                return;
            }
            if dn_n == 0 {
                let mut deps: Vec<(usize, ExactBoardKey)> = Vec::new();
                let mut all_unbounded = true;
                let mut best_dlen = if attacker {
                    MateLen::UNBOUNDED
                } else {
                    MateLen::MINUS_1
                };
                if attacker {
                    for &(_, c) in &children {
                        if let Some(rd) =
                            self.path_keys.iter().position(|&k| k == self.nodes[c].key)
                        {
                            all_unbounded = false;
                            if rem < best_dlen {
                                best_dlen = rem;
                            }
                            if rd < my_depth {
                                let d = (rd, self.nodes[c].key);
                                if !deps.contains(&d) {
                                    deps.push(d);
                                }
                            }
                            continue;
                        }
                        for &d in &self.nodes[c].rep_deps {
                            if d.0 < my_depth && !deps.contains(&d) {
                                deps.push(d);
                            }
                        }
                        if !self.nodes[c].disproven_len.is_unbounded() {
                            all_unbounded = false;
                            let cand = self.nodes[c].disproven_len.add_plies(1);
                            if cand < best_dlen {
                                best_dlen = cand;
                            }
                        }
                    }
                } else {
                    // Pick a disproven (or on-path cycle) child; prefer one without rep_deps.
                    let chosen = children
                        .iter()
                        .filter_map(|&(_, c)| {
                            let cyc = self.path_keys.iter().position(|&k| k == self.nodes[c].key);
                            if cyc.is_none() && self.nodes[c].dn != 0 {
                                return None;
                            }
                            let has_deps = if let Some(rd) = cyc {
                                rd < my_depth
                            } else {
                                !self.nodes[c].rep_deps.is_empty()
                            };
                            let unbounded =
                                cyc.is_none() && self.nodes[c].disproven_len.is_unbounded();
                            Some((has_deps, !unbounded, c, cyc))
                        })
                        .min_by_key(|&(has_deps, not_unbounded, _, _)| (has_deps, not_unbounded));
                    if let Some((_, _, c, cyc)) = chosen {
                        if let Some(rd) = cyc {
                            all_unbounded = false;
                            best_dlen = rem;
                            if rd < my_depth {
                                deps.push((rd, self.nodes[c].key));
                            }
                        } else {
                            for &d in &self.nodes[c].rep_deps {
                                if d.0 < my_depth && !deps.contains(&d) {
                                    deps.push(d);
                                }
                            }
                            if !self.nodes[c].disproven_len.is_unbounded() {
                                all_unbounded = false;
                                best_dlen = self.nodes[c].disproven_len.add_plies(1);
                            }
                        }
                    }
                }
                let final_dlen = if all_unbounded {
                    MateLen::UNBOUNDED
                } else {
                    best_dlen.max(rem)
                };
                self.nodes[idx].pn = INF;
                self.nodes[idx].dn = 0;
                self.nodes[idx].disproven_len = final_dlen;
                self.nodes[idx].rep_deps = deps;
                if self.nodes[idx].rep_deps.is_empty() {
                    let b = self.nodes[idx].board.clone();
                    self.bounds.record_disproof(&b, final_dlen);
                }
                return;
            }

            self.nodes[idx].pn = pn_n;
            self.nodes[idx].dn = dn_n;

            if pn_n >= thpn || dn_n >= thdn {
                return;
            }

            let key_val = |s: &Self, c: usize| {
                if s.path_keys.contains(&s.nodes[c].key) {
                    if attacker {
                        INF
                    } else {
                        0
                    }
                } else if attacker {
                    s.nodes[c].pn
                } else {
                    s.nodes[c].dn
                }
            };
            let mut best = usize::MAX;
            let mut best_key = INF;
            for &(_, c) in &children {
                if self.nodes[c].state == NodeState::Terminal
                    || self.nodes[c].pn == 0
                    || self.nodes[c].dn == 0
                    || self.on_path.contains(&c)
                    || self.path_keys.contains(&self.nodes[c].key)
                {
                    continue;
                }
                let k = key_val(self, c);
                if k < best_key {
                    best_key = k;
                    best = c;
                }
            }
            if pending > 0 && (best == usize::MAX || best_key > 1) {
                self.create_batch(idx);
                continue;
            }
            if best == usize::MAX {
                return;
            }
            let mut second_val = if pending > 0 { 1 } else { INF };
            for &(_, c) in &children {
                if c == best {
                    continue;
                }
                let k = key_val(self, c);
                if k < second_val {
                    second_val = k;
                }
            }
            let (bpn, bdn) = (self.nodes[best].pn, self.nodes[best].dn);
            let (thpn_c, thdn_c) = if attacker {
                (
                    thpn.min(second_val.saturating_add(1).min(INF)),
                    thdn.saturating_sub(dn_n).saturating_add(bdn).min(INF),
                )
            } else {
                (
                    thpn.saturating_sub(pn_n).saturating_add(bpn).min(INF),
                    thdn.min(second_val.saturating_add(1).min(INF)),
                )
            };
            if bpn >= thpn_c || bdn >= thdn_c {
                // Local stall (rare under virtual=1): refresh thresholds once by
                // re-reading or returning.
                pn_n = self.nodes[idx].pn;
                dn_n = self.nodes[idx].dn;
                if pn_n >= thpn || dn_n >= thdn {
                    return;
                }
                return;
            }
            self.search(best, thpn_c, thdn_c);
            if self.aborted {
                return;
            }
        }
    }

    // Retained: `BoundedDfpn` still serves as the isolated verifier inside
    // `SharedBounds::record_verified_disproof`; its extraction path is no
    // longer on the minimization hot path since the BoundedTtDfpn port
    // (the TT engine extracts through `shortest_tt::BoundedTtDfpn`).
    #[allow(dead_code)]
    fn extract_proof_dag(&self, ctl: &mut Control) -> Result<Option<ProofDag>, StopReason> {
        struct ExtractCtx<'e, 'c> {
            out: &'e mut ProofDag,
            arena_cache: &'e mut HashMap<usize, ProofId>,
            subdag_maps: &'e mut HashMap<usize, HashMap<ProofId, ProofId>>,
            visiting: &'e mut HashSet<usize>,
            ctl: &'e mut Control<'c>,
        }

        fn rec(
            solver: &BoundedDfpn<'_, '_>,
            idx: usize,
            depth: usize,
            ctx: &mut ExtractCtx<'_, '_>,
        ) -> Result<Option<ProofId>, StopReason> {
            ctx.ctl.step()?;
            if depth > 400 {
                return Ok(None);
            }
            if let Some(&pid) = ctx.arena_cache.get(&idx) {
                return Ok(Some(pid));
            }
            let node = &solver.nodes[idx];
            if node.pn != 0 {
                return Ok(None);
            }
            if !ctx.visiting.insert(idx) {
                return Ok(None);
            }
            let res = match &node.state {
                NodeState::Terminal | NodeState::Unexpanded => {
                    if !node.attacker && is_mated(&node.board) {
                        Ok(Some(ProofDag::MATED_ID))
                    } else {
                        match &node.leaf_proof {
                            Some(BoundedLeafProof::Mated) => Ok(Some(ProofDag::MATED_ID)),
                            Some(BoundedLeafProof::OnePly(mv)) => {
                                Ok(Some(ctx.out.add_attack(*mv, ProofDag::MATED_ID)))
                            }
                            Some(BoundedLeafProof::Tree(p)) => Ok(Some(intern_tree(ctx.out, p))),
                            Some(BoundedLeafProof::SubDag(src, src_id)) => {
                                let map = ctx
                                    .subdag_maps
                                    .entry(Arc::as_ptr(src) as usize)
                                    .or_default();
                                let mut lv = HashSet::new();
                                copy_subdag_into(src, *src_id, ctx.out, map, &mut lv, ctx.ctl)
                            }
                            None => Ok(None),
                        }
                    }
                }
                NodeState::Expanded { moves, children } => {
                    if !node.attacker && moves.is_empty() && is_mated(&node.board) {
                        Ok(Some(ProofDag::MATED_ID))
                    } else if !node.attacker && children.len() != moves.len() {
                        Ok(None)
                    } else if node.attacker {
                        // Pick proven child with smallest proven_len first.
                        let mut cands: Vec<(MateLen, Move, usize)> = children
                            .iter()
                            .filter(|&&(_, c)| solver.nodes[c].pn == 0)
                            .map(|&(mv, c)| (solver.nodes[c].proven_len, mv, c))
                            .collect();
                        cands.sort_by_key(|&(len, _, _)| len);
                        let mut found = None;
                        for (_, mv, c) in cands {
                            if let Some(sub) = rec(solver, c, depth + 1, ctx)? {
                                found = Some(ctx.out.add_attack(mv, sub));
                                break;
                            }
                        }
                        Ok(found)
                    } else {
                        let mut replies = Vec::with_capacity(children.len());
                        let mut ok = true;
                        for &(mv, c) in children {
                            if solver.nodes[c].pn != 0 {
                                ok = false;
                                break;
                            }
                            match rec(solver, c, depth + 1, ctx)? {
                                Some(sub) => replies.push((mv, sub)),
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            Ok(Some(ctx.out.add_defend(replies)))
                        } else {
                            Ok(None)
                        }
                    }
                }
            };
            ctx.visiting.remove(&idx);
            if let Ok(Some(pid)) = res {
                ctx.arena_cache.insert(idx, pid);
            }
            res
        }

        fn intern_tree(out: &mut ProofDag, p: &Proof) -> ProofId {
            match p {
                Proof::Mated => ProofDag::MATED_ID,
                Proof::Attack { mv, child } => {
                    let cid = intern_tree(out, child);
                    out.add_attack(*mv, cid)
                }
                Proof::Defend { replies } => {
                    let out_replies = replies
                        .iter()
                        .map(|(mv, sub)| (*mv, intern_tree(out, sub)))
                        .collect();
                    out.add_defend(out_replies)
                }
            }
        }

        let mut out = ProofDag::new();
        let mut arena_cache = HashMap::new();
        let mut subdag_maps = HashMap::new();
        let mut visiting = HashSet::new();
        let root_opt = {
            let mut ctx = ExtractCtx {
                out: &mut out,
                arena_cache: &mut arena_cache,
                subdag_maps: &mut subdag_maps,
                visiting: &mut visiting,
                ctl,
            };
            rec(self, 0, 0, &mut ctx)?
        };
        match root_opt {
            Some(root_pid) => {
                out.set_root(root_pid);
                Ok(Some(out))
            }
            None => Ok(None),
        }
    }
}

/// Fallback cluster count for the per-iteration bounded-search TT:
/// used when an explicit `RT_MIN_TT_CLUSTERS` is unparseable, and as
/// the effective default when the D1 large capacity is opted out
/// (`RT_MIN_TT_LARGE=0`, see [`min_tt_large_capacity`]). The
/// historical `1 << 15` (≈12 MiB).
const DEFAULT_MIN_TT_CLUSTERS: usize = 1 << 15;

/// Cluster count for the per-iteration bounded-search TT when
/// `RT_MIN_TT_CLUSTERS` is unset and the D1 large capacity is in
/// effect (the default, see [`min_tt_large_capacity`]): `1 << 18`
/// clusters (2,097,152 slots, ≈100 MiB). P3 stage 1 (D1): the
/// stalling probes of the six L2-unreached works need 0.94M–2.10M
/// unique states against the historical default's 262,144 slots, so
/// they thrash on eviction and re-expansion; capacity and aggregation
/// are complementary there, not substitutes (the largest probe still
/// fills ≈99.99% of this capacity). Design and experiment record:
/// Issue #25 (P3 analysis).
const LARGE_MIN_TT_CLUSTERS: usize = 1 << 18;

/// P3 stage 1 (D1): when true and `RT_MIN_TT_CLUSTERS` is unset, the
/// per-iteration bounded-search TT defaults to
/// [`LARGE_MIN_TT_CLUSTERS`] instead of [`DEFAULT_MIN_TT_CLUSTERS`].
/// An explicit `RT_MIN_TT_CLUSTERS` always wins over the flag (see
/// [`resolve_min_tt_clusters_with_large`]).
///
/// Default **on** (the default-on adoption followed the formal
/// regression: verdicts and certified bounds unchanged on all works,
/// minimal-mate reach 44/50 → 48/50 cold and warm, total time −25.6%
/// cold / −36.1% warm; the cost is memory — peak RSS up to ≈507 MiB
/// in the bench — and a small per-iteration initialization increase.
/// Records: Issue #25, P3 stage 1 regression reports). Set
/// `RT_MIN_TT_LARGE=0` (or `false`) to restore the historical
/// capacity — and its per-iteration initialization cost —
/// byte-identically.
fn min_tt_large_capacity() -> bool {
    use std::sync::OnceLock;
    static CFG: OnceLock<bool> = OnceLock::new();
    *CFG.get_or_init(|| {
        std::env::var("RT_MIN_TT_LARGE")
            .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
            .unwrap_or(true)
    })
}

/// Resolve a raw `RT_MIN_TT_CLUSTERS` value to the effective cluster count.
///
/// Returns the effective count and, when the requested value cannot be
/// honored exactly, a warning describing the adjustment. Parseable values go
/// through [`shortest_tt::clamp_cluster_count`] — the same rule the argument
/// path (`BoundedTt::with_clusters`) applies — so an oversized request
/// clamps to `MAX_TT_CLUSTERS` instead of silently falling back to the
/// default. The pre-fix filter silently discarded out-of-range requests,
/// which discarded the operator's intent and silently changed the measured
/// conditions of capacity experiments (e.g. the z144 R-B protocol's
/// `1 << 23` arm ran at the `1 << 15` default). Unparseable values fall back
/// to the default, also with a warning. Kept separate from the env read so
/// the resolution is unit-testable without allocating the TT.
fn resolve_min_tt_clusters(raw: Option<&str>) -> (usize, Option<String>) {
    let Some(raw) = raw else {
        return (DEFAULT_MIN_TT_CLUSTERS, None);
    };
    match raw.parse::<usize>() {
        Ok(requested) => {
            let effective = shortest_tt::clamp_cluster_count(requested);
            let warning = (effective != requested).then(|| {
                format!(
                    "RT_MIN_TT_CLUSTERS={requested} cannot be honored exactly \
                     (cluster counts are powers of two within [64, {}]); \
                     using {effective} clusters instead",
                    shortest_tt::MAX_TT_CLUSTERS
                )
            });
            (effective, warning)
        }
        Err(_) => (
            DEFAULT_MIN_TT_CLUSTERS,
            Some(format!(
                "RT_MIN_TT_CLUSTERS={raw:?} is not a valid cluster count; \
                 using the default {DEFAULT_MIN_TT_CLUSTERS} clusters instead"
            )),
        ),
    }
}

/// [`resolve_min_tt_clusters`] plus the D1 large capacity: the flag
/// only replaces the *unset* default. An explicit value —
/// valid or not — keeps the historical resolution (including its
/// clamp / fallback-and-warning behavior), so an operator's explicit
/// setting is never silently overridden by the flag.
fn resolve_min_tt_clusters_with_large(raw: Option<&str>, large: bool) -> (usize, Option<String>) {
    if raw.is_none() && large {
        return (LARGE_MIN_TT_CLUSTERS, None);
    }
    resolve_min_tt_clusters(raw)
}

/// Number of clusters for the per-iteration bounded-search TT
/// (`BoundedTtDfpn`). Defaults to `1 << 18` (≈100 MiB) since the P3
/// stage 1 (D1) default-on adoption; `RT_MIN_TT_LARGE=0` restores
/// the historical `1 << 15` (≈12 MiB) default, and an explicit
/// `RT_MIN_TT_CLUSTERS` (a power-of-two cluster count) always wins
/// over the flag when set (see
/// [`resolve_min_tt_clusters_with_large`]). Out-of-range requests are
/// clamped (see [`resolve_min_tt_clusters`]) and reported on stderr,
/// never silently replaced. TT capacity only affects search
/// efficiency: extracted proofs and disproofs are independently
/// verified, and bounded disproofs are never widened, so this knob
/// cannot change verdicts.
fn min_tt_clusters() -> usize {
    use std::sync::OnceLock;
    static CLUSTERS: OnceLock<usize> = OnceLock::new();
    *CLUSTERS.get_or_init(|| {
        let raw = std::env::var("RT_MIN_TT_CLUSTERS").ok();
        let (effective, warning) =
            resolve_min_tt_clusters_with_large(raw.as_deref(), min_tt_large_capacity());
        if let Some(warning) = warning {
            eprintln!("warning: {warning}");
        }
        effective
    })
}

/// Default worker thread count for root-parallel bounded disproof (`W = 4`).
/// Setting `RT_MIN_PAR_THREADS=1` restores the single-thread path identically.
const DEFAULT_MIN_PAR_THREADS: usize = 4;

/// Default per-worker TT cluster count for root-parallel disproof (`32,768`,
/// ~12 MiB/worker; 4 workers ≈ 48 MiB, keeping full-pipeline peak RSS well
/// within 512 MiB).
const DEFAULT_MIN_PAR_CLUSTERS: usize = 1 << 15;

/// Minimum target ply depth at which root-parallel disproof may activate
/// after a single-thread `seq=7` + guidance stall probe fails to decide.
const DEFAULT_MIN_PAR_MIN_PLIES: usize = 15;

/// Single-thread `seq=7` + guidance stall probe budget run before launching
/// root-parallel workers (Defense Layer 1 against proof-rich deep targets
/// such as `rem=23`).
const PAR_STALL_PROBE_BUDGET: u64 = 2_000_000;

fn resolve_min_par_threads(raw: Option<&str>) -> usize {
    match raw.and_then(|s| s.parse::<usize>().ok()) {
        Some(n) => n.clamp(1, 64),
        None => DEFAULT_MIN_PAR_THREADS,
    }
}

fn resolve_min_par_clusters(raw: Option<&str>) -> usize {
    match raw.and_then(|s| s.parse::<usize>().ok()) {
        Some(n) => shortest_tt::clamp_cluster_count(n),
        None => DEFAULT_MIN_PAR_CLUSTERS,
    }
}

fn min_par_threads() -> usize {
    use std::sync::OnceLock;
    static THREADS: OnceLock<usize> = OnceLock::new();
    *THREADS.get_or_init(|| {
        let raw = std::env::var("RT_MIN_PAR_THREADS").ok();
        resolve_min_par_threads(raw.as_deref())
    })
}

fn min_par_clusters() -> usize {
    use std::sync::OnceLock;
    static CLUSTERS: OnceLock<usize> = OnceLock::new();
    *CLUSTERS.get_or_init(|| {
        let raw = std::env::var("RT_MIN_PAR_CLUSTERS").ok();
        resolve_min_par_clusters(raw.as_deref())
    })
}

const TOTAL_PAR_MEMORY_BUDGET_BYTES: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
struct ParConfig {
    threads: usize,
    clusters_per_worker: usize,
    min_plies: usize,
    stall_probe_budget: u64,
    max_total_bytes: usize,
    #[cfg(test)]
    inject_panic_worker: Option<usize>,
    #[cfg(test)]
    observed_cancel: Option<&'static AtomicBool>,
    #[cfg(test)]
    observed_peak_bytes: Option<&'static AtomicUsize>,
}

impl ParConfig {
    fn from_env() -> Self {
        Self {
            threads: min_par_threads(),
            clusters_per_worker: min_par_clusters(),
            min_plies: DEFAULT_MIN_PAR_MIN_PLIES,
            stall_probe_budget: PAR_STALL_PROBE_BUDGET,
            max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
            #[cfg(test)]
            inject_panic_worker: None,
            #[cfg(test)]
            observed_cancel: None,
            #[cfg(test)]
            observed_peak_bytes: None,
        }
    }
}

enum ParallelOutcome {
    /// At least one root move proved a mate within `rem` and extracted a
    /// candidate `ProofDag` (must still pass independent strict verification
    /// on the main thread before updating the upper bound).
    Proven(ProofDag),
    /// Every legal root checking move was path-independently disproven
    /// (`dn == 0 && !hd && stop_reason.is_none()`) with zero worker panics.
    DisprovenClean,
    /// At least one branch returned a history-dependent disproof (`hd == true`)
    /// with no panic or external stop; caller may fall back to single-thread.
    HistoryDependentFallback,
    /// Did not certify either outcome (resource/deadline/cancel stop,
    /// proof extraction miss, or worker panic caught via `catch_unwind`).
    Incomplete(Option<StopReason>),
}

struct WorkerSummary {
    visits: u64,
    max_nodes: usize,
    proof_reuse_hits: u64,
    disproof_reuse_hits: u64,
    ctl_nodes: u64,
    ctl_stop: Option<StopReason>,
    extract_nodes: u64,
    extract_stop: Option<StopReason>,
    clean_disproven: usize,
    saw_hd: bool,
    saw_unclean: bool,
}

#[allow(clippy::too_many_arguments)]
fn run_root_parallel_disproof(
    board: &Board,
    attacker: Color,
    rem: MateLen,
    parent_tt: &shortest_tt::BoundedTt,
    bounds: &SharedBounds,
    use_guidance: bool,
    par_cfg: ParConfig,
    ctl: &mut Control,
    stats: &mut ShortestStats,
) -> ParallelOutcome {
    if let Err(reason) = ctl.check_now() {
        return ParallelOutcome::Incomplete(Some(reason));
    }

    let mut root_moves = checking_moves(board);
    if root_moves.is_empty() {
        return match ctl.check_now() {
            Ok(()) => ParallelOutcome::DisprovenClean,
            Err(reason) => ParallelOutcome::Incomplete(Some(reason)),
        };
    }
    order_checking_moves(board, &mut root_moves);
    let total_root_moves = root_moves.len();
    let rem_c = rem.sub_plies(1);
    let use_dom = bounds.use_dominance();
    let root_hint_mv = if use_guidance {
        bounds
            .proofs
            .get(&ExactBoardKey::from_board(board))
            .and_then(|ip| ip.attack_move)
    } else {
        None
    };

    struct PendingMove {
        mv: Move,
        child_board: Board,
        amount: u32,
        pn: u32,
        is_hint: bool,
        base_rank: usize,
    }

    let mut already_disproven = 0usize;
    let mut pending: Vec<PendingMove> = Vec::with_capacity(total_root_moves);
    for (rank, &mv) in root_moves.iter().enumerate() {
        let child_board = board.apply(mv);
        match parent_tt.probe_root_child(&child_board, attacker, rem_c, use_dom) {
            shortest_tt::RootChildProbe::Disproven => {
                already_disproven += 1;
            }
            shortest_tt::RootChildProbe::Undecided { amount, pn } => {
                pending.push(PendingMove {
                    mv,
                    child_board,
                    amount,
                    pn,
                    is_hint: root_hint_mv == Some(mv),
                    base_rank: rank,
                });
            }
        }
    }

    if pending.is_empty() {
        return match ctl.check_now() {
            Ok(()) => ParallelOutcome::DisprovenClean,
            Err(reason) => ParallelOutcome::Incomplete(Some(reason)),
        };
    }

    // LPT order (heaviest branches first by parent TT `amount`) for disproof
    // workers (Worker 1..W-1) so critical branches launch at t=0.
    let mut lpt_order: Vec<usize> = (0..pending.len()).collect();
    lpt_order.sort_by(|&a, &b| {
        pending[b]
            .amount
            .cmp(&pending[a].amount)
            .then_with(|| pending[a].base_rank.cmp(&pending[b].base_rank))
    });

    // Proof-oriented order (guidance hint first, then smallest `pn`) for
    // Worker 0 (Defense Layer 2: `seq=7` + guidance).
    let mut proof_order: Vec<usize> = (0..pending.len()).collect();
    proof_order.sort_by(|&a, &b| {
        pending[b]
            .is_hint
            .cmp(&pending[a].is_hint)
            .then_with(|| pending[a].pn.cmp(&pending[b].pn))
            .then_with(|| pending[a].base_rank.cmp(&pending[b].base_rank))
    });

    // Enforce the 512 MiB total memory budget across parent TT + SharedBounds +
    // worker TTs + ProofDag extraction before spawning workers.
    let parent_max = parent_tt
        .max_bytes()
        .saturating_add(bounds.estimated_bytes());
    let available_for_workers = par_cfg.max_total_bytes.saturating_sub(parent_max);
    let min_worker_bytes = 64 * shortest_tt::CLUSTER_BYTES;
    if available_for_workers < min_worker_bytes {
        return ParallelOutcome::Incomplete(Some(StopReason::MemoryBudget));
    }
    let max_workers_by_mem = (available_for_workers / min_worker_bytes).max(1);
    let effective_workers = par_cfg
        .threads
        .min(pending.len())
        .min(max_workers_by_mem)
        .max(1);
    let per_worker_budget = available_for_workers / effective_workers;
    let max_raw_clusters = per_worker_budget / shortest_tt::CLUSTER_BYTES;
    let max_clusters_for_budget = if max_raw_clusters < 64 {
        64
    } else {
        1usize << max_raw_clusters.ilog2()
    };
    let effective_clusters = par_cfg
        .clusters_per_worker
        .min(max_clusters_for_budget)
        .max(64);
    let mem_budget = Arc::new(shortest_tt::SharedMemBudget::new(
        parent_tt
            .allocated_bytes()
            .saturating_add(bounds.estimated_bytes()),
        par_cfg.max_total_bytes,
    ));

    let shared_used = AtomicU64::new(0);
    let claimed: Vec<AtomicBool> = (0..pending.len()).map(|_| AtomicBool::new(false)).collect();
    let cancel = AtomicBool::new(false);
    let panicked = AtomicBool::new(false);
    let proven_dag: Mutex<Option<(ProofDag, shortest_tt::ExtractMemGuard)>> = Mutex::new(None);
    let root_hash = board.hash;
    let par_profile = std::env::var("RT_MIN_PAR_PROFILE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let summaries: Vec<Option<WorkerSummary>> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(effective_workers);
        for worker_id in 0..effective_workers {
            let worker_ctl_seed = ctl.sub_parallel(&cancel, &shared_used);
            let extract_ctl_seed = ctl.sub_without_secondary(&shared_used);
            let worker_mem = Arc::clone(&mem_budget);
            let pending_ref = &pending;
            let lpt_ref = &lpt_order;
            let proof_ref = &proof_order;
            let claimed_ref = &claimed;
            let cancel_ref = &cancel;
            let panicked_ref = &panicked;
            let proven_ref = &proven_dag;
            handles.push(scope.spawn(move || {
                let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    #[cfg(test)]
                    if par_cfg.inject_panic_worker == Some(worker_id) {
                        panic!("injected root-parallel worker panic for regression test");
                    }
                    // Worker 0 is proof-oriented (`seq=7` + guidance) as
                    // Defense Layer 2; Workers 1..W-1 are disproof-oriented
                    // (`seq=rem`, LPT order).
                    let is_proof_worker = worker_id == 0;
                    let worker_guidance = is_proof_worker && use_guidance;
                    let worker_seq = if is_proof_worker {
                        MateLen::from_plies(7)
                    } else {
                        rem
                    };
                    let order = if is_proof_worker { proof_ref } else { lpt_ref };

                    let initial_worker_clusters =
                        shortest_tt::BoundedTt::initial_clusters_for(effective_clusters);
                    let initial_worker_bytes =
                        initial_worker_clusters.saturating_mul(shortest_tt::CLUSTER_BYTES);
                    let tt_guard = match shortest_tt::BudgetReservationGuard::try_reserve(
                        Some(Arc::clone(&worker_mem)),
                        initial_worker_bytes,
                    ) {
                        Ok(g) => g,
                        Err(reason) => {
                            cancel_ref.store(true, Ordering::Release);
                            return WorkerSummary {
                                visits: 0,
                                max_nodes: 0,
                                proof_reuse_hits: 0,
                                disproof_reuse_hits: 0,
                                ctl_nodes: 0,
                                ctl_stop: Some(reason),
                                extract_nodes: 0,
                                extract_stop: None,
                                clean_disproven: 0,
                                saw_hd: false,
                                saw_unclean: true,
                            };
                        }
                    };
                    let mut worker_tt = shortest_tt::BoundedTt::with_clusters_and_guard(
                        effective_clusters,
                        Some(Arc::clone(&worker_mem)),
                        tt_guard,
                    );
                    let mut worker_bounds = match bounds.clone_for_worker(
                        worker_guidance,
                        Some(Arc::clone(&worker_mem)),
                    ) {
                        Ok(wb) => wb,
                        Err(reason) => {
                            cancel_ref.store(true, Ordering::Release);
                            return WorkerSummary {
                                visits: 0,
                                max_nodes: 0,
                                proof_reuse_hits: 0,
                                disproof_reuse_hits: 0,
                                ctl_nodes: 0,
                                ctl_stop: Some(reason),
                                extract_nodes: 0,
                                extract_stop: None,
                                clean_disproven: 0,
                                saw_hd: false,
                                saw_unclean: true,
                            };
                        }
                    };
                    shortest_tt::seed_bounds_into_tt(bounds, &mut worker_tt, worker_guidance);
                    let mut worker_ctl = worker_ctl_seed;

                    let mut visits = 0u64;
                    let mut max_nodes = 0usize;
                    let mut proof_reuse_hits = 0u64;
                    let mut disproof_reuse_hits = 0u64;
                    let mut extract_nodes = 0u64;
                    let mut extract_stop: Option<StopReason> = None;
                    let mut clean_disproven = 0usize;
                    let mut saw_hd = false;
                    let mut saw_unclean = false;

                    for &idx in order {
                        if cancel_ref.load(Ordering::Acquire) {
                            break;
                        }
                        if claimed_ref[idx].swap(true, Ordering::AcqRel) {
                            continue;
                        }
                        let item = &pending_ref[idx];
                        const PROOF_WORKER_SEQ7_SLICE: u64 = 500_000;
                        let t_mv = Instant::now();
                        let res = if is_proof_worker && rem > MateLen::from_plies(7) {
                            let mut slice_ctl = worker_ctl.sub_budget(PROOF_WORKER_SEQ7_SLICE);
                            let r1 = {
                                let mut solver = shortest_tt::BoundedTtDfpn::new(
                                    &mut worker_tt,
                                    &mut worker_bounds,
                                    worker_guidance,
                                    &mut slice_ctl,
                                );
                                solver.set_seq_or_rem(MateLen::from_plies(7));
                                let r = solver.solve_with_root_ancestor(
                                    root_hash,
                                    &item.child_board,
                                    false,
                                    rem_c,
                                );
                                visits += solver.visits;
                                max_nodes = max_nodes.max(solver.stored_entries());
                                proof_reuse_hits += solver.proof_reuse_hits;
                                disproof_reuse_hits += solver.disproof_reuse_hits;
                                r
                            };
                            worker_ctl.absorb_child(&slice_ctl);
                            if r1.stop_reason == Some(StopReason::NodeBudget)
                                && worker_ctl.check_now().is_ok()
                            {
                                let mut solver = shortest_tt::BoundedTtDfpn::new(
                                    &mut worker_tt,
                                    &mut worker_bounds,
                                    false,
                                    &mut worker_ctl,
                                );
                                solver.set_seq_or_rem(rem);
                                let r2 = solver.solve_with_root_ancestor(
                                    root_hash,
                                    &item.child_board,
                                    false,
                                    rem_c,
                                );
                                visits += solver.visits;
                                max_nodes = max_nodes.max(solver.stored_entries());
                                proof_reuse_hits += solver.proof_reuse_hits;
                                disproof_reuse_hits += solver.disproof_reuse_hits;
                                r2
                            } else {
                                r1
                            }
                        } else {
                            let mut solver = shortest_tt::BoundedTtDfpn::new(
                                &mut worker_tt,
                                &mut worker_bounds,
                                worker_guidance,
                                &mut worker_ctl,
                            );
                            solver.set_seq_or_rem(worker_seq);
                            let r = solver.solve_with_root_ancestor(
                                root_hash,
                                &item.child_board,
                                false,
                                rem_c,
                            );
                            visits += solver.visits;
                            max_nodes = max_nodes.max(solver.stored_entries());
                            proof_reuse_hits += solver.proof_reuse_hits;
                            disproof_reuse_hits += solver.disproof_reuse_hits;
                            r
                        };
                        if par_profile {
                            eprintln!(
                                "[PAR] w={} seq={:?} mv={} ms={} vis={} pn={} dn={} hd={} stop={:?} amt={} pn_hint={}",
                                worker_id,
                                worker_seq.plies(),
                                item.mv.to_usi(),
                                t_mv.elapsed().as_millis(),
                                visits,
                                res.pn,
                                res.dn,
                                res.hd,
                                res.stop_reason,
                                item.amount,
                                item.pn,
                            );
                        }

                        if res.pn == 0 && res.stop_reason.is_none() {
                            // Early mate cancellation: halt all sibling workers
                            // immediately, then extract ProofDag using a Control
                            // without `secondary_stop`.
                            cancel_ref.store(true, Ordering::Release);
                            let mut extract_ctl = extract_ctl_seed;
                            let mut extractor = shortest_tt::BoundedTtDfpn::new(
                                &mut worker_tt,
                                &mut worker_bounds,
                                worker_guidance,
                                &mut extract_ctl,
                            );
                            extractor.set_mem_budget(Arc::clone(&worker_mem));
                            let extracted = extractor.extract_child_and_proof_dag(
                                board,
                                item.mv,
                                &item.child_board,
                                rem_c,
                            );
                            extract_nodes =
                                extract_nodes.saturating_add(extract_ctl.nodes_used());
                            if let Some(reason) = extract_ctl.stop_reason() {
                                extract_stop = Some(reason);
                            }
                            match extracted {
                                Ok(Some((dag, dag_guard))) => {
                                    if let Ok(mut guard) = proven_ref.lock() {
                                        if guard.is_none() {
                                            *guard = Some((dag, dag_guard));
                                        }
                                    }
                                }
                                Ok(None) => {
                                    saw_unclean = true;
                                }
                                Err(reason) => {
                                    extract_stop = Some(reason);
                                    saw_unclean = true;
                                }
                            }
                            break;
                        } else if res.dn == 0 && !res.hd && res.stop_reason.is_none() {
                            // Only path-independent (`!res.hd`) child disproofs
                            // may contribute to root `DisprovenClean`.
                            clean_disproven += 1;
                        } else {
                            if res.dn == 0 && res.hd && res.stop_reason.is_none() {
                                saw_hd = true;
                            }
                            saw_unclean = true;
                            cancel_ref.store(true, Ordering::Release);
                            break;
                        }
                    }

                    WorkerSummary {
                        visits,
                        max_nodes,
                        proof_reuse_hits,
                        disproof_reuse_hits,
                        ctl_nodes: worker_ctl.nodes_used(),
                        ctl_stop: worker_ctl.stop_reason(),
                        extract_nodes,
                        extract_stop,
                        clean_disproven,
                        saw_hd,
                        saw_unclean,
                    }
                }));
                match caught {
                    Ok(summary) => Some(summary),
                    Err(_) => {
                        panicked_ref.store(true, Ordering::Release);
                        cancel_ref.store(true, Ordering::Release);
                        None
                    }
                }
            }));
        }
        handles
            .into_iter()
            .map(|h| match h.join() {
                Ok(v) => v,
                Err(_) => {
                    panicked.store(true, Ordering::Release);
                    cancel.store(true, Ordering::Release);
                    None
                }
            })
            .collect()
    });

    let mut total_clean_disproven = already_disproven;
    let mut saw_hd = false;
    let mut saw_unclean = false;
    for s in summaries.into_iter().flatten() {
        stats.bounded_visits += s.visits;
        stats.bounded_nodes = stats.bounded_nodes.max(s.max_nodes);
        stats.proof_reuse_hits += s.proof_reuse_hits;
        stats.disproof_reuse_hits += s.disproof_reuse_hits;
        ctl.absorb_parallel_worker(s.ctl_nodes, s.ctl_stop);
        ctl.absorb_parallel_worker(s.extract_nodes, s.extract_stop);
        total_clean_disproven += s.clean_disproven;
        saw_hd |= s.saw_hd;
        saw_unclean |= s.saw_unclean;
    }

    #[cfg(test)]
    if let Some(obs) = par_cfg.observed_cancel {
        obs.store(cancel.load(Ordering::Acquire), Ordering::Release);
    }
    #[cfg(test)]
    if let Some(obs_peak) = par_cfg.observed_peak_bytes {
        obs_peak.store(mem_budget.peak_bytes(), Ordering::Release);
    }

    if panicked.load(Ordering::Acquire) {
        return ParallelOutcome::Incomplete(None);
    }
    if let Err(reason) = ctl.check_now() {
        return ParallelOutcome::Incomplete(Some(reason));
    }
    if let Ok(mut guard) = proven_dag.lock() {
        if let Some((dag, _dag_guard)) = guard.take() {
            return ParallelOutcome::Proven(dag);
        }
    }
    if !saw_unclean && total_clean_disproven == total_root_moves {
        return ParallelOutcome::DisprovenClean;
    }
    if ctl.stop_reason().is_none() && saw_hd {
        return ParallelOutcome::HistoryDependentFallback;
    }
    ParallelOutcome::Incomplete(ctl.stop_reason())
}

/// Convenience wrapper creating a fresh [`SharedBounds`] with dominance enabled.
pub fn minimize_strict_mate_controlled(
    board: &Board,
    attacker: Color,
    initial_upper_bound: usize,
    initial_proof: Option<&Arc<ProofDag>>,
    policy: MinimizationPolicy,
    ctl: &mut Control,
) -> ShortestOutcome {
    let mut bounds = SharedBounds::new(attacker, true);
    minimize_strict_mate_with_bounds(
        board,
        attacker,
        initial_upper_bound,
        initial_proof,
        &mut bounds,
        policy,
        ctl,
    )
}

/// Top-down KomoringHeights-style 2-ply shortening using an explicit
/// [`SharedBounds`] table and caller [`Control`].
pub fn minimize_strict_mate_with_bounds(
    board: &Board,
    attacker: Color,
    initial_upper_bound: usize,
    initial_proof: Option<&Arc<ProofDag>>,
    bounds: &mut SharedBounds,
    policy: MinimizationPolicy,
    ctl: &mut Control,
) -> ShortestOutcome {
    minimize_strict_mate_with_bounds_par(
        board,
        attacker,
        initial_upper_bound,
        initial_proof,
        bounds,
        policy,
        ctl,
        ParConfig::from_env(),
    )
}

#[allow(clippy::too_many_arguments)]
fn minimize_strict_mate_with_bounds_par(
    board: &Board,
    attacker: Color,
    initial_upper_bound: usize,
    initial_proof: Option<&Arc<ProofDag>>,
    bounds: &mut SharedBounds,
    policy: MinimizationPolicy,
    ctl: &mut Control,
    par_cfg: ParConfig,
) -> ShortestOutcome {
    let mut stats = ShortestStats::default();
    if board.turn != attacker
        || initial_upper_bound == 0
        || bounds.attacker() != attacker
        || crate::board::validate_material(board).is_err()
    {
        return ShortestOutcome::Incomplete {
            best_plies: initial_upper_bound,
            best_pv: None,
            best_proof: None,
            stop_reason: ctl.check_now().err(),
            stats,
        };
    }

    // Legacy exhaustive AND/OR fallback for ablation.
    if policy == MinimizationPolicy::LegacyAndOr {
        return run_legacy_andor_ablation(
            board,
            attacker,
            initial_upper_bound,
            initial_proof,
            ctl,
            stats,
        );
    }

    let mut norm_ub = if initial_upper_bound.is_multiple_of(2) {
        initial_upper_bound.saturating_sub(1).max(1)
    } else {
        initial_upper_bound
    };

    // Validate caller-supplied `initial_proof` strictly; never trust blindly.
    let mut best_proof: Option<Arc<ProofDag>> = None;
    let mut best_pv: Option<Vec<Move>> = None;
    let mut best_plies: usize = norm_ub;
    let use_guidance = policy == MinimizationPolicy::ProofDagGuided;

    if let Some(cand) = initial_proof {
        match check_proof_dag_for_controlled(board, cand, attacker, ctl) {
            Ok(true) => match verify_proof_dag_covering(board, cand, attacker, ctl) {
                Ok(Some(vp)) if vp.upper_bound <= norm_ub && vp.upper_bound >= 1 => {
                    best_plies = if vp.upper_bound.is_multiple_of(2) {
                        vp.upper_bound - 1
                    } else {
                        vp.upper_bound
                    };
                    best_pv = Some(vp.pv);
                    best_proof = Some(Arc::clone(cand));
                    if use_guidance {
                        if let Ok(Some(hints)) =
                            index_proof_dag_controlled(board, cand, attacker, ctl)
                        {
                            for (k, h) in hints {
                                bounds.record_proven(
                                    k,
                                    MateLen::from_plies(h.exact_plies),
                                    Some((Arc::clone(cand), h.proof_id, h.attack_move)),
                                );
                            }
                        }
                    }
                }
                Err(r) => {
                    stats.disproof_entries = bounds.disproof_entries();
                    stats.proof_entries = bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
                _ => {}
            },
            Err(r) => {
                stats.disproof_entries = bounds.disproof_entries();
                stats.proof_entries = bounds.proof_entries();
                return ShortestOutcome::Incomplete {
                    best_plies,
                    best_pv,
                    best_proof,
                    stop_reason: Some(r),
                    stats,
                };
            }
            Ok(false) => {}
        }
    }

    // If best_proof is ready and best_plies == 1, already exact minimal!
    if best_plies == 1 {
        if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
            if verify_pv_for(board, &pv, attacker) {
                stats.disproof_entries = bounds.disproof_entries();
                stats.proof_entries = bounds.proof_entries();
                return ShortestOutcome::ExactMinimal {
                    strict_plies: 1,
                    pv,
                    proof_dag,
                    stats,
                };
            }
        }
    }

    // Allocate the bounded-search TT once across all 2-ply shortening
    // iterations instead of zero-allocating ~100 MiB and discarding every
    // learned `disproven_len` / `proven_len` / `best_mv` entry per iteration.
    // Soundness: every slot carries explicit `proven_len`, `disproven_len`,
    // and `est_rem`; `lookup_keys` only returns terminal hits when
    // `plen <= rem` or `dlen >= rem`, and only returns undecided `Exact` hits
    // when `est_rem == rem`. Advancing `generation` each iteration ages out
    // stale undecided entries naturally while preserving all terminal bounds.
    let mut tt = shortest_tt::BoundedTt::with_clusters(min_tt_clusters());
    shortest_tt::seed_bounds_into_tt(bounds, &mut tt, use_guidance);

    // Main KH loop: first obtain a verified proof at `norm_ub` if none was
    // valid on entry, then repeatedly probe `best_plies - 2`.
    let mut need_initial_verify = best_proof.is_none();

    // Stall-triggered adaptive bottom-up lower-bound warm-up for deep targets
    // (`target_plies >= 13`). Fast problems that finish within the initial
    // `250_000`-visit probe slice pay zero warm-up overhead; only when a deep
    // probe stalls past `250_000` visits do we run cheap shallow probes
    // `w = 5, 7, 9, ..., target_plies - 2` (capped at `250_000` visits each)
    // to either certify a shorter mate immediately or populate `BoundedTt`
    // with `UNBOUNDED`/`w`-bounded disproofs and `best_mv` refutation hints.
    // Disable via `RT_MIN_BOTTOM_UP_WARMUP=0`.
    let bottom_up_enabled = std::env::var("RT_MIN_BOTTOM_UP_WARMUP")
        .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
        .unwrap_or(true);
    let mut bottom_up_done = false;
    let mut last_stalled_target: Option<usize> = None;
    let mut last_probed_target: Option<usize> = None;

    loop {
        if let Err(r) = ctl.check_now() {
            stats.disproof_entries = bounds.disproof_entries();
            stats.proof_entries = bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: Some(r),
                stats,
            };
        }
        let target_plies = if need_initial_verify {
            norm_ub
        } else {
            if best_plies <= 1 {
                if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
                    stats.disproof_entries = bounds.disproof_entries();
                    stats.proof_entries = bounds.proof_entries();
                    return ShortestOutcome::ExactMinimal {
                        strict_plies: best_plies,
                        pv,
                        proof_dag,
                        stats,
                    };
                }
                norm_ub = 1;
                need_initial_verify = true;
                1
            } else {
                best_plies - 2
            }
        };

        let rem = MateLen::from_plies(target_plies);
        if bottom_up_enabled && !bottom_up_done && !need_initial_verify && target_plies >= 13 {
            const STALL_PROBE_BUDGET: u64 = 2_000_000;
            const WARMUP_STEP_BUDGET: u64 = 250_000;
            const MAX_WARMUP_PLIES: usize = 13;
            if stats.iterations > 0 {
                tt.next_generation();
            }
            let mut probe_ctl = ctl.sub_budget(STALL_PROBE_BUDGET);
            let (probe_stop, probe_visits, probe_nodes, probe_ph, probe_dh) = {
                let mut solver =
                    shortest_tt::BoundedTtDfpn::new(&mut tt, bounds, use_guidance, &mut probe_ctl);
                let res = solver.solve(board, true, rem);
                (
                    res.stop_reason,
                    solver.visits,
                    solver.stored_entries(),
                    solver.proof_reuse_hits,
                    solver.disproof_reuse_hits,
                )
            };
            ctl.absorb_child(&probe_ctl);
            stats.bounded_visits += probe_visits;
            stats.bounded_nodes = stats.bounded_nodes.max(probe_nodes);
            stats.proof_reuse_hits += probe_ph;
            stats.disproof_reuse_hits += probe_dh;
            last_probed_target = Some(target_plies);
            if probe_stop == Some(StopReason::NodeBudget) && ctl.check_now().is_ok() {
                last_stalled_target = Some(target_plies);
                bottom_up_done = true;
                let mut last_clean_disproven: Option<usize> = None;
                let mut w = 5usize;
                while w <= MAX_WARMUP_PLIES && w + 2 < best_plies {
                    if ctl.check_now().is_err() {
                        break;
                    }
                    tt.next_generation();
                    stats.iterations += 1;
                    let w_rem = MateLen::from_plies(w);
                    let mut sub_ctl = ctl.sub_budget(WARMUP_STEP_BUDGET);
                    let (pn, dn, hd, stop_reason, visits, nodes_len, p_hits, d_hits, extracted_dag) = {
                        let mut solver = shortest_tt::BoundedTtDfpn::new(
                            &mut tt,
                            bounds,
                            use_guidance,
                            &mut sub_ctl,
                        );
                        let res = solver.solve(board, true, w_rem);
                        let dag = if res.pn == 0 && res.stop_reason.is_none() {
                            solver.extract_proof_dag(board, w_rem).ok().flatten()
                        } else {
                            None
                        };
                        (
                            res.pn,
                            res.dn,
                            res.hd,
                            res.stop_reason,
                            solver.visits,
                            solver.stored_entries(),
                            solver.proof_reuse_hits,
                            solver.disproof_reuse_hits,
                            dag,
                        )
                    };
                    ctl.absorb_child(&sub_ctl);
                    stats.bounded_visits += visits;
                    stats.bounded_nodes = stats.bounded_nodes.max(nodes_len);
                    stats.proof_reuse_hits += p_hits;
                    stats.disproof_reuse_hits += d_hits;
                    if pn == 0 && stop_reason.is_none() {
                        if let Some(d) = extracted_dag {
                            let dag = Arc::new(d);
                            if let Ok(Some((vp, hints))) =
                                verify_and_index_proof_dag_strict(board, &dag, attacker, ctl)
                            {
                                if vp.upper_bound <= w && vp.upper_bound >= 1 {
                                    best_plies = if vp.upper_bound.is_multiple_of(2) {
                                        vp.upper_bound - 1
                                    } else {
                                        vp.upper_bound
                                    };
                                    best_pv = Some(vp.pv);
                                    best_proof = Some(Arc::clone(&dag));
                                    let use_dom = bounds.use_dominance();
                                    for (k, h) in hints {
                                        bounds.record_proven(
                                            k,
                                            MateLen::from_plies(h.exact_plies),
                                            Some((Arc::clone(&dag), h.proof_id, h.attack_move)),
                                        );
                                        if use_guidance {
                                            tt.seed_proof_entry(
                                                attacker,
                                                use_dom,
                                                &k,
                                                h.exact_plies,
                                                h.attack_move,
                                            );
                                        }
                                    }
                                    let certified_minimal = best_plies == 1
                                        || last_clean_disproven
                                            == Some(best_plies.saturating_sub(2));
                                    if certified_minimal {
                                        if let (Some(pv), Some(proof_dag)) =
                                            (best_pv.clone(), best_proof.clone())
                                        {
                                            if verify_pv_for(board, &pv, attacker) {
                                                stats.disproof_entries = bounds.disproof_entries();
                                                stats.proof_entries = bounds.proof_entries();
                                                return ShortestOutcome::ExactMinimal {
                                                    strict_plies: best_plies,
                                                    pv,
                                                    proof_dag,
                                                    stats,
                                                };
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        break;
                    } else if dn == 0 && !hd && stop_reason.is_none() {
                        last_clean_disproven = Some(w);
                        w += 2;
                    } else {
                        break;
                    }
                }
                continue;
            }
        }

        // Root-parallel disproof (Candidate 1, active only when `par_cfg.threads > 1`).
        // When `par_cfg.threads == 1`, this entire block is bypassed so behavior is
        // identical to the single-thread baseline.
        if par_cfg.threads > 1 && !need_initial_verify && target_plies >= par_cfg.min_plies {
            // Defense Layer 1: ensure a single-thread `seq=7` + guidance stall
            // probe has run for this `target_plies` before spawning workers.
            if last_probed_target != Some(target_plies) && par_cfg.stall_probe_budget > 0 {
                if stats.iterations > 0 {
                    tt.next_generation();
                }
                let mut probe_ctl = ctl.sub_budget(par_cfg.stall_probe_budget);
                let (probe_stop, probe_visits, probe_nodes, probe_ph, probe_dh) = {
                    let mut solver = shortest_tt::BoundedTtDfpn::new(
                        &mut tt,
                        bounds,
                        use_guidance,
                        &mut probe_ctl,
                    );
                    let res = solver.solve(board, true, rem);
                    (
                        res.stop_reason,
                        solver.visits,
                        solver.stored_entries(),
                        solver.proof_reuse_hits,
                        solver.disproof_reuse_hits,
                    )
                };
                ctl.absorb_child(&probe_ctl);
                stats.bounded_visits += probe_visits;
                stats.bounded_nodes = stats.bounded_nodes.max(probe_nodes);
                stats.proof_reuse_hits += probe_ph;
                stats.disproof_reuse_hits += probe_dh;
                last_probed_target = Some(target_plies);
                if probe_stop == Some(StopReason::NodeBudget) && ctl.check_now().is_ok() {
                    last_stalled_target = Some(target_plies);
                }
            } else if par_cfg.stall_probe_budget == 0 && ctl.check_now().is_ok() {
                last_stalled_target = Some(target_plies);
            }

            if last_stalled_target == Some(target_plies) && ctl.check_now().is_ok() {
                stats.iterations += 1;
                match run_root_parallel_disproof(
                    board,
                    attacker,
                    rem,
                    &tt,
                    bounds,
                    use_guidance,
                    par_cfg,
                    ctl,
                    &mut stats,
                ) {
                    ParallelOutcome::Proven(d) => {
                        let dag = Arc::new(d);
                        let (vp, hints) =
                            match verify_and_index_proof_dag_strict(board, &dag, attacker, ctl) {
                                Ok(Some((v, h)))
                                    if v.upper_bound <= target_plies && v.upper_bound >= 1 =>
                                {
                                    (v, h)
                                }
                                Err(r) => {
                                    stats.disproof_entries = bounds.disproof_entries();
                                    stats.proof_entries = bounds.proof_entries();
                                    return ShortestOutcome::Incomplete {
                                        best_plies,
                                        best_pv,
                                        best_proof,
                                        stop_reason: Some(r),
                                        stats,
                                    };
                                }
                                _ => {
                                    stats.disproof_entries = bounds.disproof_entries();
                                    stats.proof_entries = bounds.proof_entries();
                                    return ShortestOutcome::Incomplete {
                                        best_plies,
                                        best_pv,
                                        best_proof,
                                        stop_reason: None,
                                        stats,
                                    };
                                }
                            };
                        best_plies = if vp.upper_bound.is_multiple_of(2) {
                            vp.upper_bound - 1
                        } else {
                            vp.upper_bound
                        };
                        best_pv = Some(vp.pv);
                        best_proof = Some(Arc::clone(&dag));
                        need_initial_verify = false;
                        let use_dom = bounds.use_dominance();
                        for (k, h) in hints {
                            bounds.record_proven(
                                k,
                                MateLen::from_plies(h.exact_plies),
                                Some((Arc::clone(&dag), h.proof_id, h.attack_move)),
                            );
                            if use_guidance {
                                tt.seed_proof_entry(
                                    attacker,
                                    use_dom,
                                    &k,
                                    h.exact_plies,
                                    h.attack_move,
                                );
                            }
                        }
                        if best_plies == 1 {
                            if let (Some(pv), Some(proof_dag)) =
                                (best_pv.clone(), best_proof.clone())
                            {
                                if verify_pv_for(board, &pv, attacker) {
                                    stats.disproof_entries = bounds.disproof_entries();
                                    stats.proof_entries = bounds.proof_entries();
                                    return ShortestOutcome::ExactMinimal {
                                        strict_plies: 1,
                                        pv,
                                        proof_dag,
                                        stats,
                                    };
                                }
                            }
                        }
                        continue;
                    }
                    ParallelOutcome::DisprovenClean => {
                        if let Err(reason) = ctl.check_now() {
                            stats.disproof_entries = bounds.disproof_entries();
                            stats.proof_entries = bounds.proof_entries();
                            return ShortestOutcome::Incomplete {
                                best_plies,
                                best_pv,
                                best_proof,
                                stop_reason: Some(reason),
                                stats,
                            };
                        }
                        if !need_initial_verify {
                            if let (Some(pv), Some(proof_dag)) =
                                (best_pv.clone(), best_proof.clone())
                            {
                                if verify_pv_for(board, &pv, attacker) {
                                    bounds.record_disproof(board, rem);
                                    stats.disproof_entries = bounds.disproof_entries();
                                    stats.proof_entries = bounds.proof_entries();
                                    return ShortestOutcome::ExactMinimal {
                                        strict_plies: best_plies,
                                        pv,
                                        proof_dag,
                                        stats,
                                    };
                                }
                            }
                        }
                        stats.disproof_entries = bounds.disproof_entries();
                        stats.proof_entries = bounds.proof_entries();
                        return ShortestOutcome::Incomplete {
                            best_plies,
                            best_pv,
                            best_proof,
                            stop_reason: None,
                            stats,
                        };
                    }
                    ParallelOutcome::HistoryDependentFallback => {}
                    ParallelOutcome::Incomplete(stop_reason) => {
                        stats.disproof_entries = bounds.disproof_entries();
                        stats.proof_entries = bounds.proof_entries();
                        return ShortestOutcome::Incomplete {
                            best_plies,
                            best_pv,
                            best_proof,
                            stop_reason,
                            stats,
                        };
                    }
                }
            }
        }

        if stats.iterations > 0 {
            tt.next_generation();
        }
        stats.iterations += 1;

        // BoundedTtDfpn (Stage 6 port, `shortest_tt.rs`): cluster-TT bounded
        // df-pn+ replacing the per-call BoundedDfpn arena for both the
        // KhBoundedDfpn and ProofDagGuided policies (`use_guidance` still
        // selects proof-DAG seeding). Soundness mapping vs the arena engine:
        // - `res.hd` (history-dependent result, e.g. derived through a
        //   repetition cut on the current path) plays the role of a
        //   non-empty root `rep_deps`: such a disproof is never promoted to
        //   a path-independent ExactMinimal conclusion below.
        // - Bounded disproofs stay bounded: the TT stores
        //   `disproven_len < UNBOUNDED` as a finite bound only, and seeding
        //   copies SharedBounds entries verbatim (never widened).
        // - Proof soundness does not rely on the TT search: extracted DAGs
        //   go through the same independent check/verify below.
        let mut solver = shortest_tt::BoundedTtDfpn::new(&mut tt, bounds, use_guidance, ctl);
        let res = solver.solve(board, true, rem);
        let (
            pn,
            dn,
            stop_reason,
            root_reps,
            visits,
            nodes_len,
            est_n,
            p_hits,
            d_hits,
            g_aborts,
            g_repairs,
        ) = {
            (
                res.pn,
                res.dn,
                res.stop_reason,
                if res.hd {
                    vec![(0usize, ExactBoardKey::from_board(board))]
                } else {
                    Vec::new()
                },
                solver.visits,
                solver.stored_entries(),
                0,
                solver.proof_reuse_hits,
                solver.disproof_reuse_hits,
                0,
                0,
            )
        };
        stats.bounded_visits += visits;
        stats.bounded_nodes = stats.bounded_nodes.max(nodes_len);
        stats.est_nodes += est_n;
        stats.proof_reuse_hits += p_hits;
        stats.disproof_reuse_hits += d_hits;
        stats.ghi_aborts += g_aborts;
        stats.ghi_repairs += g_repairs;

        if let Some(reason) = stop_reason {
            stats.disproof_entries = solver.bounds.disproof_entries();
            stats.proof_entries = solver.bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: Some(reason),
                stats,
            };
        }

        if pn == 0 {
            // Extraction steps the solver's own control internally
            // (BoundedTtDfpn::extract_proof_dag takes no separate budget).
            let extracted = solver.extract_proof_dag(board, rem);
            let dag = match extracted {
                Ok(Some(d)) => Arc::new(d),
                Ok(None) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
                        stats,
                    };
                }
                Err(r) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
            };
            let checked = check_proof_dag_for_controlled(board, &dag, attacker, solver.ctl);
            let covered = match checked {
                Ok(true) => verify_proof_dag_covering(board, &dag, attacker, solver.ctl),
                Ok(false) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
                        stats,
                    };
                }
                Err(r) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
            };
            let vp = match covered {
                Ok(Some(v)) if v.upper_bound <= target_plies && v.upper_bound >= 1 => v,
                Err(r) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
                _ => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
                        stats,
                    };
                }
            };
            best_plies = if vp.upper_bound.is_multiple_of(2) {
                vp.upper_bound - 1
            } else {
                vp.upper_bound
            };
            best_pv = Some(vp.pv);
            best_proof = Some(Arc::clone(&dag));
            need_initial_verify = false;

            drop(solver);
            if use_guidance {
                if let Ok(Some(hints)) = index_proof_dag_controlled(board, &dag, attacker, ctl) {
                    let use_dom = bounds.use_dominance();
                    for (k, h) in hints {
                        bounds.record_proven(
                            k,
                            MateLen::from_plies(h.exact_plies),
                            Some((Arc::clone(&dag), h.proof_id, h.attack_move)),
                        );
                        tt.seed_proof_entry(attacker, use_dom, &k, h.exact_plies, h.attack_move);
                    }
                }
            }
            if best_plies == 1 {
                if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
                    if verify_pv_for(board, &pv, attacker) {
                        stats.disproof_entries = bounds.disproof_entries();
                        stats.proof_entries = bounds.proof_entries();
                        return ShortestOutcome::ExactMinimal {
                            strict_plies: 1,
                            pv,
                            proof_dag,
                            stats,
                        };
                    }
                }
            }
        } else if dn == 0 {
            // Item 4 invariant (arena BoundedDfpn): internal cycles anchored
            // at `my_depth == 0` are eliminated, so root rep_deps were always
            // empty there. For BoundedTtDfpn the equivalent signal is
            // `res.hd`: a root disproof derived through a repetition cut on
            // the current path is history-dependent and is represented here
            // as a non-empty `root_reps`, which takes the same safe
            // Incomplete exit instead of promoting to ExactMinimal.
            if !root_reps.is_empty() {
                stats.ghi_aborts += 1;
                stats.disproof_entries = solver.bounds.disproof_entries();
                stats.proof_entries = solver.bounds.proof_entries();
                return ShortestOutcome::Incomplete {
                    best_plies,
                    best_pv,
                    best_proof,
                    stop_reason: None,
                    stats,
                };
            }
            if need_initial_verify {
                // Disproven at `norm_ub` when no valid initial proof existed.
                stats.disproof_entries = solver.bounds.disproof_entries();
                stats.proof_entries = solver.bounds.proof_entries();
                return ShortestOutcome::Incomplete {
                    best_plies,
                    best_pv: None,
                    best_proof: None,
                    stop_reason: None,
                    stats,
                };
            }
            // Path-independently disproven at `best_plies - 2` while `best_proof`
            // is strictly verified at `best_plies` -> exact minimal!
            if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
                if verify_pv_for(board, &pv, attacker) {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::ExactMinimal {
                        strict_plies: best_plies,
                        pv,
                        proof_dag,
                        stats,
                    };
                }
            }
            stats.disproof_entries = solver.bounds.disproof_entries();
            stats.proof_entries = solver.bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: None,
                stats,
            };
        } else {
            stats.disproof_entries = solver.bounds.disproof_entries();
            stats.proof_entries = solver.bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: None,
                stats,
            };
        }
    }
}

fn run_legacy_andor_ablation(
    board: &Board,
    attacker: Color,
    initial_upper_bound: usize,
    initial_proof: Option<&Arc<ProofDag>>,
    ctl: &mut Control,
    mut stats: ShortestStats,
) -> ShortestOutcome {
    if board.turn != attacker || initial_upper_bound == 0 {
        return ShortestOutcome::Incomplete {
            best_plies: initial_upper_bound,
            best_pv: None,
            best_proof: None,
            stop_reason: ctl.check_now().err(),
            stats,
        };
    }
    let remaining_budget = ctl.remaining_budget().unwrap_or(100_000_000);
    let mut andor = crate::solver::Solver::new(remaining_budget);
    andor.set_exclude_mudaai(false);
    // Approximate deadline propagation via remaining check.
    let deadline_approx = ctl.check_now().err().map(|_| Instant::now());
    andor.set_cancellation(None, deadline_approx);
    stats.iterations = 1;
    let res = andor.solve(board, initial_upper_bound);
    match res {
        crate::solver::SolveResult::Mate { plies, pv, nodes } => {
            stats.bounded_visits = nodes;
            if let Some(proof_dag) = initial_proof {
                if check_proof_dag_for_controlled(board, proof_dag, attacker, ctl) == Ok(true)
                    && plies <= initial_upper_bound
                    && verify_pv_for(board, &pv, attacker)
                {
                    // Legacy solver confirmed minimal plies, keep initial_proof or rebuild.
                    return ShortestOutcome::ExactMinimal {
                        strict_plies: plies,
                        pv,
                        proof_dag: Arc::clone(proof_dag),
                        stats,
                    };
                }
            }
            ShortestOutcome::Incomplete {
                best_plies: plies,
                best_pv: Some(pv),
                best_proof: initial_proof.cloned(),
                stop_reason: None,
                stats,
            }
        }
        crate::solver::SolveResult::Unknown { nodes } => {
            stats.bounded_visits = nodes;
            ShortestOutcome::Incomplete {
                best_plies: initial_upper_bound,
                best_pv: None,
                best_proof: initial_proof.cloned(),
                stop_reason: Some(StopReason::NodeBudget),
                stats,
            }
        }
        crate::solver::SolveResult::NoMateWithinDepth { nodes } => {
            stats.bounded_visits = nodes;
            ShortestOutcome::Incomplete {
                best_plies: initial_upper_bound,
                best_pv: None,
                best_proof: initial_proof.cloned(),
                stop_reason: None,
                stats,
            }
        }
    }
}

/// Abstract AND/OR graph mirror of `BoundedDfpn` + `SharedBounds` + `rep_deps`
/// for massive differential verification against `crate::soundness` (Item 4).
pub mod graph_model {
    use super::{sat_add, MateLen, INF};
    use crate::oracle::{Graph, NodeKind};
    use std::collections::{HashMap, HashSet};

    /// Outcome of a depth-bounded search on a `Graph` under `graph_model`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum GraphVerdict {
        Proven(u32),
        DisprovenWithin { root_reps_empty: bool },
        Unknown,
    }

    /// Detailed result from `solve_graph_within`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct GraphOutcome {
        pub verdict: GraphVerdict,
        pub visits: u64,
        pub ghi_repairs: u64,
        pub ghi_aborts: u64,
    }

    /// Structural identity of a [`Graph`] used to bind a [`GraphSharedBounds`]
    /// instance against cross-graph proof/disproof cache contamination.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct GraphIdentity {
        kinds: Vec<NodeKind>,
        children: Vec<Vec<usize>>,
        mate_leaf: Vec<bool>,
    }

    impl GraphIdentity {
        fn from_graph(graph: &Graph) -> Self {
            Self {
                kinds: graph.kinds.clone(),
                children: graph.children.clone(),
                mate_leaf: graph.mate_leaf.clone(),
            }
        }

        fn matches(&self, graph: &Graph) -> bool {
            self.kinds == graph.kinds
                && self.children == graph.children
                && self.mate_leaf == graph.mate_leaf
        }
    }

    /// Persistent `(disproven_len, proven_len)` interval table bound to a single [`Graph`].
    #[derive(Debug, Clone)]
    pub struct GraphSharedBounds {
        identity: GraphIdentity,
        entries: HashMap<usize, (MateLen, MateLen)>,
    }

    impl GraphSharedBounds {
        /// Create a bounds table bound to `graph`.
        pub fn for_graph(graph: &Graph) -> Self {
            Self {
                identity: GraphIdentity::from_graph(graph),
                entries: HashMap::new(),
            }
        }

        /// Returns true iff this table is bound to a graph structurally identical to `graph`.
        pub fn matches_graph(&self, graph: &Graph) -> bool {
            self.identity.matches(graph)
        }

        pub fn clear(&mut self) {
            self.entries.clear();
        }

        fn range(&self, gid: usize) -> (MateLen, MateLen) {
            self.entries
                .get(&gid)
                .copied()
                .unwrap_or((MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1))
        }

        fn record_disproof(&mut self, gid: usize, dlen: MateLen) {
            if dlen == MateLen::MINUS_1 {
                return;
            }
            let e = self
                .entries
                .entry(gid)
                .or_insert((MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1));
            if e.1 <= dlen {
                return;
            }
            if dlen > e.0 {
                e.0 = dlen;
            }
        }

        fn record_proven(&mut self, gid: usize, plen: MateLen) {
            if plen.is_unbounded() {
                return;
            }
            let e = self
                .entries
                .entry(gid)
                .or_insert((MateLen::MINUS_1, MateLen::UNBOUNDED_PLUS_1));
            if plen <= e.0 {
                return;
            }
            if plen < e.1 {
                e.1 = plen;
            }
        }
    }

    struct GNode {
        gid: usize,
        rem: MateLen,
        pn: u32,
        dn: u32,
        expanded: bool,
        terminal: bool,
        children: Vec<usize>,
        proven_len: MateLen,
        disproven_len: MateLen,
        rep_deps: Vec<(usize, usize)>,
    }

    struct GraphBoundedDfpn<'a> {
        graph: &'a Graph,
        bounds: &'a mut GraphSharedBounds,
        nodes: Vec<GNode>,
        arena_index: HashMap<(usize, MateLen), usize>,
        on_path: HashSet<usize>,
        path_nodes: Vec<usize>,
        visits: u64,
        budget: u64,
        ghi_repairs: u64,
        aborted: bool,
    }

    impl<'a> GraphBoundedDfpn<'a> {
        fn new(
            graph: &'a Graph,
            root: usize,
            rem: MateLen,
            bounds: &'a mut GraphSharedBounds,
            budget: u64,
        ) -> Self {
            let mut s = Self {
                graph,
                bounds,
                nodes: Vec::new(),
                arena_index: HashMap::new(),
                on_path: HashSet::new(),
                path_nodes: Vec::new(),
                visits: 0,
                budget,
                ghi_repairs: 0,
                aborted: false,
            };
            let r = s.create_node(root, rem, true);
            debug_assert_eq!(r, 0);
            s
        }

        fn rep_deps_match_path(&self, deps: &[(usize, usize)]) -> bool {
            deps.iter()
                .all(|(rd, gid)| self.path_nodes.get(*rd) == Some(gid))
        }

        fn get_or_make_child(&mut self, parent_idx: usize, target_gid: usize) -> usize {
            let rem = self.nodes[parent_idx].rem.sub_plies(1);
            if let Some(rd) = self.path_nodes.iter().position(|&g| g == target_gid) {
                let idx = self.nodes.len();
                self.nodes.push(GNode {
                    gid: target_gid,
                    rem,
                    pn: INF,
                    dn: 0,
                    expanded: true,
                    terminal: true,
                    children: Vec::new(),
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: rem,
                    rep_deps: vec![(rd, target_gid)],
                });
                return idx;
            }
            if let Some(&existing) = self.arena_index.get(&(target_gid, rem)) {
                let valid =
                    if self.nodes[existing].dn == 0 && !self.nodes[existing].rep_deps.is_empty() {
                        self.rep_deps_match_path(&self.nodes[existing].rep_deps)
                    } else {
                        true
                    };
                if valid {
                    return existing;
                }
                self.ghi_repairs += 1;
                return self.create_node(target_gid, rem, false);
            }
            self.create_node(target_gid, rem, true)
        }

        fn create_node(&mut self, gid: usize, rem: MateLen, register: bool) -> usize {
            let idx = self.nodes.len();
            let (mut pn, mut dn, mut terminal, mut proven_len, mut disproven_len) = (
                1u32,
                1u32,
                false,
                MateLen::UNBOUNDED_PLUS_1,
                MateLen::MINUS_1,
            );
            if self.graph.mate_leaf[gid] {
                pn = 0;
                dn = INF;
                terminal = true;
                proven_len = MateLen::ZERO;
            } else if rem <= MateLen::ZERO {
                pn = INF;
                dn = 0;
                terminal = true;
                disproven_len = MateLen::ZERO;
            } else {
                let (dbound, pbound) = self.bounds.range(gid);
                if pbound <= rem {
                    pn = 0;
                    dn = INF;
                    terminal = true;
                    proven_len = pbound;
                } else if rem <= dbound {
                    pn = INF;
                    dn = 0;
                    terminal = true;
                    disproven_len = dbound;
                }
            }
            self.nodes.push(GNode {
                gid,
                rem,
                pn,
                dn,
                expanded: terminal,
                terminal,
                children: Vec::new(),
                proven_len,
                disproven_len,
                rep_deps: Vec::new(),
            });
            if register {
                self.arena_index.insert((gid, rem), idx);
            }
            idx
        }

        fn expand(&mut self, idx: usize) {
            let gid = self.nodes[idx].gid;
            let raw_children = self.graph.children[gid].clone();
            if raw_children.is_empty() {
                // Both an empty OR node and a non-mate_leaf empty AND node have no
                // path to `mate_leaf` at any horizon -> unbounded disproof.
                self.nodes[idx].pn = INF;
                self.nodes[idx].dn = 0;
                self.nodes[idx].disproven_len = MateLen::UNBOUNDED;
                self.nodes[idx].expanded = true;
                self.nodes[idx].terminal = true;
                self.bounds.record_disproof(gid, MateLen::UNBOUNDED);
                return;
            }
            let mut cs = Vec::with_capacity(raw_children.len());
            for child_gid in raw_children {
                cs.push(self.get_or_make_child(idx, child_gid));
            }
            self.nodes[idx].children = cs;
            self.nodes[idx].expanded = true;
        }

        fn search(&mut self, idx: usize, thpn: u32, thdn: u32) {
            self.visits += 1;
            if self.visits > self.budget {
                self.aborted = true;
                return;
            }
            if self.nodes[idx].terminal
                || self.nodes[idx].pn == 0
                || (self.nodes[idx].dn == 0 && self.rep_deps_match_path(&self.nodes[idx].rep_deps))
            {
                return;
            }
            let gid = self.nodes[idx].gid;
            self.path_nodes.push(gid);
            self.on_path.insert(idx);
            self.search_inner(idx, thpn, thdn);
            self.on_path.remove(&idx);
            self.path_nodes.pop();
        }

        fn search_inner(&mut self, idx: usize, thpn: u32, thdn: u32) {
            let gid = self.nodes[idx].gid;
            let is_or = self.graph.kinds[gid] == NodeKind::Or;
            let rem = self.nodes[idx].rem;
            let my_depth = self.path_nodes.len() - 1;

            loop {
                if self.aborted {
                    return;
                }
                if !self.nodes[idx].expanded {
                    self.expand(idx);
                    if self.nodes[idx].terminal {
                        return;
                    }
                }

                // Repair any cached/shared dn == 0 children whose repetition
                // ancestors no longer match the active stack.
                let mut repaired = false;
                let snapshot = self.nodes[idx].children.clone();
                for (slot, c) in snapshot.into_iter().enumerate() {
                    if self.nodes[c].dn == 0
                        && !self.nodes[c].rep_deps.is_empty()
                        && !self.rep_deps_match_path(&self.nodes[c].rep_deps)
                    {
                        let cg = self.nodes[c].gid;
                        let rem_c = rem.sub_plies(1);
                        self.ghi_repairs += 1;
                        let fresh = self.create_node(cg, rem_c, false);
                        self.nodes[idx].children[slot] = fresh;
                        repaired = true;
                        break;
                    }
                }
                if repaired {
                    continue;
                }

                let children = self.nodes[idx].children.clone();
                let (pn_n, dn_n) = if is_or {
                    let mut min_pn = INF;
                    let mut sum_dn = 0u32;
                    for &c in &children {
                        if self.path_nodes.contains(&self.nodes[c].gid) {
                            sum_dn = sat_add(sum_dn, 0);
                        } else {
                            min_pn = min_pn.min(self.nodes[c].pn);
                            sum_dn = sat_add(sum_dn, self.nodes[c].dn);
                        }
                    }
                    (min_pn, sum_dn)
                } else {
                    let mut sum_pn = 0u32;
                    let mut min_dn = INF;
                    for &c in &children {
                        if self.path_nodes.contains(&self.nodes[c].gid) {
                            sum_pn = INF;
                            min_dn = 0;
                        } else {
                            sum_pn = sat_add(sum_pn, self.nodes[c].pn);
                            min_dn = min_dn.min(self.nodes[c].dn);
                        }
                    }
                    (sum_pn, min_dn)
                };

                if pn_n == 0 {
                    let plen = if is_or {
                        children
                            .iter()
                            .filter(|&&c| {
                                self.nodes[c].pn == 0
                                    && !self.path_nodes.contains(&self.nodes[c].gid)
                            })
                            .map(|&c| self.nodes[c].proven_len.add_plies(1))
                            .min()
                            .unwrap_or(rem)
                    } else {
                        children
                            .iter()
                            .map(|&c| self.nodes[c].proven_len.add_plies(1))
                            .max()
                            .unwrap_or(rem)
                    };
                    self.nodes[idx].pn = 0;
                    self.nodes[idx].dn = INF;
                    self.nodes[idx].proven_len = plen;
                    self.nodes[idx].rep_deps.clear();
                    self.bounds.record_proven(gid, plen);
                    return;
                }

                if dn_n == 0 {
                    let mut deps: Vec<(usize, usize)> = Vec::new();
                    let mut all_unbounded = true;
                    let mut best_dlen = if is_or {
                        MateLen::UNBOUNDED
                    } else {
                        MateLen::MINUS_1
                    };
                    if is_or {
                        for &c in &children {
                            if let Some(rd) =
                                self.path_nodes.iter().position(|&g| g == self.nodes[c].gid)
                            {
                                all_unbounded = false;
                                if rem < best_dlen {
                                    best_dlen = rem;
                                }
                                if rd < my_depth {
                                    let d = (rd, self.nodes[c].gid);
                                    if !deps.contains(&d) {
                                        deps.push(d);
                                    }
                                }
                                continue;
                            }
                            for &d in &self.nodes[c].rep_deps {
                                if d.0 < my_depth && !deps.contains(&d) {
                                    deps.push(d);
                                }
                            }
                            if !self.nodes[c].disproven_len.is_unbounded() {
                                all_unbounded = false;
                                let cand = self.nodes[c].disproven_len.add_plies(1);
                                if cand < best_dlen {
                                    best_dlen = cand;
                                }
                            }
                        }
                    } else {
                        let chosen = children
                            .iter()
                            .filter_map(|&c| {
                                let cyc =
                                    self.path_nodes.iter().position(|&g| g == self.nodes[c].gid);
                                if cyc.is_none() && self.nodes[c].dn != 0 {
                                    return None;
                                }
                                let has_deps = if let Some(rd) = cyc {
                                    rd < my_depth
                                } else {
                                    !self.nodes[c].rep_deps.is_empty()
                                };
                                let unbounded =
                                    cyc.is_none() && self.nodes[c].disproven_len.is_unbounded();
                                Some((has_deps, !unbounded, c, cyc))
                            })
                            .min_by_key(|&(has_deps, not_unbounded, _, _)| {
                                (has_deps, not_unbounded)
                            });
                        if let Some((_, _, c, cyc)) = chosen {
                            if let Some(rd) = cyc {
                                all_unbounded = false;
                                best_dlen = rem;
                                if rd < my_depth {
                                    deps.push((rd, self.nodes[c].gid));
                                }
                            } else {
                                for &d in &self.nodes[c].rep_deps {
                                    if d.0 < my_depth && !deps.contains(&d) {
                                        deps.push(d);
                                    }
                                }
                                if !self.nodes[c].disproven_len.is_unbounded() {
                                    all_unbounded = false;
                                    best_dlen = self.nodes[c].disproven_len.add_plies(1);
                                }
                            }
                        }
                    }
                    let final_dlen = if all_unbounded {
                        MateLen::UNBOUNDED
                    } else {
                        best_dlen.max(rem)
                    };
                    self.nodes[idx].pn = INF;
                    self.nodes[idx].dn = 0;
                    self.nodes[idx].disproven_len = final_dlen;
                    self.nodes[idx].rep_deps = deps;
                    if self.nodes[idx].rep_deps.is_empty() {
                        self.bounds.record_disproof(gid, final_dlen);
                    }
                    return;
                }

                self.nodes[idx].pn = pn_n;
                self.nodes[idx].dn = dn_n;

                if pn_n >= thpn || dn_n >= thdn {
                    return;
                }

                let key_val = |s: &Self, c: usize| {
                    if s.path_nodes.contains(&s.nodes[c].gid) {
                        if is_or {
                            INF
                        } else {
                            0
                        }
                    } else if is_or {
                        s.nodes[c].pn
                    } else {
                        s.nodes[c].dn
                    }
                };
                let mut best = usize::MAX;
                let mut best_key = INF;
                for &c in &children {
                    if self.nodes[c].terminal
                        || self.nodes[c].pn == 0
                        || self.nodes[c].dn == 0
                        || self.on_path.contains(&c)
                        || self.path_nodes.contains(&self.nodes[c].gid)
                    {
                        continue;
                    }
                    let k = key_val(self, c);
                    if k < best_key {
                        best_key = k;
                        best = c;
                    }
                }
                if best == usize::MAX {
                    return;
                }
                let mut second_val = INF;
                for &c in &children {
                    if c == best {
                        continue;
                    }
                    let k = key_val(self, c);
                    if k < second_val {
                        second_val = k;
                    }
                }
                let (bpn, bdn) = (self.nodes[best].pn, self.nodes[best].dn);
                let (thpn_c, thdn_c) = if is_or {
                    (
                        thpn.min(second_val.saturating_add(1).min(INF)),
                        thdn.saturating_sub(dn_n).saturating_add(bdn).min(INF),
                    )
                } else {
                    (
                        thpn.saturating_sub(pn_n).saturating_add(bpn).min(INF),
                        thdn.min(second_val.saturating_add(1).min(INF)),
                    )
                };
                if bpn >= thpn_c || bdn >= thdn_c {
                    return;
                }
                self.search(best, thpn_c, thdn_c);
                if self.aborted {
                    return;
                }
            }
        }
    }

    /// Solve whether `root` can force a leaf within `max_depth` steps on `graph`.
    ///
    /// Returns [`GraphVerdict::Unknown`] (never panicking or polluting `bounds`) if
    /// `graph` fails [`crate::soundness::graph_shape_ok`], `root` is out of range,
    /// or `bounds` is bound to a different graph.
    pub fn solve_graph_within(
        graph: &Graph,
        root: usize,
        max_depth: u32,
        bounds: &mut GraphSharedBounds,
        budget: u64,
    ) -> GraphOutcome {
        if !crate::soundness::graph_shape_ok(graph)
            || root >= graph.kinds.len()
            || !bounds.matches_graph(graph)
        {
            return GraphOutcome {
                verdict: GraphVerdict::Unknown,
                visits: 0,
                ghi_repairs: 0,
                ghi_aborts: 0,
            };
        }
        let rem = MateLen::from_plies(max_depth as usize);
        let mut solver = GraphBoundedDfpn::new(graph, root, rem, bounds, budget);
        if !solver.nodes[0].terminal && !solver.aborted {
            solver.search(0, INF, INF);
        }
        if solver.aborted {
            return GraphOutcome {
                verdict: GraphVerdict::Unknown,
                visits: solver.visits,
                ghi_repairs: solver.ghi_repairs,
                ghi_aborts: 0,
            };
        }
        let pn = solver.nodes[0].pn;
        let dn = solver.nodes[0].dn;
        let root_reps_empty = solver.nodes[0].rep_deps.is_empty();
        debug_assert!(
            !(dn == 0 && !root_reps_empty),
            "root rep_deps must be empty at my_depth == 0"
        );
        if pn == 0 {
            let plen = solver.nodes[0]
                .proven_len
                .plies()
                .map(|p| p as u32)
                .unwrap_or(max_depth);
            GraphOutcome {
                verdict: GraphVerdict::Proven(plen),
                visits: solver.visits,
                ghi_repairs: solver.ghi_repairs,
                ghi_aborts: 0,
            }
        } else if dn == 0 {
            GraphOutcome {
                verdict: GraphVerdict::DisprovenWithin { root_reps_empty },
                visits: solver.visits,
                ghi_repairs: solver.ghi_repairs,
                ghi_aborts: u64::from(!root_reps_empty),
            }
        } else {
            GraphOutcome {
                verdict: GraphVerdict::Unknown,
                visits: solver.visits,
                ghi_repairs: solver.ghi_repairs,
                ghi_aborts: 0,
            }
        }
    }

    /// Iterative bounded shortening on general `Graph` (`d -> d - 1`), sharing
    /// `GraphSharedBounds` across iterations just like KH minimization.
    /// Returns `(None, 0, true)` safely without panicking on malformed graphs or
    /// out-of-range `root`.
    pub fn minimize_graph_mate(
        graph: &Graph,
        root: usize,
        upper_bound: u32,
        budget: u64,
    ) -> (Option<u32>, u64, bool) {
        if !crate::soundness::graph_shape_ok(graph) || root >= graph.kinds.len() {
            return (None, 0, true);
        }
        let mut bounds = GraphSharedBounds::for_graph(graph);
        let mut best: Option<u32> = None;
        let mut total_repairs = 0u64;
        let mut all_empty = true;
        let mut target = upper_bound;
        loop {
            let out = solve_graph_within(graph, root, target, &mut bounds, budget);
            total_repairs += out.ghi_repairs;
            match out.verdict {
                GraphVerdict::Proven(p) => {
                    best = Some(p);
                    if p == 0 {
                        return (Some(0), total_repairs, all_empty);
                    }
                    target = p - 1;
                }
                GraphVerdict::DisprovenWithin { root_reps_empty } => {
                    all_empty &= root_reps_empty;
                    if !root_reps_empty {
                        return (None, total_repairs, false);
                    }
                    return (best, total_repairs, all_empty);
                }
                GraphVerdict::Unknown => {
                    return (None, total_repairs, all_empty);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_min_tt_clusters_honors_valid_values_exactly() {
        // Unset resolves to the historical default, without a warning.
        assert_eq!(
            resolve_min_tt_clusters(None),
            (DEFAULT_MIN_TT_CLUSTERS, None)
        );
        assert_eq!(resolve_min_tt_clusters(Some("64")), (64, None));
        assert_eq!(resolve_min_tt_clusters(Some("32768")), (1 << 15, None));
        assert_eq!(resolve_min_tt_clusters(Some("2097152")), (1 << 21, None));
        // MAX itself is a legitimate request and is honored exactly.
        assert_eq!(
            resolve_min_tt_clusters(Some("4194304")),
            (shortest_tt::MAX_TT_CLUSTERS, None)
        );
    }

    #[test]
    fn resolve_min_tt_clusters_clamps_oversized_requests_with_warning() {
        // The z144 R-B protocol's `1 << 23` arm: must clamp to MAX, not fall
        // back to the `1 << 15` default (the pre-fix silent fallback).
        let (effective, warning) = resolve_min_tt_clusters(Some("8388608"));
        assert_eq!(effective, shortest_tt::MAX_TT_CLUSTERS);
        assert!(warning.is_some());
        // The historical panic value clamps instead of overflowing.
        let (effective, warning) = resolve_min_tt_clusters(Some("9223372036854775808"));
        assert_eq!(effective, shortest_tt::MAX_TT_CLUSTERS);
        assert!(warning.is_some());
        // Just above MAX clamps as well.
        let (effective, warning) = resolve_min_tt_clusters(Some("4194305"));
        assert_eq!(effective, shortest_tt::MAX_TT_CLUSTERS);
        assert!(warning.is_some());
    }

    #[test]
    fn resolve_min_tt_clusters_adjusts_other_bad_values_with_warning() {
        // Below the minimum cluster count: raised to 64, with a warning.
        let (effective, warning) = resolve_min_tt_clusters(Some("32"));
        assert_eq!(effective, 64);
        assert!(warning.is_some());
        // Not a power of two: rounded up like every other path, with a warning.
        let (effective, warning) = resolve_min_tt_clusters(Some("100"));
        assert_eq!(effective, 128);
        assert!(warning.is_some());
        // Unparseable: default, with a warning (never silent).
        let (effective, warning) = resolve_min_tt_clusters(Some("not-a-number"));
        assert_eq!(effective, DEFAULT_MIN_TT_CLUSTERS);
        assert!(warning.is_some());
    }

    #[test]
    fn resolve_min_tt_clusters_with_large_only_replaces_the_unset_default() {
        // Unset + opt-in: the large capacity, no warning.
        assert_eq!(
            resolve_min_tt_clusters_with_large(None, true),
            (LARGE_MIN_TT_CLUSTERS, None)
        );
        // Unset without the opt-in: the historical default.
        assert_eq!(
            resolve_min_tt_clusters_with_large(None, false),
            (DEFAULT_MIN_TT_CLUSTERS, None)
        );
        // An explicit value always wins over the flag and resolves
        // exactly as before.
        assert_eq!(
            resolve_min_tt_clusters_with_large(Some("64"), true),
            (64, None)
        );
        assert_eq!(
            resolve_min_tt_clusters_with_large(Some("32768"), true),
            (1 << 15, None)
        );
        // An explicit but unparseable value keeps the historical
        // fallback (default + warning); the flag does not rescue it.
        let (effective, warning) = resolve_min_tt_clusters_with_large(Some("not-a-number"), true);
        assert_eq!(effective, DEFAULT_MIN_TT_CLUSTERS);
        assert!(warning.is_some());
    }

    #[test]
    fn resolve_min_par_knobs_honor_defaults_and_bounds() {
        assert_eq!(resolve_min_par_threads(None), DEFAULT_MIN_PAR_THREADS);
        assert_eq!(resolve_min_par_threads(Some("1")), 1);
        assert_eq!(resolve_min_par_threads(Some("0")), 1);
        assert_eq!(resolve_min_par_threads(Some("4")), 4);
        assert_eq!(resolve_min_par_threads(Some("1000")), 64);
        assert_eq!(
            resolve_min_par_threads(Some("bad")),
            DEFAULT_MIN_PAR_THREADS
        );

        assert_eq!(resolve_min_par_clusters(None), DEFAULT_MIN_PAR_CLUSTERS);
        assert_eq!(resolve_min_par_clusters(Some("32768")), 32_768);
        assert_eq!(resolve_min_par_clusters(Some("16")), 64);
        assert_eq!(
            resolve_min_par_clusters(Some("bad")),
            DEFAULT_MIN_PAR_CLUSTERS
        );
    }

    #[test]
    fn root_parallel_disproof_matches_single_thread_on_z076_and_shorter_mate() {
        // z076: exact minimal 9-ply mate. Give an initial 11-ply proof bound
        // so parallel disproof exercises both shortening (if needed) and
        // exact minimal disproof at rem=7.
        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut tt_init = shortest_tt::BoundedTt::with_clusters(256);
        let mut b_init = SharedBounds::new(Color::Black, true);
        let mut c_init = Control::new(None, None, Some(200_000));
        let init_dag = {
            let mut s =
                shortest_tt::BoundedTtDfpn::new(&mut tt_init, &mut b_init, false, &mut c_init);
            let r = s.solve(&z076, true, MateLen::from_plies(11));
            assert_eq!(r.pn, 0);
            Arc::new(
                s.extract_proof_dag(&z076, MateLen::from_plies(11))
                    .unwrap()
                    .unwrap(),
            )
        };

        let mut b1 = SharedBounds::new(Color::Black, true);
        let mut c1 = Control::new(None, None, Some(2_000_000));
        let single = minimize_strict_mate_with_bounds_par(
            &z076,
            Color::Black,
            11,
            Some(&init_dag),
            &mut b1,
            MinimizationPolicy::ProofDagGuided,
            &mut c1,
            ParConfig {
                threads: 1,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: None,
            },
        );

        let mut b4 = SharedBounds::new(Color::Black, true);
        let mut c4 = Control::new(None, None, Some(2_000_000));
        let parallel = minimize_strict_mate_with_bounds_par(
            &z076,
            Color::Black,
            11,
            Some(&init_dag),
            &mut b4,
            MinimizationPolicy::ProofDagGuided,
            &mut c4,
            ParConfig {
                threads: 4,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: None,
            },
        );

        match (single, parallel) {
            (
                ShortestOutcome::ExactMinimal {
                    strict_plies: p1, ..
                },
                ShortestOutcome::ExactMinimal {
                    strict_plies: p4,
                    pv: pv4,
                    stats: stats4,
                    ..
                },
            ) => {
                assert_eq!(p1, 9);
                assert_eq!(p4, 9);
                assert!(
                    stats4.bounded_visits > 0,
                    "parallel worker path must perform work when stall_probe_budget == 0"
                );
                assert!(verify_pv_for(&z076, &pv4, Color::Black));
            }
            (s, p) => panic!("expected ExactMinimal parity, got single={s:?} parallel={p:?}"),
        }
    }

    #[test]
    fn root_parallel_early_mate_cancellation_shortens_and_certifies() {
        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut tt_init = shortest_tt::BoundedTt::with_clusters(256);
        let mut b_init = SharedBounds::new(Color::Black, true);
        let mut c_init = Control::new(None, None, Some(200_000));
        let init_dag = {
            let mut s =
                shortest_tt::BoundedTtDfpn::new(&mut tt_init, &mut b_init, false, &mut c_init);
            let r = s.solve(&z076, true, MateLen::from_plies(13));
            assert_eq!(r.pn, 0);
            Arc::new(
                s.extract_proof_dag(&z076, MateLen::from_plies(13))
                    .unwrap()
                    .unwrap(),
            )
        };

        let mut bounds = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(2_000_000));
        let out = minimize_strict_mate_with_bounds_par(
            &z076,
            Color::Black,
            13,
            Some(&init_dag),
            &mut bounds,
            MinimizationPolicy::ProofDagGuided,
            &mut ctl,
            ParConfig {
                threads: 4,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: None,
            },
        );
        match out {
            ShortestOutcome::ExactMinimal {
                strict_plies,
                pv,
                stats,
                ..
            } => {
                assert_eq!(strict_plies, 9);
                assert!(
                    stats.bounded_visits > 0,
                    "parallel worker path must perform work when stall_probe_budget == 0"
                );
                assert!(verify_pv_for(&z076, &pv, Color::Black));
            }
            other => panic!("expected ExactMinimal(9), got {other:?}"),
        }
    }

    #[test]
    fn root_parallel_worker_panic_cancels_siblings_and_demotes_to_incomplete() {
        static OBSERVED_CANCEL: AtomicBool = AtomicBool::new(false);
        OBSERVED_CANCEL.store(false, Ordering::SeqCst);

        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut tt_init = shortest_tt::BoundedTt::with_clusters(256);
        let mut b_init = SharedBounds::new(Color::Black, true);
        let mut c_init = Control::new(None, None, Some(200_000));
        let init_dag = {
            let mut s =
                shortest_tt::BoundedTtDfpn::new(&mut tt_init, &mut b_init, false, &mut c_init);
            let r = s.solve(&z076, true, MateLen::from_plies(9));
            assert_eq!(r.pn, 0);
            Arc::new(
                s.extract_proof_dag(&z076, MateLen::from_plies(9))
                    .unwrap()
                    .unwrap(),
            )
        };

        let mut bounds = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(2_000_000));
        let outcome = minimize_strict_mate_with_bounds_par(
            &z076,
            Color::Black,
            9,
            Some(&init_dag),
            &mut bounds,
            MinimizationPolicy::ProofDagGuided,
            &mut ctl,
            ParConfig {
                threads: 4,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: Some(1),
                observed_cancel: Some(&OBSERVED_CANCEL),
                observed_peak_bytes: None,
            },
        );

        assert!(
            OBSERVED_CANCEL.load(Ordering::Acquire),
            "worker panic must immediately raise the shared sibling cancel flag"
        );
        match outcome {
            ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason,
                ..
            } => {
                assert_eq!(best_plies, 9, "must preserve best verified upper bound");
                assert!(best_pv.is_some(), "must preserve verified best_pv");
                assert!(best_proof.is_some(), "must preserve verified best_proof");
                assert_eq!(
                    stop_reason, None,
                    "worker panic demotes cleanly to Incomplete without forging external stop"
                );
            }
            ShortestOutcome::ExactMinimal { .. } => {
                panic!("worker panic must NEVER promote to ExactMinimal");
            }
        }
    }

    fn seed_other_root_moves_disproven(
        board: &Board,
        attacker: Color,
        rem_c: MateLen,
        keep_mv: Move,
        tt: &mut shortest_tt::BoundedTt,
    ) -> usize {
        let mut moves = checking_moves(board);
        order_checking_moves(board, &mut moves);
        let mut seeded = 0usize;
        for mv in moves {
            if mv == keep_mv {
                continue;
            }
            let child = board.apply(mv);
            let atk_bits = crate::tt_dfpn::pack_hand(child.hand(attacker));
            let def_bits = crate::tt_dfpn::pack_hand(child.hand(attacker.opp()));
            tt.store(
                child.board_hash,
                child.board_hash2,
                false,
                atk_bits,
                def_bits,
                INF,
                0,
                rem_c,
                MateLen::UNBOUNDED_PLUS_1,
                rem_c,
                1,
                None,
                false,
            );
            seeded += 1;
        }
        seeded
    }

    #[test]
    fn root_parallel_unknown_branch_demotes_to_incomplete_without_root_disproof() {
        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut parent_tt = shortest_tt::BoundedTt::with_clusters(256);
        let mut moves = checking_moves(&z076);
        order_checking_moves(&z076, &mut moves);
        let hard_mv = moves
            .iter()
            .copied()
            .find(|&mv| {
                let mut tt_p = shortest_tt::BoundedTt::with_clusters(64);
                let mut b_p = SharedBounds::new(Color::Black, true);
                let mut c_p = Control::new(None, None, Some(10));
                let mut s_p = shortest_tt::BoundedTtDfpn::new(&mut tt_p, &mut b_p, false, &mut c_p);
                let r = s_p.solve_with_root_ancestor(
                    z076.hash,
                    &z076.apply(mv),
                    false,
                    MateLen::from_plies(6),
                );
                r.stop_reason == Some(StopReason::NodeBudget)
            })
            .expect("z076 must have a branch that exceeds 10 nodes at rem=7");
        // Fix all branches except `hard_mv` as already disproven in `parent_tt`.
        seed_other_root_moves_disproven(
            &z076,
            Color::Black,
            MateLen::from_plies(6),
            hard_mv,
            &mut parent_tt,
        );
        let bounds = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(10));
        let mut stats = ShortestStats::default();
        let outcome = run_root_parallel_disproof(
            &z076,
            Color::Black,
            MateLen::from_plies(7),
            &parent_tt,
            &bounds,
            false,
            ParConfig {
                threads: 4,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: None,
            },
            &mut ctl,
            &mut stats,
        );
        match outcome {
            ParallelOutcome::Incomplete(Some(StopReason::NodeBudget)) => {}
            ParallelOutcome::Proven(_) => panic!("tight budget must not prove"),
            ParallelOutcome::DisprovenClean => {
                panic!("Unknown branch must not certify DisprovenClean")
            }
            ParallelOutcome::HistoryDependentFallback => {
                panic!("tight budget must report NodeBudget, not HistoryDependentFallback")
            }
            ParallelOutcome::Incomplete(other) => {
                panic!("expected Incomplete(Some(NodeBudget)), got Incomplete({other:?})");
            }
        }
        assert_eq!(
            bounds.final_range(&z076, Color::Black).0,
            MateLen::MINUS_1,
            "Incomplete parallel outcome must not record root disproof"
        );
    }

    #[test]
    fn root_parallel_hd_disproof_does_not_record_root_disproof() {
        // Perpetual check position (outside promotion zone): White King on 5e,
        // White pawns blocking 6d..3d, 6e, 3e, 6f, 3f; Black Rook on 4f;
        // Black Knights on 4h/3h protecting 5f/4f.
        // R4f-5f -> K5e-4e -> R5f-4f -> K4e-5e cycles back to root_hash (`dn==0, hd==true`),
        // while R4f-4e -> K5e-4e is an UNBOUNDED non-hd disproof (`dn==0, hd==false`).
        // Fix the non-hd branch as already disproven in `parent_tt` so ONLY the `hd` branch
        // remains pending, and verify `HistoryDependentFallback` without root disproof.
        let board = Board::from_sfen("9/9/9/3pppp2/3pk1p2/3p1Rp2/9/5NN2/9 b - 1").unwrap();
        let mut parent_tt = shortest_tt::BoundedTt::with_clusters(256);
        let moves = checking_moves(&board);
        assert_eq!(moves.len(), 2);
        // Identify the `hd == true` move deterministically and pre-seed the other.
        let hd_mv = moves
            .iter()
            .copied()
            .find(|&mv| {
                let mut tt_probe = shortest_tt::BoundedTt::with_clusters(64);
                let mut b_probe = SharedBounds::new(Color::Black, true);
                let mut c_probe = Control::new(None, None, Some(50_000));
                let mut s_probe = shortest_tt::BoundedTtDfpn::new(
                    &mut tt_probe,
                    &mut b_probe,
                    false,
                    &mut c_probe,
                );
                let r = s_probe.solve_with_root_ancestor(
                    board.hash,
                    &board.apply(mv),
                    false,
                    MateLen::from_plies(6),
                );
                r.dn == 0 && r.hd
            })
            .expect("expected an hd==true checking move");
        let seeded = seed_other_root_moves_disproven(
            &board,
            Color::Black,
            MateLen::from_plies(6),
            hd_mv,
            &mut parent_tt,
        );
        assert_eq!(seeded, 1);

        let bounds = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(200_000));
        let mut stats = ShortestStats::default();
        let outcome = run_root_parallel_disproof(
            &board,
            Color::Black,
            MateLen::from_plies(7),
            &parent_tt,
            &bounds,
            false,
            ParConfig {
                threads: 2,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: None,
            },
            &mut ctl,
            &mut stats,
        );
        assert!(
            matches!(outcome, ParallelOutcome::HistoryDependentFallback),
            "hd==true disproof branch must demote to HistoryDependentFallback (never DisprovenClean)"
        );
        assert_eq!(
            bounds.final_range(&board, Color::Black).0,
            MateLen::MINUS_1,
            "hd==true disproof must not record root disproof in SharedBounds"
        );
    }

    #[test]
    fn root_parallel_combined_search_and_extraction_respects_node_budget() {
        // Use a single pending winning branch (all other root moves pre-disproven in
        // `parent_tt`) so `run_root_parallel_disproof` runs deterministically on 1 worker.
        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut parent_tt = shortest_tt::BoundedTt::with_clusters(256);
        let bounds = SharedBounds::new(Color::Black, true);
        let moves = checking_moves(&z076);
        let winning_mv = moves
            .iter()
            .copied()
            .find(|&mv| {
                let mut tt_p = shortest_tt::BoundedTt::with_clusters(256);
                let mut b_p = SharedBounds::new(Color::Black, true);
                let mut c_p = Control::new(None, None, Some(200_000));
                let mut s_p = shortest_tt::BoundedTtDfpn::new(&mut tt_p, &mut b_p, false, &mut c_p);
                let r = s_p.solve_with_root_ancestor(
                    z076.hash,
                    &z076.apply(mv),
                    false,
                    MateLen::from_plies(10),
                );
                r.pn == 0
            })
            .expect("z076 must have a winning move within 11 plies");
        seed_other_root_moves_disproven(
            &z076,
            Color::Black,
            MateLen::from_plies(10),
            winning_mv,
            &mut parent_tt,
        );

        // Measure deterministic search-only node count on that single pending branch.
        let mut search_only_ctl = Control::new(None, None, None);
        {
            let mut tt_s = shortest_tt::BoundedTt::with_clusters(256);
            let mut b_s = SharedBounds::new(Color::Black, true);
            let mut s_s =
                shortest_tt::BoundedTtDfpn::new(&mut tt_s, &mut b_s, false, &mut search_only_ctl);
            s_s.set_seq_or_rem(MateLen::from_plies(7));
            let r = s_s.solve_with_root_ancestor(
                z076.hash,
                &z076.apply(winning_mv),
                false,
                MateLen::from_plies(10),
            );
            assert_eq!(r.pn, 0);
        }
        let search_nodes = search_only_ctl.nodes_used();

        // Measure deterministic search + extraction node count via `run_root_parallel_disproof`.
        let mut full_ctl = Control::new(None, None, None);
        let mut full_stats = ShortestStats::default();
        let full_out = run_root_parallel_disproof(
            &z076,
            Color::Black,
            MateLen::from_plies(11),
            &parent_tt,
            &bounds,
            false,
            ParConfig {
                threads: 4,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: None,
            },
            &mut full_ctl,
            &mut full_stats,
        );
        assert!(matches!(full_out, ParallelOutcome::Proven(_)));
        let full_nodes = full_ctl.nodes_used();
        assert!(
            full_nodes > search_nodes + 10,
            "extraction must consume nodes beyond search ({full_nodes} vs {search_nodes})"
        );

        // Set budget strictly above `search_nodes` and strictly below `full_nodes` so
        // search succeeds and ONLY search + extraction combined exhausts the budget.
        let tight_limit = search_nodes + (full_nodes - search_nodes) / 2;
        let mut tight_ctl = Control::new(None, None, Some(tight_limit));
        let mut tight_stats = ShortestStats::default();
        let tight_out = run_root_parallel_disproof(
            &z076,
            Color::Black,
            MateLen::from_plies(11),
            &parent_tt,
            &bounds,
            false,
            ParConfig {
                threads: 4,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: None,
            },
            &mut tight_ctl,
            &mut tight_stats,
        );
        assert!(
            matches!(
                tight_out,
                ParallelOutcome::Incomplete(Some(StopReason::NodeBudget))
            ),
            "combined search+extraction budget exhaustion must return Incomplete(Some(NodeBudget))"
        );
        assert!(
            tight_ctl.nodes_used() <= tight_limit + 5,
            "total absorbed nodes ({}) must stay within tight_limit ({tight_limit}) + overshoot",
            tight_ctl.nodes_used()
        );
        assert_eq!(bounds.final_range(&z076, Color::Black).0, MateLen::MINUS_1);
    }

    #[test]
    fn root_parallel_memory_budget_caps_workers_and_rejects_over_budget() {
        static OBSERVED_PEAK: AtomicUsize = AtomicUsize::new(0);
        OBSERVED_PEAK.store(0, Ordering::SeqCst);

        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut parent_tt = shortest_tt::BoundedTt::with_clusters(256);
        let mut bounds = SharedBounds::new(Color::Black, true);

        // Seed `bounds` with an indexed proof DAG so `use_guidance = true`
        // exercises `clone_for_worker(true, ...)`, `copy_subdag_into_budgeted`,
        // and `ExtractMemGuard` ownership transfer during parallel extraction.
        let init_dag = {
            let mut tt_init = shortest_tt::BoundedTt::with_clusters(256);
            let mut b_init = SharedBounds::new(Color::Black, true);
            let mut c_init = Control::new(None, None, Some(200_000));
            let mut s_init =
                shortest_tt::BoundedTtDfpn::new(&mut tt_init, &mut b_init, false, &mut c_init);
            let r = s_init.solve(&z076, true, MateLen::from_plies(11));
            assert_eq!(r.pn, 0);
            Arc::new(
                s_init
                    .extract_proof_dag(&z076, MateLen::from_plies(11))
                    .unwrap()
                    .unwrap(),
            )
        };
        let mut idx_ctl = Control::unlimited();
        let (_, hints) =
            verify_and_index_proof_dag_strict(&z076, &init_dag, Color::Black, &mut idx_ctl)
                .unwrap()
                .unwrap();
        for (k, h) in hints {
            bounds.record_proven(
                k,
                MateLen::from_plies(h.exact_plies),
                Some((Arc::clone(&init_dag), h.proof_id, h.attack_move)),
            );
        }
        let base_bytes = parent_tt
            .allocated_bytes()
            .saturating_add(bounds.estimated_bytes());
        let min_worker_bytes = 64 * shortest_tt::CLUSTER_BYTES;

        let mut ctl = Control::new(None, None, Some(2_000_000));
        let mut stats = ShortestStats::default();
        let out = run_root_parallel_disproof(
            &z076,
            Color::Black,
            MateLen::from_plies(11),
            &parent_tt,
            &bounds,
            true,
            ParConfig {
                threads: 64,
                clusters_per_worker: 1 << 20,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: TOTAL_PAR_MEMORY_BUDGET_BYTES,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: Some(&OBSERVED_PEAK),
            },
            &mut ctl,
            &mut stats,
        );
        let dag = match out {
            ParallelOutcome::Proven(d) => d,
            _ => panic!("expected ParallelOutcome::Proven"),
        };
        let peak = OBSERVED_PEAK.load(Ordering::Acquire);
        assert!(
            peak >= base_bytes
                .saturating_add(min_worker_bytes)
                .saturating_add(dag.estimated_bytes()),
            "observed peak ({peak}) must include parent ({base_bytes}), worker TT ({min_worker_bytes}), and extracted DAG ({})",
            dag.estimated_bytes()
        );
        assert!(
            peak <= TOTAL_PAR_MEMORY_BUDGET_BYTES,
            "observed peak ({peak}) exceeded 512 MiB cap"
        );

        // Fix all root moves except one as disproven, then reject when over budget.
        let mut moves = checking_moves(&z076);
        order_checking_moves(&z076, &mut moves);
        seed_other_root_moves_disproven(
            &z076,
            Color::Black,
            MateLen::from_plies(10),
            moves[0],
            &mut parent_tt,
        );

        let mut tight_ctl = Control::new(None, None, Some(2_000_000));
        let mut tight_stats = ShortestStats::default();
        let tight_out = run_root_parallel_disproof(
            &z076,
            Color::Black,
            MateLen::from_plies(11),
            &parent_tt,
            &bounds,
            true,
            ParConfig {
                threads: 4,
                clusters_per_worker: 256,
                min_plies: 5,
                stall_probe_budget: 0,
                max_total_bytes: 1024,
                inject_panic_worker: None,
                observed_cancel: None,
                observed_peak_bytes: None,
            },
            &mut tight_ctl,
            &mut tight_stats,
        );
        assert!(matches!(
            tight_out,
            ParallelOutcome::Incomplete(Some(StopReason::MemoryBudget))
        ));
        assert_eq!(bounds.final_range(&z076, Color::Black).0, MateLen::MINUS_1);
    }

    #[test]
    fn shared_bounds_and_extraction_respect_mem_budget_atomically() {
        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut parent_bounds = SharedBounds::new(Color::Black, true);
        // Populate parent `proofs` with a dummy entry so `proofs_map_bytes() > 0`.
        parent_bounds.record_proven(
            ExactBoardKey::from_board(&z076),
            MateLen::from_plies(9),
            Some((Arc::new(ProofDag::new()), ProofId(0), None)),
        );
        assert!(parent_bounds.proofs_map_bytes() > 0);

        // 1. Worker proof-index clone must reserve `proofs_map_bytes()` and reject if over budget,
        //    and `BudgetReservationGuard` must release `initial_worker_bytes` on failure or panic.
        let init_tt_bytes =
            shortest_tt::BoundedTt::initial_clusters_for(256) * shortest_tt::CLUSTER_BYTES;
        let tiny_limit = init_tt_bytes + 16;
        let tiny_mb = Arc::new(shortest_tt::SharedMemBudget::new(0, tiny_limit));
        {
            let tt_guard = shortest_tt::BudgetReservationGuard::try_reserve(
                Some(Arc::clone(&tiny_mb)),
                init_tt_bytes,
            )
            .unwrap();
            let _worker_tt = shortest_tt::BoundedTt::with_clusters_and_guard(
                256,
                Some(Arc::clone(&tiny_mb)),
                tt_guard,
            );
            assert!(matches!(
                parent_bounds.clone_for_worker(true, Some(Arc::clone(&tiny_mb))),
                Err(StopReason::MemoryBudget)
            ));
        }
        assert_eq!(
            tiny_mb
                .used_bytes
                .load(std::sync::atomic::Ordering::Acquire),
            0,
            "BoundedTt drop must roll back initial_worker_bytes when clone_for_worker fails"
        );

        // Panic while holding `BudgetReservationGuard` before `BoundedTt` construction
        // must immediately release `initial_worker_bytes` without leaking.
        let panic_mb = Arc::new(shortest_tt::SharedMemBudget::new(0, init_tt_bytes * 2));
        let panic_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = shortest_tt::BudgetReservationGuard::try_reserve(
                Some(Arc::clone(&panic_mb)),
                init_tt_bytes,
            )
            .unwrap();
            panic!("simulated panic before BoundedTt construction");
        }));
        assert!(panic_res.is_err());
        assert_eq!(
            panic_mb
                .used_bytes
                .load(std::sync::atomic::Ordering::Acquire),
            0,
            "BudgetReservationGuard drop must release reserved bytes on panic"
        );

        // 2. Forced `record_disproof` with dominance must reserve physical HashMap + Vec
        //    bytes, shrink/reset on rollback, and keep `own_estimated_bytes() <= reserved_bytes`
        //    and `own_estimated_bytes() == mem_budget.used_bytes` across every step.
        let dom_tight_limit = 768usize;
        let dom_mb = Arc::new(shortest_tt::SharedMemBudget::new(0, dom_tight_limit));
        {
            let mut dom_bounds = parent_bounds
                .clone_for_worker(false, Some(Arc::clone(&dom_mb)))
                .unwrap();
            let mut b = z076.clone();
            for i in 0..32u8 {
                b.hand_black[0] = i;
                dom_bounds.record_disproof(&b, MateLen::from_plies(5));
                let own = dom_bounds.own_estimated_bytes();
                let used = dom_mb.used_bytes.load(std::sync::atomic::Ordering::Acquire);
                assert!(
                    own <= dom_bounds.reserved_bytes,
                    "physical bytes ({own}) must not exceed reserved_bytes ({}) after step {i}",
                    dom_bounds.reserved_bytes
                );
                assert_eq!(
                    own, used,
                    "own_estimated_bytes ({own}) must match mem_budget.used_bytes ({used}) after step {i}"
                );
            }
            assert!(
                dom_mb.peak_bytes() <= dom_tight_limit,
                "SharedBounds peak ({}) must not exceed budget ({dom_tight_limit})",
                dom_mb.peak_bytes()
            );
            assert!(
                dom_mb.used_bytes.load(std::sync::atomic::Ordering::Acquire) <= dom_tight_limit
            );

            // Also verify `record_proven` growth & rollback preserves physical-to-reserved equality.
            let mut b2 = z076.clone();
            for i in 0..16u8 {
                b2.hand_white[0] = i;
                dom_bounds.record_proven(
                    ExactBoardKey::from_board(&b2),
                    MateLen::from_plies(9),
                    Some((Arc::new(ProofDag::new()), ProofId(0), None)),
                );
                let own = dom_bounds.own_estimated_bytes();
                let used = dom_mb.used_bytes.load(std::sync::atomic::Ordering::Acquire);
                assert!(own <= dom_bounds.reserved_bytes);
                assert_eq!(own, used);
            }
        }
        assert_eq!(
            dom_mb.used_bytes.load(std::sync::atomic::Ordering::Acquire),
            0
        );

        // 3. `extract_child_and_proof_dag` must transfer `ExtractMemGuard` ownership so
        //    `dag.estimated_bytes()` stays reserved until the caller drops the guard.
        let mut tt = shortest_tt::BoundedTt::with_clusters(256);
        let mut b_solve = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(200_000));
        let mut solver = shortest_tt::BoundedTtDfpn::new(&mut tt, &mut b_solve, false, &mut ctl);
        let res = solver.solve(&z076, true, MateLen::from_plies(9));
        assert_eq!(res.pn, 0);

        let extract_mb_tight = Arc::new(shortest_tt::SharedMemBudget::new(0, 64));
        solver.set_mem_budget(Arc::clone(&extract_mb_tight));
        let ext = solver.extract_proof_dag(&z076, MateLen::from_plies(9));
        assert!(matches!(ext, Err(StopReason::MemoryBudget)));
        assert!(extract_mb_tight.peak_bytes() <= 64);

        let first_mv = checking_moves(&z076)
            .into_iter()
            .find(|&mv| {
                let mut tt_c = shortest_tt::BoundedTt::with_clusters(256);
                let mut b_c = SharedBounds::new(Color::Black, true);
                let mut c_c = Control::new(None, None, Some(200_000));
                let mut s_c = shortest_tt::BoundedTtDfpn::new(&mut tt_c, &mut b_c, false, &mut c_c);
                s_c.solve(&z076.apply(mv), false, MateLen::from_plies(8)).pn == 0
            })
            .unwrap();
        let child_board = z076.apply(first_mv);
        let mut tt_child = shortest_tt::BoundedTt::with_clusters(256);
        let mut b_child = SharedBounds::new(Color::Black, true);
        let mut ctl_child = Control::new(None, None, Some(200_000));
        let mut solver_child =
            shortest_tt::BoundedTtDfpn::new(&mut tt_child, &mut b_child, false, &mut ctl_child);
        assert_eq!(
            solver_child
                .solve(&child_board, false, MateLen::from_plies(8))
                .pn,
            0
        );
        let hold_mb = Arc::new(shortest_tt::SharedMemBudget::new(0, 1024 * 1024));
        solver_child.set_mem_budget(Arc::clone(&hold_mb));
        let (held_dag, held_guard) = solver_child
            .extract_child_and_proof_dag(&z076, first_mv, &child_board, MateLen::from_plies(8))
            .unwrap()
            .unwrap();
        assert_eq!(
            hold_mb
                .used_bytes
                .load(std::sync::atomic::Ordering::Acquire),
            held_dag.estimated_bytes(),
            "returned ProofDag must keep its estimated_bytes reserved while ExtractMemGuard is held"
        );
        assert!(hold_mb.peak_bytes() >= held_dag.estimated_bytes());
        drop(held_guard);
        assert_eq!(
            hold_mb
                .used_bytes
                .load(std::sync::atomic::Ordering::Acquire),
            0,
            "dropping ExtractMemGuard must release the held DAG reservation"
        );
    }

    #[test]
    fn shared_bounds_tombstone_hwm_and_independent_physical_check() {
        // Independent theoretical lower bound derived purely from the peak number of
        // simultaneously live entries `n` (load factor <= 7/8 -> power-of-two buckets
        // >= ceil(8n/7)), without reading `capacity()` or calling `hash_physical_bytes`.
        fn theoretical_min_table_bytes<T>(peak_live: usize) -> usize {
            let min_buckets = (peak_live * 8).div_ceil(7).next_power_of_two().max(4);
            min_buckets * std::mem::size_of::<T>() + min_buckets
        }

        const N_INSERTED: usize = 40; // ceil(320/7) = 46 -> at least 64 physical buckets
        let min_entries_bytes =
            theoretical_min_table_bytes::<(ExactBoardKey, BoundEntry)>(N_INSERTED);

        let mb = Arc::new(shortest_tt::SharedMemBudget::new(0, 64 * 1024 * 1024));
        let mut bounds = SharedBounds::new(Color::Black, false);
        bounds.mem_budget = Some(Arc::clone(&mb));

        let mut keys = Vec::with_capacity(N_INSERTED);
        for i in 0..N_INSERTED {
            let p = i % 10;
            let g = (i / 10) + 1;
            let p_str = match p {
                0 => String::new(),
                1 => "P".to_string(),
                n => format!("{n}P"),
            };
            let g_str = if g == 1 {
                "G".to_string()
            } else {
                format!("{g}G")
            };
            let sfen = format!("4k4/9/4P4/9/9/9/9/9/9 b {p_str}{g_str} 1");
            let b = Board::from_sfen(&sfen).unwrap();
            keys.push(ExactBoardKey::from_board(&b));
            bounds.record_disproof(&b, MateLen::from_plies(3));
        }

        let used_before_remove = mb.used_bytes.load(std::sync::atomic::Ordering::Acquire);
        assert!(
            used_before_remove >= min_entries_bytes,
            "used_bytes ({}) must cover theoretical 64-bucket minimum ({})",
            used_before_remove,
            min_entries_bytes
        );

        // Delete 39 of 40 entries leaving tombstones: HWM reservation must NOT drop.
        for k in keys.iter().take(N_INSERTED - 1) {
            bounds.entries.remove(k);
        }
        bounds.sync_reserved_down();
        let used_after_remove = mb.used_bytes.load(std::sync::atomic::Ordering::Acquire);
        assert_eq!(
            used_after_remove, used_before_remove,
            "tombstone-laden SharedBounds::entries must retain HWM reservation after remove()"
        );
        assert!(used_after_remove >= min_entries_bytes);

        // Also verify HashMemTracker directly on a tombstone-laden HashSet<ExactBoardKey>
        // (same insert/remove pattern as `extract_rec`'s `on_stack`).
        let mut set: std::collections::HashSet<ExactBoardKey> = std::collections::HashSet::new();
        let mut tracker = crate::proof::HashMemTracker::new();
        for &k in &keys {
            set.insert(k);
            tracker.observe::<ExactBoardKey>(set.capacity());
        }
        let min_set_bytes = theoretical_min_table_bytes::<ExactBoardKey>(N_INSERTED);
        let hwm_before = tracker.bytes();
        assert!(hwm_before >= min_set_bytes);
        for k in keys.iter().take(N_INSERTED - 1) {
            set.remove(k);
        }
        // Even if `observe` is called again after tombstones shrink `capacity()`, HWM stays monotonic.
        tracker.observe::<ExactBoardKey>(set.capacity());
        assert_eq!(tracker.bytes(), hwm_before);
        assert!(tracker.bytes() >= min_set_bytes);

        drop(bounds);
        assert_eq!(mb.used_bytes.load(std::sync::atomic::Ordering::Acquire), 0);
    }

    #[test]
    fn shared_bounds_rollback_shrinks_and_resets_within_budget() {
        const BASELINE: usize = 4096;
        // 1. Empty-table rollback resets to baseline.
        {
            let mb = Arc::new(shortest_tt::SharedMemBudget::new(
                BASELINE,
                64 * 1024 * 1024,
            ));
            let mut bounds = SharedBounds::new(Color::Black, false);
            bounds.mem_budget = Some(Arc::clone(&mb));
            let b = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
            INJECT_RECONCILE_FAIL.with(|f| f.set(true));
            bounds.record_disproof(&b, MateLen::from_plies(3));
            assert_eq!(bounds.rollback_count, 1);
            assert!(bounds.entries.is_empty());
            assert_eq!(bounds.entries.capacity(), 0);
            assert_eq!(bounds.entries_tracker.bytes(), 0);
            assert_eq!(
                mb.used_bytes.load(std::sync::atomic::Ordering::Acquire),
                BASELINE
            );
        }

        // 2. Non-empty growth rollback shrinks back to pre-insert physical bucket size.
        let mb = Arc::new(shortest_tt::SharedMemBudget::new(
            BASELINE,
            64 * 1024 * 1024,
        ));
        let mut bounds = SharedBounds::new(Color::Black, false);
        bounds.mem_budget = Some(Arc::clone(&mb));
        let mut boards = Vec::new();
        for i in 1..=8usize {
            let p_str = if i == 1 {
                "P".to_string()
            } else {
                format!("{i}P")
            };
            let b = Board::from_sfen(&format!("4k4/9/4P4/9/9/9/9/9/9 b {p_str}G 1")).unwrap();
            boards.push(b);
        }
        // Insert 3 entries (4 physical buckets, capacity == 3).
        for b in boards.iter().take(3) {
            bounds.record_disproof(b, MateLen::from_plies(3));
        }
        let cap_at_3 = bounds.entries.capacity();
        let hwm_at_3 = bounds.entries_tracker.bytes();
        assert_eq!(
            mb.used_bytes.load(std::sync::atomic::Ordering::Acquire),
            BASELINE + hwm_at_3
        );

        // 2a. 4th insert triggers table growth (4 -> 8 buckets); inject reconcile failure
        // to force rollback + coexistence-reserved shrink_to back to 4 buckets.
        // `reserve_for_rollback_shrink` first releases pre-insert growth headroom down to
        // `BASELINE + hwm_at_8`, then explicitly reserves `hwm_at_3` before `shrink_to`.
        // Removing the shrink-time reservation would leave `last_shrink_pre_reserved` at
        // `BASELINE + hwm_at_8` and fail the equality assertion below.
        INJECT_RECONCILE_FAIL.with(|f| f.set(true));
        bounds.record_disproof(&boards[3], MateLen::from_plies(3));
        assert_eq!(bounds.rollback_count, 1);
        assert_eq!(bounds.shrink_skipped_count, 0);
        assert_eq!(bounds.entries.len(), 3);
        assert_eq!(
            bounds.entries.capacity(),
            cap_at_3,
            "rollback must shrink table capacity back to pre-growth bucket size"
        );
        assert_eq!(bounds.entries_tracker.bytes(), hwm_at_3);
        let shrink_pre_reserved = bounds.last_shrink_pre_reserved;
        assert_eq!(
            mb.used_bytes.load(std::sync::atomic::Ordering::Acquire),
            BASELINE + hwm_at_3
        );

        drop(bounds);
        assert_eq!(
            mb.used_bytes.load(std::sync::atomic::Ordering::Acquire),
            BASELINE
        );

        // 2b. When concurrent budget pressure exhausts headroom before shrink_to,
        // rollback must NOT shrink without a coexistence reservation and must retain
        // the grown 8-bucket HWM accounting within budget.
        let mb_sq = Arc::new(shortest_tt::SharedMemBudget::new(
            BASELINE,
            64 * 1024 * 1024,
        ));
        let mut bounds_sq = SharedBounds::new(Color::Black, false);
        bounds_sq.mem_budget = Some(Arc::clone(&mb_sq));
        for b in boards.iter().take(3) {
            bounds_sq.record_disproof(b, MateLen::from_plies(3));
        }
        INJECT_RECONCILE_FAIL.with(|f| f.set(true));
        INJECT_SHRINK_BUDGET_SQUEEZE.with(|f| f.set(true));
        bounds_sq.record_disproof(&boards[3], MateLen::from_plies(3));
        assert_eq!(bounds_sq.rollback_count, 1);
        assert_eq!(bounds_sq.shrink_skipped_count, 1);
        assert_eq!(bounds_sq.last_shrink_pre_reserved, 0);
        assert_eq!(bounds_sq.entries.len(), 3);
        assert!(
            bounds_sq.entries.capacity() > cap_at_3,
            "rollback must skip shrink_to when coexistence reservation fails"
        );
        let hwm_at_8 = bounds_sq.entries_tracker.bytes();
        assert!(
            hwm_at_8 > hwm_at_3,
            "tracker must retain grown HWM when shrink_to is skipped"
        );
        assert_eq!(
            shrink_pre_reserved,
            BASELINE + hwm_at_8 + hwm_at_3,
            "shrink_to must hold explicit old+new coexistence reservation (BASELINE + hwm_at_8 + hwm_at_3) after pre-insert headroom is released"
        );
        assert_eq!(
            mb_sq.used_bytes.load(std::sync::atomic::Ordering::Acquire),
            BASELINE + hwm_at_8
        );
        assert!(mb_sq.peak_bytes() <= 64 * 1024 * 1024);

        drop(bounds_sq);
        assert_eq!(
            mb_sq.used_bytes.load(std::sync::atomic::Ordering::Acquire),
            BASELINE
        );
    }

    #[test]
    fn clone_for_worker_panic_releases_mem_budget() {
        const BASELINE: usize = 8192;
        let mb = Arc::new(shortest_tt::SharedMemBudget::new(
            BASELINE,
            64 * 1024 * 1024,
        ));
        let mut bounds = SharedBounds::new(Color::Black, false);
        let b = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
        let dag = Arc::new(crate::proof::ProofDag::new());
        bounds.record_proven(
            ExactBoardKey::from_board(&b),
            MateLen::from_plies(1),
            Some((dag, crate::proof::ProofId(0), None)),
        );

        INJECT_CLONE_WORKER_PANIC.with(|f| f.set(true));
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bounds.clone_for_worker(true, Some(Arc::clone(&mb)))
        }));
        assert!(res.is_err(), "injected panic should unwind");
        assert_eq!(
            mb.used_bytes.load(std::sync::atomic::Ordering::Acquire),
            BASELINE,
            "BudgetReservationGuard must release reservation exactly once on panic unwind"
        );
    }

    #[test]
    fn minimize_strict_mate_rejects_out_of_material_boards() {
        let valid_board =
            Board::from_sfen("3lkl3/9/4P4/9/9/9/9/9/9 b G 1").expect("valid 1-ply mate sfen");
        let mut baseline_ctl = Control::unlimited();
        let baseline = minimize_strict_mate_controlled(
            &valid_board,
            Color::Black,
            3,
            None,
            MinimizationPolicy::ProofDagGuided,
            &mut baseline_ctl,
        );
        assert!(
            matches!(
                baseline,
                ShortestOutcome::ExactMinimal {
                    strict_plies: 1,
                    ..
                }
            ),
            "valid 1-ply mate baseline must still return ExactMinimal(1), got {baseline:?}"
        );

        let mut mutated_hand = valid_board.clone();
        mutated_hand.hand_black[0] = 19;

        let mut mutated_sq = valid_board.clone();
        mutated_sq.squares[27] = Some(Piece {
            kind: crate::piece::PieceKind::King,
            color: Color::White,
        });

        let invalid_cases = [
            (
                "from_sfen_unchecked: 19 pawns",
                Board::from_sfen_unchecked("3lkl3/9/4P4/9/9/9/9/9/9 b G18P 1")
                    .expect("parse 19-pawn sfen"),
            ),
            (
                "from_sfen_unchecked: 3 rooks",
                Board::from_sfen_unchecked("3lkl3/9/4P4/R8/9/9/9/9/9 b G2R 1")
                    .expect("parse 3-rook sfen"),
            ),
            (
                "from_sfen_unchecked: 2 white kings",
                Board::from_sfen_unchecked("3lkl3/9/4P4/k8/9/9/9/9/9 b G 1")
                    .expect("parse 2-white-king sfen"),
            ),
            ("pub field mutation: hand_black[0] = 19", mutated_hand),
            ("pub field mutation: extra white king on board", mutated_sq),
        ];

        let configs = [
            (1usize, MinimizationPolicy::ProofDagGuided),
            (3usize, MinimizationPolicy::KhBoundedDfpn),
        ];

        for (label, invalid_board) in &invalid_cases {
            assert!(
                crate::board::validate_material(invalid_board).is_err(),
                "{label}: test fixture must violate validate_material"
            );
            for &(ub, policy) in &configs {
                let mut ctl = Control::unlimited();
                let out_ctrl = minimize_strict_mate_controlled(
                    invalid_board,
                    Color::Black,
                    ub,
                    None,
                    policy,
                    &mut ctl,
                );
                match out_ctrl {
                    ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason,
                        stats,
                    } => {
                        assert_eq!(best_plies, ub, "{label} (controlled, ub={ub})");
                        assert!(best_pv.is_none(), "{label} (controlled, ub={ub})");
                        assert!(best_proof.is_none(), "{label} (controlled, ub={ub})");
                        assert!(stop_reason.is_none(), "{label} (controlled, ub={ub})");
                        assert_eq!(stats.iterations, 0, "{label} (controlled, ub={ub})");
                        assert_eq!(stats.bounded_visits, 0, "{label} (controlled, ub={ub})");
                    }
                    other => {
                        panic!("{label} (controlled, ub={ub}): expected Incomplete, got {other:?}")
                    }
                }

                let mut bounds = SharedBounds::new(Color::Black, true);
                let mut ctl = Control::unlimited();
                let out_bounds = minimize_strict_mate_with_bounds(
                    invalid_board,
                    Color::Black,
                    ub,
                    None,
                    &mut bounds,
                    policy,
                    &mut ctl,
                );
                match out_bounds {
                    ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason,
                        stats,
                    } => {
                        assert_eq!(best_plies, ub, "{label} (with_bounds, ub={ub})");
                        assert!(best_pv.is_none(), "{label} (with_bounds, ub={ub})");
                        assert!(best_proof.is_none(), "{label} (with_bounds, ub={ub})");
                        assert!(stop_reason.is_none(), "{label} (with_bounds, ub={ub})");
                        assert_eq!(stats.iterations, 0, "{label} (with_bounds, ub={ub})");
                        assert_eq!(stats.bounded_visits, 0, "{label} (with_bounds, ub={ub})");
                    }
                    other => {
                        panic!("{label} (with_bounds, ub={ub}): expected Incomplete, got {other:?}")
                    }
                }
            }
        }
    }
}
