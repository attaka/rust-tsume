use super::*;
#[cfg(test)]
use crate::movegen::evasion_needed_hand;
use crate::movegen::{evasion_needed_hand_mut, KingEscapeInfo};

use crate::dfpn::order_checking_moves;
use crate::movegen::{any_evasion, can_drop_check_of_kind, can_drop_interposition_of_kind};
use crate::piece::HandKind;
use crate::proof::{hands_within_standard_bounds, BoardCoreKey, StrictHandEnvelope};
use crate::tt_dfpn::{
    adjust_atk_hand_back_or, adjust_def_hand_back_and, adjust_packed_hand_forward,
    env_flag_default_on, hand_geq, pack_hand, pack_move, proof_def_cap_at_mated,
    static_eval_and_post, static_eval_or_post, unpack_hand, unpack_move, MAX_HAND,
};

// ---------------------------------------------------------------------------
// Port compatibility shims.
//
// This module is a port of the Stage 6 `shortest_tt.rs`. Stage 6's movegen
// exposed a stack-buffer `MoveList` plus `*_into` generators; main's movegen
// returns `Vec<Move>` instead. The shim below reproduces the exact Stage 6
// call surface on top of main's generators so the ported search logic is
// unchanged. Semantics are identical (same move sets, same order: main's
// `checking_moves` / `evasion_moves` are the generators Stage 6 wrapped).
// ---------------------------------------------------------------------------

/// Minimal `Vec`-backed stand-in for Stage 6's `MoveList`.
pub(crate) struct MoveList {
    v: Vec<Move>,
}

impl Default for MoveList {
    fn default() -> Self {
        Self::new()
    }
}

impl MoveList {
    pub(crate) fn new() -> Self {
        Self { v: Vec::new() }
    }

    pub(crate) fn as_slice(&self) -> &[Move] {
        &self.v
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [Move] {
        &mut self.v
    }

    pub(crate) fn len(&self) -> usize {
        self.v.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.v.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.v.clear();
    }

    pub(crate) fn push(&mut self, mv: Move) {
        self.v.push(mv);
    }
}

fn checking_moves_into(board: &Board, out: &mut MoveList) {
    crate::movegen::checking_moves_into(board, &mut out.v);
}

fn evasion_moves_into(board: &Board, real: &mut MoveList, inter: &mut MoveList) {
    crate::movegen::evasion_moves_into(board, &mut real.v, &mut inter.v);
}

// ---------------------------------------------------------------------------
// Stage 6 `shortest.rs` helpers: shared production implementations.
//
// These helpers originally lived in Stage 6's `shortest.rs`; on main the
// identical functions already exist (they serve the proof-phase TtDfpn),
// so the port calls them directly instead of duplicating logic:
// - hand-bound back-adjustment, mated-node defender cap, and the O(1)
//   static df-pn+ evaluators: `crate::tt_dfpn`.
// - drop-check / drop-interposition predicates: `crate::movegen`
//   (already `pub(crate)`).
// - delayed interpositions: `crate::dfpn::build_delayed_evasions`
//   (representative-deduplicated interpositions; duplicates start
//   deferred and wake only when the awake children cannot decide the
//   node), adapted to the MoveList surface below.
// ---------------------------------------------------------------------------

/// MoveList adapter over `crate::dfpn::build_delayed_evasions`: fills
/// `moves_out` with all evasions (awake prefix first, deferred tail last)
/// and `deferred_out` with the deferred tail; returns the number of
/// initially-awake moves.
fn build_delayed_evasions_into(
    board: &Board,
    real: &MoveList,
    inter: &mut MoveList,
    moves_out: &mut MoveList,
    deferred_out: &mut MoveList,
) -> usize {
    let (combined, awake) = crate::dfpn::build_delayed_evasions(
        board,
        real.as_slice().to_vec(),
        inter.as_slice().to_vec(),
    );
    moves_out.clear();
    moves_out.v.extend_from_slice(&combined);
    deferred_out.clear();
    deferred_out.v.extend_from_slice(&combined[awake..]);
    awake
}

const B_CLUSTER_WAYS: usize = 8;
const BMETA_VALID: u32 = 1;
const BMETA_IS_OR: u32 = 1 << 1;
const BMETA_GEN_SHIFT: u32 = 2;
const BMETA_GEN_MASK: u32 = 0xFF << BMETA_GEN_SHIFT;
/// H-S2/S2-A: marks a slot as a per-board aggregate of undecided
/// estimates (see the S2-A section below). Never set unless the
/// aggregation is enabled for the table.
const BMETA_AGG: u32 = 1 << 10;
const BMETA_DIST_SHIFT: u32 = 11;
const BMETA_DIST_MAX: u16 = 0x7FF;

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct BTtSlot {
    key_hi: u64,
    hand_atk: u32,
    hand_def: u32,
    pn: u32,
    dn: u32,
    amount: u32,
    disproven_len: u16,
    proven_len: u16,
    est_rem: u16,
    best_mv: u16,
    meta: u32,
}

impl BTtSlot {
    #[inline(always)]
    fn valid(self) -> bool {
        (self.meta & BMETA_VALID) != 0
    }

    #[inline(always)]
    fn is_or(self) -> bool {
        (self.meta & BMETA_IS_OR) != 0
    }

    #[inline(always)]
    fn is_agg(self) -> bool {
        (self.meta & BMETA_AGG) != 0
    }

    #[inline(always)]
    fn generation(self) -> u8 {
        ((self.meta & BMETA_GEN_MASK) >> BMETA_GEN_SHIFT) as u8
    }

    #[inline(always)]
    fn best_mv(self) -> Option<Move> {
        unpack_move(self.best_mv)
    }

    #[inline(always)]
    fn min_dist(self) -> u16 {
        ((self.meta >> BMETA_DIST_SHIFT) & u32::from(BMETA_DIST_MAX)) as u16
    }

    #[inline(always)]
    fn is_terminal(self) -> bool {
        (self.proven_len >= MateLen::ZERO.0 && MateLen(self.proven_len) <= MateLen::UNBOUNDED)
            || MateLen(self.disproven_len) > MateLen::MINUS_1
    }

    #[inline(always)]
    fn pack_meta_dist(is_or: bool, generation: u8, min_dist: u16) -> u32 {
        BMETA_VALID
            | (u32::from(is_or) << 1)
            | (u32::from(generation) << BMETA_GEN_SHIFT)
            | (u32::from(min_dist.min(BMETA_DIST_MAX)) << BMETA_DIST_SHIFT)
    }
}

#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct BCluster {
    tags: [u64; B_CLUSTER_WAYS],
    slots: [BTtSlot; B_CLUSTER_WAYS],
}

impl Default for BCluster {
    fn default() -> Self {
        Self {
            tags: [0u64; B_CLUSTER_WAYS],
            slots: [BTtSlot::default(); B_CLUSTER_WAYS],
        }
    }
}

// ---------------------------------------------------------------------------
// H-S2 / S2-A: per-board aggregation of undecided estimates
// (design and verification record: docs/research/s2a_aggregation.md).
//
// Inert unless `RT_TT_S2A=1` is set in the environment: with the flag
// unset, `store`/`lookup_keys` run exactly the pre-change code paths.
// When enabled, undecided stores (pn > 0, dn > 0, no terminal bound)
// for the same board and the same `est_rem` are folded into a single
// aggregate slot instead of occupying one slot per hand signature.
// Terminal entries are never aggregated and never merged into an
// aggregate slot. The synthesized value is an explicitly documented
// heuristic: undecided estimates have no monotonicity in the hands, so
// no dominance-style justification applies; the design rests on the
// R-G census showing every read of an undecided entry is guidance
// only (initial child estimates and move ordering), never pruning or
// a definite judgment. `RT_TT_S2A_OP` selects the synthesis operator;
// the default is `max`, the operator that passed the z144 experiment
// and the 50-problem regression (the optimistic `min` operator
// thrashed and regressed the certified bound there).
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum S2aOp {
    /// pn = min, dn = min (optimistic).
    Min,
    /// pn = max, dn = max (pessimistic).
    Max,
    /// Take the incoming estimate (extends the current
    /// latest-wins merge to the board level; order-dependent).
    Latest,
}

fn s2a_config() -> Option<S2aOp> {
    use std::sync::OnceLock;
    static CFG: OnceLock<Option<S2aOp>> = OnceLock::new();
    *CFG.get_or_init(|| {
        if std::env::var("RT_TT_S2A")
            .map(|v| v == "1")
            .unwrap_or(false)
        {
            match std::env::var("RT_TT_S2A_OP").ok().as_deref() {
                Some("min") => Some(S2aOp::Min),
                Some("latest") => Some(S2aOp::Latest),
                _ => Some(S2aOp::Max),
            }
        } else {
            None
        }
    })
}

/// Fold one undecided contributor into an aggregate (or to-be
/// aggregate) slot in place. Both the slot and the incoming values
/// are undecided estimates (pn, dn > 0); every operator preserves
/// pn, dn > 0. The representative contributor (whose hands and
/// best_mv the slot carries) is the one with the larger amount,
/// with ties going to the lexicographically larger hand pair, so
/// Min/Max folds are independent of arrival order; Latest always
/// takes the incoming contributor. `amount` keeps the maximum, so
/// aggregates are not over-protected in victim selection.
#[allow(clippy::too_many_arguments)]
fn s2a_fold_into(
    slot: &mut BTtSlot,
    op: S2aOp,
    pn: u32,
    dn: u32,
    amount: u32,
    hand_atk: u32,
    hand_def: u32,
    best_mv_packed: u16,
) {
    let (new_pn, new_dn) = match op {
        S2aOp::Min => (slot.pn.min(pn), slot.dn.min(dn)),
        S2aOp::Max => (slot.pn.max(pn), slot.dn.max(dn)),
        S2aOp::Latest => (pn, dn),
    };
    let take_incoming = match op {
        S2aOp::Latest => true,
        _ => {
            amount > slot.amount
                || (amount == slot.amount && (hand_atk, hand_def) > (slot.hand_atk, slot.hand_def))
        }
    };
    if take_incoming {
        slot.hand_atk = hand_atk;
        slot.hand_def = hand_def;
        if best_mv_packed != 0 {
            slot.best_mv = best_mv_packed;
        }
    } else if slot.best_mv == 0 {
        slot.best_mv = best_mv_packed;
    }
    slot.pn = new_pn;
    slot.dn = new_dn;
    if amount > slot.amount {
        slot.amount = amount;
    }
}

enum BLookupHit {
    Proven {
        plen: MateLen,
        atk_need: u32,
        def_cap: u32,
        best_mv: Option<Move>,
    },
    Disproven {
        dlen: MateLen,
        atk_cap: u32,
        def_need: u32,
        best_mv: Option<Move>,
    },
    Exact {
        pn: u32,
        dn: u32,
        best_mv: Option<Move>,
        min_dist: u16,
    },
    Hint {
        best_mv: Option<Move>,
    },
    Miss,
}

/// Upper bound on the cluster count honored by [`BoundedTt::with_clusters`].
/// `RT_MIN_TT_CLUSTERS` is a power-of-two cluster count for capacity
/// experiments; requests above this bound (≈1.5 GiB of clusters) are clamped
/// to it on every path — the constructor argument via
/// [`clamp_cluster_count`] and the env knob via
/// `shortest::resolve_min_tt_clusters` — so an oversized value cannot
/// overflow the `Vec` byte size and panic with "capacity overflow"
/// (regression: `RT_MIN_TT_CLUSTERS=2^63`).
pub(super) const MAX_TT_CLUSTERS: usize = 1 << 22;

/// Clamp a requested cluster count to a safe power of two in
/// `[64, MAX_TT_CLUSTERS]`. Kept separate from the allocation so the bound is
/// unit-testable without allocating gigabytes.
pub(super) fn clamp_cluster_count(requested: usize) -> usize {
    requested.min(MAX_TT_CLUSTERS).next_power_of_two().max(64)
}

/// Initial cluster count for adaptive `BoundedTt` growth (2,048 clusters ×
/// 384 B = 768 KiB, 16,384 slots). Tables start small so trivial/mid-length
/// problems do not allocate ~96 MiB upfront, and double in place at 50% load
/// up to `max_clusters`.
const INITIAL_TT_CLUSTERS: usize = 1 << 11;

pub(super) struct BoundedTt {
    clusters: Vec<BCluster>,
    mask: usize,
    max_clusters: usize,
    generation: u8,
    stored_entries: usize,
    use_small_tree_gc: bool,
    gc_next_trigger: usize,
    gc_count: u64,
    /// H-S2/S2-A: aggregation operator for this table (`None` =
    /// aggregation disabled, the default). Fixed at construction.
    s2a_op: Option<S2aOp>,
    /// H-S2/S2-A counters (stay 0 while aggregation is disabled).
    /// `agg_hits` is a `Cell` because `lookup_keys` takes `&self`.
    agg_hits: std::cell::Cell<u64>,
    agg_folds: u64,
    agg_converts: u64,
}

impl BoundedTt {
    pub(super) fn with_clusters(num_clusters: usize) -> Self {
        Self::with_clusters_op(num_clusters, s2a_config())
    }

    fn with_clusters_op(num_clusters: usize, s2a_op: Option<S2aOp>) -> Self {
        let max_n = clamp_cluster_count(num_clusters);
        assert!(
            max_n >= 1 && max_n.is_power_of_two(),
            "max_clusters must be a power of two"
        );
        let init_n = max_n.min(INITIAL_TT_CLUSTERS);
        Self {
            clusters: vec![BCluster::default(); init_n],
            mask: init_n - 1,
            max_clusters: max_n,
            generation: 0,
            stored_entries: 0,
            use_small_tree_gc: env_flag_default_on("RT_SMALL_TREE_GC"),
            gc_next_trigger: (max_n * B_CLUSTER_WAYS * 3) / 4,
            gc_count: 0,
            s2a_op,
            agg_hits: std::cell::Cell::new(0),
            agg_folds: 0,
            agg_converts: 0,
        }
    }

    /// Lossless in-place power-of-two table doubling.
    ///
    /// Every valid entry in `clusters[i]` (`0 <= i < old_n`) stores raw
    /// unshifted `key_lo: u64` in `tags[w]` with `(tag as usize) & (old_n - 1) == i`,
    /// so under `new_mask = (old_n * 2) - 1` it maps to either `i` or `i + old_n`.
    /// Splitting each cluster into `i` and the freshly zeroed `i + old_n` loses
    /// zero entries and degrades gracefully if reservation fails under OOM.
    #[cold]
    fn grow_in_place(&mut self) {
        let old_n = self.clusters.len();
        let Some(new_n) = old_n.checked_mul(2) else {
            self.max_clusters = old_n;
            return;
        };
        if new_n > self.max_clusters {
            return;
        }
        debug_assert!(old_n.is_power_of_two() && new_n.is_power_of_two());
        if self.clusters.try_reserve_exact(old_n).is_err() {
            self.max_clusters = old_n;
            self.gc_next_trigger = (old_n * B_CLUSTER_WAYS * 3) / 4;
            return;
        }
        self.clusters.resize(new_n, BCluster::default());
        self.mask = new_n - 1;
        for i in 0..old_n {
            let old = self.clusters[i];
            let mut lo = BCluster::default();
            let mut hi = BCluster::default();
            let mut lo_len = 0usize;
            let mut hi_len = 0usize;
            for w in 0..B_CLUSTER_WAYS {
                let slot = old.slots[w];
                if !slot.valid() {
                    continue;
                }
                let tag = old.tags[w];
                if ((tag as usize) & old_n) == 0 {
                    lo.tags[lo_len] = tag;
                    lo.slots[lo_len] = slot;
                    lo_len += 1;
                } else {
                    hi.tags[hi_len] = tag;
                    hi.slots[hi_len] = slot;
                    hi_len += 1;
                }
            }
            self.clusters[i] = lo;
            self.clusters[i + old_n] = hi;
        }
        self.gc_next_trigger = (new_n * B_CLUSTER_WAYS * 3) / 4;
    }

    /// Small-Tree GC for `BoundedTt`: runs only after the table has reached
    /// `max_clusters` and occupancy hits `gc_next_trigger`. Sweeps strictly
    /// non-terminal entries (`!e.is_terminal() && e.amount <= level`), NEVER
    /// deleting proven/disproven bounds so soundness and shortest-mate bounds
    /// are 100% preserved.
    #[cold]
    fn gc_small_trees(&mut self) {
        let cap = self.clusters.len() * B_CLUSTER_WAYS;
        if cap == 0 {
            return;
        }
        let target_free = (cap / 4).max(1);
        let mut freed = 0usize;
        let mut level = 1u32;
        while freed < target_free && level <= 64 {
            for cluster in &mut self.clusters {
                for w in 0..B_CLUSTER_WAYS {
                    let e = cluster.slots[w];
                    if e.valid() && !e.is_terminal() && e.amount <= level {
                        cluster.tags[w] = 0;
                        cluster.slots[w] = BTtSlot::default();
                        self.stored_entries = self.stored_entries.saturating_sub(1);
                        freed += 1;
                    }
                }
            }
            level <<= 1;
        }
        self.gc_count += 1;
        let min_step = (cap / 8).max(1);
        if freed >= (cap / 16).max(1) {
            self.gc_next_trigger = self
                .stored_entries
                .saturating_add(cap / 4)
                .clamp((cap * 3) / 4, (cap * 7) / 8)
                .max(self.stored_entries.saturating_add(min_step))
                .min(cap.saturating_add(1));
        } else {
            self.gc_next_trigger = self
                .stored_entries
                .saturating_add(min_step)
                .min(cap.saturating_add(1));
        }
    }

    #[inline]
    pub(super) fn stored_entries(&self) -> usize {
        self.stored_entries
    }

    /// Advance the replacement generation between 2-ply shortening iterations
    /// so undecided entries from earlier `rem` values age out naturally while
    /// all terminal (`proven_len` / `disproven_len`) bounds and `best_mv` hints
    /// remain reusable across iterations without reallocating the table.
    #[inline]
    pub(super) fn next_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Seed one newly indexed proof-DAG node into the persistent table.
    #[inline]
    pub(super) fn seed_proof_entry(
        &mut self,
        attacker: Color,
        use_dom: bool,
        k: &ExactBoardKey,
        exact_plies: usize,
        attack_move: Option<Move>,
    ) {
        let plen = MateLen::from_plies(exact_plies);
        if plen.is_unbounded() {
            return;
        }
        let (bh1, bh2) = k.board_hashes();
        let (atk, def) = if attacker == Color::Black {
            (k.hand_black(), k.hand_white())
        } else {
            (k.hand_white(), k.hand_black())
        };
        self.store(
            bh1,
            bh2,
            k.turn() == attacker,
            pack_hand(atk),
            pack_hand(def),
            0,
            INF,
            MateLen::MINUS_1,
            plen,
            MateLen::UNBOUNDED_PLUS_1,
            1,
            attack_move,
            use_dom,
        );
    }

    /// Whether S2-A aggregation is active for this table. Kept as
    /// part of the table's inspection surface for tests and future
    /// diagnostics.
    #[inline]
    #[allow(dead_code)]
    pub(super) fn s2a_enabled(&self) -> bool {
        self.s2a_op.is_some()
    }

    /// (aggregate lookup hits, folds into an aggregate, conversions
    /// of an exact entry into an aggregate) for this table.
    #[inline]
    #[allow(dead_code)]
    pub(super) fn agg_stats(&self) -> (u64, u64, u64) {
        (self.agg_hits.get(), self.agg_folds, self.agg_converts)
    }

    #[inline]
    fn cluster_idx(&self, key_lo: u64) -> usize {
        (key_lo as usize) & self.mask
    }

    #[inline(always)]
    fn prefetch(&self, key_lo: u64) {
        let idx = self.cluster_idx(key_lo);
        let ptr = (&self.clusters[idx] as *const BCluster).cast::<u8>();
        #[cfg(target_arch = "aarch64")]
        unsafe {
            std::arch::asm!(
                "prfm pldl1keep, [{p}]",
                p = in(reg) ptr,
                options(nostack, readonly, preserves_flags),
            );
        }
        #[cfg(not(target_arch = "aarch64"))]
        let _ = ptr;
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn lookup_keys(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        rem: MateLen,
        use_dominance: bool,
    ) -> BLookupHit {
        let cluster = &self.clusters[self.cluster_idx(key_lo)];
        let mut exact_slot: Option<BTtSlot> = None;
        let mut agg_slot: Option<BTtSlot> = None;
        let mut agg_rem_slot: Option<BTtSlot> = None;
        for i in 0..B_CLUSTER_WAYS {
            if cluster.tags[i] != key_lo {
                continue;
            }
            let e = cluster.slots[i];
            if !e.valid() || e.key_hi != key_hi || e.is_or() != is_or {
                continue;
            }
            if e.is_agg() {
                // H-S2/S2-A: an aggregate never satisfies the terminal
                // checks (it carries no terminal bound) and is never
                // the exact slot; it is consulted only as the
                // post-scan fallback below. Aggregates are keyed by
                // `est_rem`, and several (one per `est_rem`) may
                // coexist in a cluster, so the first one and the
                // first one matching this `rem` are tracked apart.
                if agg_slot.is_none() {
                    agg_slot = Some(e);
                }
                if agg_rem_slot.is_none() && e.est_rem == rem.0 {
                    agg_rem_slot = Some(e);
                }
                continue;
            }
            let plen = MateLen(e.proven_len);
            let dlen = MateLen(e.disproven_len);
            if plen >= MateLen::ZERO
                && plen <= rem
                && ((e.hand_atk == cur_atk && e.hand_def == cur_def)
                    || (use_dominance
                        && hand_geq(cur_atk, e.hand_atk)
                        && hand_geq(e.hand_def, cur_def)))
            {
                return BLookupHit::Proven {
                    plen,
                    atk_need: e.hand_atk,
                    def_cap: e.hand_def,
                    best_mv: e.best_mv(),
                };
            }
            if dlen >= rem
                && ((e.hand_atk == cur_atk && e.hand_def == cur_def)
                    || (use_dominance
                        && hand_geq(e.hand_atk, cur_atk)
                        && hand_geq(cur_def, e.hand_def)))
            {
                return BLookupHit::Disproven {
                    dlen,
                    atk_cap: e.hand_atk,
                    def_need: e.hand_def,
                    best_mv: e.best_mv(),
                };
            }
            if e.hand_atk == cur_atk && e.hand_def == cur_def {
                exact_slot = Some(e);
                if !use_dominance {
                    // With aggregation enabled, keep scanning while
                    // no `est_rem`-matching aggregate has been seen:
                    // one may sit behind this slot, and the fallback
                    // below must not miss it. (No other slot can
                    // match this identity, so continuing is safe.)
                    if self.s2a_op.is_none() || agg_rem_slot.is_some() {
                        break;
                    }
                }
            }
        }

        if let Some(e) = exact_slot {
            if e.est_rem == rem.0 && e.pn > 0 && e.dn > 0 {
                return BLookupHit::Exact {
                    pn: e.pn,
                    dn: e.dn,
                    best_mv: e.best_mv(),
                    min_dist: e.min_dist(),
                };
            }
        }
        // H-S2/S2-A fallback: only after the exact entry failed to
        // produce an Exact hit, and only with a matching `est_rem`.
        if let Some(e) = agg_rem_slot {
            if e.pn > 0 && e.dn > 0 {
                self.agg_hits.set(self.agg_hits.get() + 1);
                return BLookupHit::Exact {
                    pn: e.pn,
                    dn: e.dn,
                    best_mv: e.best_mv(),
                    min_dist: e.min_dist(),
                };
            }
        }
        if let Some(e) = exact_slot {
            if e.best_mv != 0 {
                return BLookupHit::Hint {
                    best_mv: e.best_mv(),
                };
            }
        }
        if let Some(e) = agg_rem_slot.or(agg_slot) {
            if e.best_mv != 0 {
                return BLookupHit::Hint {
                    best_mv: e.best_mv(),
                };
            }
        }
        BLookupHit::Miss
    }

    /// Record a non-terminal move-ordering hint without altering any terminal
    /// bound or undecided estimate. Used to preserve refutation move hints
    /// across history-dependent (`c.hd`) AND disproofs for certificate
    /// extraction; never influences soundness.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn store_move_hint(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        mv: Move,
    ) {
        let idx = self.cluster_idx(key_lo);
        let gen = self.generation;
        let cluster = &mut self.clusters[idx];
        let mut empty_slot: Option<usize> = None;
        for i in 0..B_CLUSTER_WAYS {
            let e = &mut cluster.slots[i];
            if !e.valid() {
                if empty_slot.is_none() {
                    empty_slot = Some(i);
                }
                continue;
            }
            if cluster.tags[i] == key_lo
                && e.key_hi == key_hi
                && e.is_or() == is_or
                && !e.is_agg()
                && e.hand_atk == hand_atk
                && e.hand_def == hand_def
            {
                if e.best_mv == 0 {
                    e.best_mv = pack_move(Some(mv));
                }
                return;
            }
        }
        if let Some(target) = empty_slot {
            self.stored_entries += 1;
            cluster.tags[target] = key_lo;
            cluster.slots[target] = BTtSlot {
                key_hi,
                hand_atk,
                hand_def,
                pn: 1,
                dn: 1,
                amount: 1,
                disproven_len: MateLen::MINUS_1.0,
                proven_len: MateLen::UNBOUNDED_PLUS_1.0,
                est_rem: MateLen::MINUS_1.0,
                best_mv: pack_move(Some(mv)),
                meta: BTtSlot::pack_meta_dist(is_or, gen, BMETA_DIST_MAX),
            };
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn store(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        pn: u32,
        dn: u32,
        disproven_len: MateLen,
        proven_len: MateLen,
        est_rem: MateLen,
        amount: u32,
        best_mv: Option<Move>,
        use_dominance: bool,
    ) {
        self.store_with_dist(
            key_lo,
            key_hi,
            is_or,
            hand_atk,
            hand_def,
            pn,
            dn,
            disproven_len,
            proven_len,
            est_rem,
            amount,
            BMETA_DIST_MAX,
            best_mv,
            use_dominance,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn store_with_dist(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        pn: u32,
        dn: u32,
        disproven_len: MateLen,
        proven_len: MateLen,
        est_rem: MateLen,
        amount: u32,
        min_dist: u16,
        best_mv: Option<Move>,
        use_dominance: bool,
    ) {
        if self.clusters.len() < self.max_clusters
            && self.stored_entries.saturating_mul(4) >= self.clusters.len() * B_CLUSTER_WAYS
        {
            self.grow_in_place();
        } else if self.use_small_tree_gc
            && self.clusters.len() >= self.max_clusters
            && self.stored_entries >= self.gc_next_trigger
        {
            self.gc_small_trees();
        }
        let idx = self.cluster_idx(key_lo);
        let gen = self.generation;
        let cluster = &mut self.clusters[idx];
        let mut empty_slot: Option<usize> = None;
        let mut worst_slot: usize = 0;
        let mut worst_prio: u64 = u64::MAX;
        // H-S2/S2-A: an incoming store is aggregation-eligible only
        // in the exact shape of the threshold-cutoff store (strictly
        // undecided: positive estimates and no terminal bound).
        let s2a_undecided = self.s2a_op.is_some()
            && pn > 0
            && dn > 0
            && proven_len == MateLen::UNBOUNDED_PLUS_1
            && disproven_len == MateLen::MINUS_1;
        let mut agg_slot: Option<usize> = None;
        let mut conv_slot: Option<usize> = None;

        for i in 0..B_CLUSTER_WAYS {
            let e = &mut cluster.slots[i];
            if !e.valid() {
                if empty_slot.is_none() {
                    empty_slot = Some(i);
                }
                continue;
            }
            if cluster.tags[i] == key_lo && e.key_hi == key_hi && e.is_or() == is_or {
                if e.is_agg() {
                    // H-S2/S2-A: an aggregate slot never merges with
                    // an incoming store in place (in particular a
                    // terminal store must not write its bound into
                    // it). An eligible undecided store with the same
                    // `est_rem` folds into it after the scan; the
                    // slot otherwise stays a plain victim candidate.
                    if s2a_undecided && agg_slot.is_none() && e.est_rem == est_rem.0 {
                        agg_slot = Some(i);
                    }
                } else if e.hand_atk == hand_atk && e.hand_def == hand_def {
                    let cur_dlen = MateLen(e.disproven_len);
                    let cur_plen = if e.proven_len >= MateLen::ZERO.0 {
                        MateLen(e.proven_len)
                    } else {
                        MateLen::UNBOUNDED_PLUS_1
                    };
                    let new_dlen = cur_dlen.max(disproven_len);
                    let new_plen = cur_plen.min(proven_len);
                    if new_dlen >= new_plen {
                        return;
                    }
                    e.disproven_len = new_dlen.0;
                    e.proven_len = new_plen.0;
                    if new_plen <= est_rem {
                        e.pn = 0;
                        e.dn = INF;
                        e.est_rem = est_rem.0;
                    } else if new_dlen >= est_rem {
                        e.pn = INF;
                        e.dn = 0;
                        e.est_rem = est_rem.0;
                    } else if pn > 0 && dn > 0 {
                        e.pn = pn;
                        e.dn = dn;
                        e.est_rem = est_rem.0;
                    }
                    if best_mv.is_some() {
                        e.best_mv = pack_move(best_mv);
                    }
                    e.amount = if e.generation() == gen {
                        e.amount.max(amount)
                    } else {
                        amount
                    };
                    e.meta = BTtSlot::pack_meta_dist(is_or, gen, e.min_dist().min(min_dist));
                    return;
                }
                if use_dominance {
                    let e_plen = if e.proven_len >= MateLen::ZERO.0 {
                        MateLen(e.proven_len)
                    } else {
                        MateLen::UNBOUNDED_PLUS_1
                    };
                    let e_dlen = MateLen(e.disproven_len);
                    if pn == 0
                        && e_plen <= MateLen::UNBOUNDED
                        && e_plen <= proven_len
                        && hand_geq(hand_atk, e.hand_atk)
                        && hand_geq(e.hand_def, hand_def)
                    {
                        return;
                    }
                    if dn == 0
                        && e_dlen >= MateLen::ZERO
                        && e_dlen >= disproven_len
                        && hand_geq(e.hand_atk, hand_atk)
                        && hand_geq(hand_def, e.hand_def)
                    {
                        return;
                    }
                }
                // H-S2/S2-A: remember the first strictly-undecided
                // non-aggregate slot for this board and `est_rem`
                // (different hands) as the conversion candidate for
                // after the scan.
                if s2a_undecided
                    && conv_slot.is_none()
                    && !e.is_agg()
                    && e.proven_len == MateLen::UNBOUNDED_PLUS_1.0
                    && e.disproven_len == MateLen::MINUS_1.0
                    && e.est_rem == est_rem.0
                {
                    conv_slot = Some(i);
                }
            }
            let has_term = u64::from(
                e.proven_len >= MateLen::ZERO.0 && MateLen(e.proven_len) <= MateLen::UNBOUNDED
                    || MateLen(e.disproven_len) > MateLen::MINUS_1,
            );
            let same_gen = u64::from(e.generation() == gen);
            let prio = (has_term << 40) | (same_gen << 39) | u64::from(e.amount);
            if prio < worst_prio {
                worst_prio = prio;
                worst_slot = i;
            }
        }

        // H-S2/S2-A: fold into the board's aggregate, or convert the
        // remembered exact entry into the aggregate. Neither consumes
        // a new slot nor overwrites an existing entry.
        if s2a_undecided {
            let op = self.s2a_op.expect("s2a_undecided implies enabled");
            if let Some(i) = agg_slot {
                let e = &mut cluster.slots[i];
                s2a_fold_into(
                    e,
                    op,
                    pn,
                    dn,
                    amount,
                    hand_atk,
                    hand_def,
                    pack_move(best_mv),
                );
                e.meta =
                    BTtSlot::pack_meta_dist(is_or, gen, e.min_dist().min(min_dist)) | BMETA_AGG;
                self.agg_folds += 1;
                return;
            }
            if let Some(i) = conv_slot {
                let e = &mut cluster.slots[i];
                s2a_fold_into(
                    e,
                    op,
                    pn,
                    dn,
                    amount,
                    hand_atk,
                    hand_def,
                    pack_move(best_mv),
                );
                e.meta =
                    BTtSlot::pack_meta_dist(is_or, gen, e.min_dist().min(min_dist)) | BMETA_AGG;
                self.agg_converts += 1;
                return;
            }
        }

        let target = if let Some(slot) = empty_slot {
            self.stored_entries += 1;
            slot
        } else {
            worst_slot
        };
        let norm_plen = if proven_len >= MateLen::ZERO {
            proven_len
        } else {
            MateLen::UNBOUNDED_PLUS_1
        };
        cluster.tags[target] = key_lo;
        cluster.slots[target] = BTtSlot {
            key_hi,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount,
            disproven_len: disproven_len.0,
            proven_len: norm_plen.0,
            est_rem: est_rem.0,
            best_mv: pack_move(best_mv),
            meta: BTtSlot::pack_meta_dist(is_or, gen, min_dist),
        };
    }
}

#[derive(Clone, Copy)]
struct BChildState {
    hash: u64,
    board_hash: u64,
    board_hash2: u64,
    mv: Move,
    atk_bits: u32,
    def_bits: u32,
    pn: u32,
    dn: u32,
    bound_atk: u32,
    bound_def: u32,
    proven_len: MateLen,
    disproven_len: MateLen,
    captured: Option<Piece>,
    hd: bool,
    has_bound: bool,
    min_dist: u16,
    reprove_blocked: bool,
}

impl BChildState {
    #[inline(always)]
    fn bound_pair(self) -> Option<([u8; 7], [u8; 7])> {
        if self.has_bound {
            Some((unpack_hand(self.bound_atk), unpack_hand(self.bound_def)))
        } else {
            None
        }
    }
}

pub(super) struct BoundedSearchResult {
    pub(super) pn: u32,
    pub(super) dn: u32,
    pub(super) hd: bool,
    /// Strongest bounded disproof length established at the root
    /// (`UNBOUNDED` when the disproof is path-independent and complete).
    /// Part of the Stage 6 result contract; the minimization loop
    /// currently re-derives this from `SharedBounds` instead.
    #[allow(dead_code)]
    pub(super) disproven_len: MateLen,
    pub(super) stop_reason: Option<StopReason>,
}

struct NodeOut {
    pn: u32,
    dn: u32,
    hd: bool,
    bound: Option<(u32, u32)>,
    proven_len: MateLen,
    disproven_len: MateLen,
}

enum ThreePlyOutcome {
    Proven(Move, usize),
    Disproven([u8; 7], [u8; 7]),
    PathTainted,
    Aborted,
}

/// P3 stage 1 (D3): shtsume-style max+count aggregation for the bounded
/// probe. Default **on** since the default-on adoption (formal
/// regression: verdicts and certified bounds unchanged on all works,
/// minimal-mate reach 44/50 → 48/50 cold and warm, zero misjudgments;
/// records: Issue #25, P3 stage 1 regression reports). Set
/// `RT_MIN_AGG_MAXCOUNT=0` (or `false`) to restore the historical sum
/// aggregation, byte-identical to the pre-change search.
///
/// When enabled, the OR node's `dn` and the AND node's `pn` aggregate
/// over children as `max(live values) + (#live - 1)` instead of the sum
/// (a child is live on the aggregated side while its value there is
/// nonzero), mirroring the `tt_dfpn` port (`RT_AGG_MAXCOUNT`). The
/// aggregate is guidance only: it feeds the node values and the
/// classical slack-transfer child thresholds, and its terminal
/// conditions agree with the sum (OR `dn == 0` iff every child is
/// disproven; AND `pn == 0` iff the defer penalty is 0 and every
/// awakened child is proven). Extracted proofs and bounded disproofs
/// are verified independently of the probe exactly as before, so the
/// flag cannot change verdicts — only how quickly the probe converges.
/// Design and experiment record: Issue #25 (P3 analysis).
fn probe_agg_maxcount() -> bool {
    use std::sync::OnceLock;
    static CFG: OnceLock<bool> = OnceLock::new();
    *CFG.get_or_init(|| {
        std::env::var("RT_MIN_AGG_MAXCOUNT")
            .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
            .unwrap_or(true)
    })
}

/// max+count aggregate over the live (nonzero) values on one side of a
/// node: 0 when no child is live, otherwise `max + (count - 1)`,
/// saturating at `INF` like every other pn/dn computation here.
fn agg_maxcount_value(live_max: u32, live_cnt: u32) -> u32 {
    if live_cnt == 0 {
        0
    } else {
        sat_add(live_max, live_cnt - 1)
    }
}

pub(super) struct BoundedTtDfpn<'a, 'b, 'c> {
    tt: &'a mut BoundedTt,
    pub(super) bounds: &'a mut SharedBounds,
    attacker_color: Color,
    use_dominance: bool,
    use_guidance: bool,
    pub(super) ctl: &'a mut Control<'c>,
    pub(super) visits: u64,
    pub(super) proof_reuse_hits: u64,
    pub(super) disproof_reuse_hits: u64,
    /// P3 stage 1 (D3): shtsume-style max+count aggregation on the sum
    /// side of the probe's node aggregation (mirrors `tt_dfpn`'s
    /// `RT_AGG_MAXCOUNT` port). Default on (see
    /// [`probe_agg_maxcount`]); `RT_MIN_AGG_MAXCOUNT=0` restores the
    /// historical sum aggregation.
    agg_maxcount: bool,
    use_tca: bool,
    seq_or_rem: MateLen,
    or_nodrop_first: bool,
    use_m3_escape_filter: bool,
    use_m3_ply3_atk_widen: bool,
    pub(super) aborted: bool,
    pub(super) stop_reason: Option<StopReason>,
    path: Vec<u64>,
    path_counts: [u16; 256],
    move_arena: Vec<Move>,
    child_arena: Vec<BChildState>,
    scratch_moves: MoveList,
    scratch_real: MoveList,
    scratch_inter: MoveList,
    scratch_deferred: MoveList,
    m3_real: Vec<Move>,
    m3_inter: Vec<Move>,
    m3_ply1: Vec<Move>,
    _marker: std::marker::PhantomData<&'b ()>,
}

impl<'a, 'b, 'c> BoundedTtDfpn<'a, 'b, 'c> {
    pub(super) fn new(
        tt: &'a mut BoundedTt,
        bounds: &'a mut SharedBounds,
        use_guidance: bool,
        ctl: &'a mut Control<'c>,
    ) -> Self {
        let attacker_color = bounds.attacker();
        let use_dominance = bounds.use_dominance();
        Self {
            tt,
            bounds,
            attacker_color,
            use_dominance,
            use_guidance,
            ctl,
            visits: 0,
            proof_reuse_hits: 0,
            disproof_reuse_hits: 0,
            agg_maxcount: probe_agg_maxcount(),
            use_tca: env_flag_default_on("RT_TCA"),
            seq_or_rem: MateLen::from_plies(
                std::env::var("RT_MIN_SEQ_OR_REM")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(7),
            ),
            or_nodrop_first: env_flag_default_on("RT_MIN_OR_NODROP"),
            use_m3_escape_filter: env_flag_default_on("RT_M3_ESCAPE_FILTER"),
            use_m3_ply3_atk_widen: env_flag_default_on("RT_M3_PLY3_ATK_WIDEN"),
            aborted: false,
            stop_reason: None,
            path: Vec::with_capacity(256),
            path_counts: [0u16; 256],
            move_arena: Vec::with_capacity(4096),
            child_arena: Vec::with_capacity(4096),
            scratch_moves: MoveList::new(),
            scratch_real: MoveList::new(),
            scratch_inter: MoveList::new(),
            scratch_deferred: MoveList::new(),
            m3_real: Vec::with_capacity(32),
            m3_inter: Vec::with_capacity(64),
            m3_ply1: Vec::with_capacity(32),
            _marker: std::marker::PhantomData,
        }
    }

    pub(super) fn stored_entries(&self) -> usize {
        self.tt.stored_entries()
    }

    pub(super) fn solve(
        &mut self,
        board: &Board,
        root_is_attacker: bool,
        rem: MateLen,
    ) -> BoundedSearchResult {
        let mut work = board.clone();
        let out = self.search_node(&mut work, root_is_attacker, rem, INF, INF, None);
        BoundedSearchResult {
            pn: out.pn,
            dn: out.dn,
            hd: out.hd,
            disproven_len: out.disproven_len,
            stop_reason: self.stop_reason,
        }
    }

    #[inline]
    fn step_budget(&mut self) -> bool {
        if self.aborted {
            return false;
        }
        self.visits += 1;
        if let Err(reason) = self.ctl.step() {
            self.aborted = true;
            self.stop_reason = Some(reason);
            return false;
        }
        true
    }

    #[inline]
    fn check_one_ply_mate(&mut self, board: &mut Board, moves: &MoveList) -> Result<Move, [u8; 7]> {
        let mut def_need = [0u8; 7];
        for &mv in moves.as_slice() {
            let undo = board.make_move(mv);
            let needed = evasion_needed_hand_mut(board);
            board.unmake_move(mv, undo);
            match needed {
                None => return Ok(mv),
                Some(Some(hk)) => def_need[hk as usize] = 1,
                Some(None) => {}
            }
        }
        Err(def_need)
    }

    #[inline(always)]
    fn is_on_path(&self, hash: u64) -> bool {
        self.path_counts[(hash & 255) as usize] != 0 && self.path.contains(&hash)
    }

    /// Allocation-reusing exact 3-ply leaf solver for `rem == 3` OR nodes.
    ///
    /// Soundness:
    /// - `checking_moves_into` excludes illegal uchifuzume pawn drops.
    /// - Every legal evasion (both `real` king/capture moves and `inter` drops)
    ///   must be met by a legal 1-ply mate; checking `real` evasions first
    ///   refutes non-mating checks quickly.
    /// - Checks `self.is_on_path(board.hash)` at both Q1 and P2; any ancestor
    ///   cycle marks `hit_path = true` and falls back via `PathTainted` to the
    ///   standard GHI-safe bounded df-pn loop without storing `Disproven(3)`.
    /// - `Disproven` certifies ONLY `dlen = 3`, never `UNBOUNDED`.
    fn check_three_ply_mate(&mut self, board: &mut Board, moves: &[Move]) -> ThreePlyOutcome {
        for &mv in moves {
            let undo = board.make_move(mv);
            let mated = !any_evasion(board);
            board.unmake_move(mv, undo);
            if mated {
                return ThreePlyOutcome::Proven(mv, 1);
            }
        }
        // Exact 3-ply attacker hand-cap widening masks:
        // - `cur_atk[k] >= 2`: attacker can drop at most 2 pieces across ply 1 & 3 -> MAX_HAND[k].
        // - `cur_atk[k] == 1 && !can_drop_check_of_kind(root, hk)`: at most 1 drop (ply 3) -> MAX_HAND[k].
        // - `cur_atk[k] == 1 && can_drop_check_of_kind(root, hk)`: widens to MAX_HAND[k] iff every
        //   ply-1 drop of `hk` is refuted by a ply-2 board where `!can_drop_check_of_kind(post_ev, hk)`.
        // - `cur_atk[k] == 0 && !can_drop_check_of_kind(root, hk)`: widens to MAX_HAND[k] iff every
        //   refuting ply-2 board satisfies `!can_drop_check_of_kind(post_ev, hk)`.
        let cur_atk = *board.hand(self.attacker_color);
        let mut widen_mask: u8 = 0;
        let mut need_ply3_all: u8 = 0;
        let mut need_ply3_on_drop: u8 = 0;
        if self.use_dominance {
            for (k, &hk) in HandKind::ALL.iter().enumerate() {
                if cur_atk[k] >= 2 {
                    widen_mask |= 1u8 << k;
                } else if cur_atk[k] == 1 {
                    if !can_drop_check_of_kind(board, hk) {
                        widen_mask |= 1u8 << k;
                    } else {
                        need_ply3_on_drop |= 1u8 << k;
                    }
                } else if !can_drop_check_of_kind(board, hk) {
                    need_ply3_all |= 1u8 << k;
                }
            }
        }

        let mut hit_path = false;
        let mut total_def_need = [0u8; 7];
        for &mv in moves {
            if !self.step_budget() {
                return ThreePlyOutcome::Aborted;
            }
            let mv_drop_k: Option<usize> = if mv.from.is_none() {
                mv.drop_kind
                    .and_then(|pk| pk.as_hand_kind())
                    .map(|hk| hk as usize)
            } else {
                None
            };
            let undo1 = board.make_move(mv);
            if self.is_on_path(board.hash) {
                board.unmake_move(mv, undo1);
                hit_path = true;
                continue;
            }
            crate::movegen::evasion_moves_into(board, &mut self.m3_real, &mut self.m3_inter);
            let n_real = self.m3_real.len();
            let n_inter = self.m3_inter.len();
            debug_assert!(n_real + n_inter > 0);
            let mut all_mated = true;
            let mut refute_def_need = [0u8; 7];
            for i in 0..n_real {
                let ev = self.m3_real[i];
                let ev_cap = if ev.from.is_some() {
                    board.squares[ev.to as usize]
                } else {
                    None
                };
                let undo2 = board.make_move(ev);
                if self.is_on_path(board.hash) {
                    board.unmake_move(ev, undo2);
                    hit_path = true;
                    all_mated = false;
                    break;
                }
                crate::movegen::checking_moves_into(board, &mut self.m3_ply1);
                let escape_info = if self.use_m3_escape_filter && !self.m3_ply1.is_empty() {
                    KingEscapeInfo::build(board)
                } else {
                    None
                };
                let mut ev_mated = false;
                let mut p3_def_need = [0u8; 7];
                for &cmv in &self.m3_ply1 {
                    if let Some(ref info) = escape_info {
                        if info.move_has_king_escape(board, cmv) {
                            #[cfg(debug_assertions)]
                            {
                                let undo3 = board.make_move(cmv);
                                let needed = evasion_needed_hand_mut(board);
                                board.unmake_move(cmv, undo3);
                                debug_assert_eq!(
                                    needed,
                                    Some(None),
                                    "KingEscapeInfo false reject on real-evasion ply-3 move {cmv:?}"
                                );
                            }
                            continue;
                        }
                    }
                    let undo3 = board.make_move(cmv);
                    let needed = evasion_needed_hand_mut(board);
                    board.unmake_move(cmv, undo3);
                    match needed {
                        None => {
                            ev_mated = true;
                            break;
                        }
                        Some(Some(hk)) => p3_def_need[hk as usize] = 1,
                        Some(None) => {}
                    }
                }
                if !ev_mated {
                    let need_on_drop_dk =
                        mv_drop_k.filter(|&dk| (need_ply3_on_drop & (1u8 << dk)) != 0);
                    let extra_info = if self.use_m3_ply3_atk_widen
                        && escape_info.is_none()
                        && (need_ply3_all != 0 || need_on_drop_dk.is_some())
                    {
                        KingEscapeInfo::build(board)
                    } else {
                        None
                    };
                    let ply3_info = if self.use_m3_ply3_atk_widen {
                        escape_info.as_ref().or(extra_info.as_ref())
                    } else {
                        None
                    };
                    let mut m = need_ply3_all;
                    while m != 0 {
                        let k = m.trailing_zeros() as usize;
                        m &= m - 1;
                        let hk = HandKind::ALL[k];
                        let can = match ply3_info {
                            Some(inf) => {
                                let c = inf.can_drop_mate1_candidate(board, hk);
                                #[cfg(debug_assertions)]
                                if !c {
                                    inf.debug_assert_no_drop_mate1(board, hk);
                                }
                                c
                            }
                            None => can_drop_check_of_kind(board, hk),
                        };
                        if can {
                            need_ply3_all &= !(1u8 << k);
                        }
                    }
                    if let Some(dk) = need_on_drop_dk {
                        let hk = HandKind::ALL[dk];
                        let can = match ply3_info {
                            Some(inf) => {
                                let c = inf.can_drop_mate1_candidate(board, hk);
                                #[cfg(debug_assertions)]
                                if !c {
                                    inf.debug_assert_no_drop_mate1(board, hk);
                                }
                                c
                            }
                            None => can_drop_check_of_kind(board, hk),
                        };
                        if can {
                            need_ply3_on_drop &= !(1u8 << dk);
                        }
                    }
                    board.unmake_move(ev, undo2);
                    refute_def_need = adjust_def_hand_back_and(ev, ev_cap, p3_def_need);
                    all_mated = false;
                    break;
                }
                board.unmake_move(ev, undo2);
            }
            if all_mated {
                for i in 0..n_inter {
                    let ev = self.m3_inter[i];
                    let ev_cap = if ev.from.is_some() {
                        board.squares[ev.to as usize]
                    } else {
                        None
                    };
                    let undo2 = board.make_move(ev);
                    if self.is_on_path(board.hash) {
                        board.unmake_move(ev, undo2);
                        hit_path = true;
                        all_mated = false;
                        break;
                    }
                    crate::movegen::checking_moves_into(board, &mut self.m3_ply1);
                    let escape_info = if self.use_m3_escape_filter && !self.m3_ply1.is_empty() {
                        KingEscapeInfo::build(board)
                    } else {
                        None
                    };
                    let mut ev_mated = false;
                    let mut p3_def_need = [0u8; 7];
                    for &cmv in &self.m3_ply1 {
                        if let Some(ref info) = escape_info {
                            if info.move_has_king_escape(board, cmv) {
                                #[cfg(debug_assertions)]
                                {
                                    let undo3 = board.make_move(cmv);
                                    let needed = evasion_needed_hand_mut(board);
                                    board.unmake_move(cmv, undo3);
                                    debug_assert_eq!(
                                        needed,
                                        Some(None),
                                        "KingEscapeInfo false reject on inter-evasion ply-3 move {cmv:?}"
                                    );
                                }
                                continue;
                            }
                        }
                        let undo3 = board.make_move(cmv);
                        let needed = evasion_needed_hand_mut(board);
                        board.unmake_move(cmv, undo3);
                        match needed {
                            None => {
                                ev_mated = true;
                                break;
                            }
                            Some(Some(hk)) => p3_def_need[hk as usize] = 1,
                            Some(None) => {}
                        }
                    }
                    if !ev_mated {
                        let need_on_drop_dk =
                            mv_drop_k.filter(|&dk| (need_ply3_on_drop & (1u8 << dk)) != 0);
                        let extra_info = if self.use_m3_ply3_atk_widen
                            && escape_info.is_none()
                            && (need_ply3_all != 0 || need_on_drop_dk.is_some())
                        {
                            KingEscapeInfo::build(board)
                        } else {
                            None
                        };
                        let ply3_info = if self.use_m3_ply3_atk_widen {
                            escape_info.as_ref().or(extra_info.as_ref())
                        } else {
                            None
                        };
                        let mut m = need_ply3_all;
                        while m != 0 {
                            let k = m.trailing_zeros() as usize;
                            m &= m - 1;
                            let hk = HandKind::ALL[k];
                            let can = match ply3_info {
                                Some(inf) => {
                                    let c = inf.can_drop_mate1_candidate(board, hk);
                                    #[cfg(debug_assertions)]
                                    if !c {
                                        inf.debug_assert_no_drop_mate1(board, hk);
                                    }
                                    c
                                }
                                None => can_drop_check_of_kind(board, hk),
                            };
                            if can {
                                need_ply3_all &= !(1u8 << k);
                            }
                        }
                        if let Some(dk) = need_on_drop_dk {
                            let hk = HandKind::ALL[dk];
                            let can = match ply3_info {
                                Some(inf) => {
                                    let c = inf.can_drop_mate1_candidate(board, hk);
                                    #[cfg(debug_assertions)]
                                    if !c {
                                        inf.debug_assert_no_drop_mate1(board, hk);
                                    }
                                    c
                                }
                                None => can_drop_check_of_kind(board, hk),
                            };
                            if can {
                                need_ply3_on_drop &= !(1u8 << dk);
                            }
                        }
                        board.unmake_move(ev, undo2);
                        refute_def_need = adjust_def_hand_back_and(ev, ev_cap, p3_def_need);
                        all_mated = false;
                        break;
                    }
                    board.unmake_move(ev, undo2);
                }
            }
            board.unmake_move(mv, undo1);
            if all_mated {
                return ThreePlyOutcome::Proven(mv, 3);
            }
            for k in 0..7 {
                if refute_def_need[k] > total_def_need[k] {
                    total_def_need[k] = refute_def_need[k];
                }
            }
        }
        if hit_path {
            ThreePlyOutcome::PathTainted
        } else {
            let final_widen = widen_mask | need_ply3_all | need_ply3_on_drop;
            let mut atk_cap = cur_atk;
            if self.use_dominance {
                for (k, cap) in atk_cap.iter_mut().enumerate() {
                    if (final_widen & (1u8 << k)) != 0 {
                        *cap = MAX_HAND[k];
                    }
                }
            }
            ThreePlyOutcome::Disproven(atk_cap, total_def_need)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn init_child(
        &mut self,
        board: &mut Board,
        mv: Move,
        child_is_or: bool,
        rem_c: MateLen,
        parent_atk_bits: u32,
        parent_def_bits: u32,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> BChildState {
        let (child_hash, bh1, bh2, parent_captured) = board.peek_move_hashes(mv);
        let atk_bits = if !child_is_or {
            adjust_packed_hand_forward(parent_atk_bits, mv, parent_captured)
        } else {
            parent_atk_bits
        };
        let def_bits = if child_is_or {
            adjust_packed_hand_forward(parent_def_bits, mv, parent_captured)
        } else {
            parent_def_bits
        };

        let mut undo_opt = None;
        let reprove_blocked = if let Some(avoid) = reprove_avoid {
            let undo = board.make_move(mv);
            let blocked = avoid.contains(&ExactBoardKey::from_board(board));
            undo_opt = Some(undo);
            blocked
        } else {
            false
        };

        let on_path =
            self.path_counts[(child_hash & 255) as usize] != 0 && self.path.contains(&child_hash);
        if on_path || reprove_blocked {
            if let Some(undo) = undo_opt {
                board.unmake_move(mv, undo);
            }
            return BChildState {
                hash: child_hash,
                board_hash: bh1,
                board_hash2: bh2,
                mv,
                atk_bits,
                def_bits,
                pn: INF,
                dn: 0,
                bound_atk: 0,
                bound_def: 0,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: rem_c,
                captured: parent_captured,
                hd: true,
                has_bound: false,
                min_dist: BMETA_DIST_MAX,
                reprove_blocked,
            };
        }

        match self.tt.lookup_keys(
            bh1,
            bh2,
            atk_bits,
            def_bits,
            child_is_or,
            rem_c,
            self.use_dominance,
        ) {
            BLookupHit::Proven {
                plen,
                atk_need,
                def_cap,
                ..
            } => {
                self.proof_reuse_hits += 1;
                if let Some(undo) = undo_opt {
                    board.unmake_move(mv, undo);
                }
                return BChildState {
                    hash: child_hash,
                    board_hash: bh1,
                    board_hash2: bh2,
                    mv,
                    atk_bits,
                    def_bits,
                    pn: 0,
                    dn: INF,
                    bound_atk: atk_need,
                    bound_def: def_cap,
                    proven_len: plen,
                    disproven_len: MateLen::MINUS_1,
                    captured: parent_captured,
                    hd: false,
                    has_bound: true,
                    min_dist: BMETA_DIST_MAX,
                    reprove_blocked,
                };
            }
            BLookupHit::Disproven {
                dlen,
                atk_cap,
                def_need,
                ..
            } => {
                self.disproof_reuse_hits += 1;
                if let Some(undo) = undo_opt {
                    board.unmake_move(mv, undo);
                }
                return BChildState {
                    hash: child_hash,
                    board_hash: bh1,
                    board_hash2: bh2,
                    mv,
                    atk_bits,
                    def_bits,
                    pn: INF,
                    dn: 0,
                    bound_atk: atk_cap,
                    bound_def: def_need,
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: dlen,
                    captured: parent_captured,
                    hd: false,
                    has_bound: true,
                    min_dist: BMETA_DIST_MAX,
                    reprove_blocked,
                };
            }
            BLookupHit::Exact {
                pn, dn, min_dist, ..
            } => {
                if let Some(undo) = undo_opt {
                    board.unmake_move(mv, undo);
                }
                return BChildState {
                    hash: child_hash,
                    board_hash: bh1,
                    board_hash2: bh2,
                    mv,
                    atk_bits,
                    def_bits,
                    pn: pn.min(EST_CLAMP),
                    dn: dn.min(EST_CLAMP),
                    bound_atk: 0,
                    bound_def: 0,
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: MateLen::MINUS_1,
                    captured: parent_captured,
                    hd: false,
                    has_bound: false,
                    min_dist,
                    reprove_blocked,
                };
            }
            BLookupHit::Hint { .. } | BLookupHit::Miss => {}
        }

        let was_king_move = mv.from == board.king_sq(board.turn);
        let undo = match undo_opt {
            Some(u) => u,
            None => board.make_move(mv),
        };

        if !child_is_or && !any_evasion(board) {
            let cur_def = *board.hand(self.attacker_color.opp());
            let atk_need = [0u8; 7];
            let def_cap = if self.use_dominance {
                proof_def_cap_at_mated(board, &cur_def)
            } else {
                cur_def
            };
            let (ha, hd) = if self.use_dominance {
                (pack_hand(&atk_need), pack_hand(&def_cap))
            } else {
                (atk_bits, def_bits)
            };
            self.tt.store(
                bh1,
                bh2,
                false,
                ha,
                hd,
                0,
                INF,
                MateLen::MINUS_1,
                MateLen::ZERO,
                rem_c,
                1,
                None,
                self.use_dominance,
            );
            board.unmake_move(mv, undo);
            return BChildState {
                hash: child_hash,
                board_hash: bh1,
                board_hash2: bh2,
                mv,
                atk_bits,
                def_bits,
                pn: 0,
                dn: INF,
                bound_atk: ha,
                bound_def: hd,
                proven_len: MateLen::ZERO,
                disproven_len: MateLen::MINUS_1,
                captured: parent_captured,
                hd: false,
                has_bound: true,
                min_dist: BMETA_DIST_MAX,
                reprove_blocked,
            };
        }

        if rem_c <= MateLen::ZERO {
            board.unmake_move(mv, undo);
            let (ba, bd) = if self.use_dominance {
                (pack_hand(&MAX_HAND), 0u32)
            } else {
                (atk_bits, def_bits)
            };
            return BChildState {
                hash: child_hash,
                board_hash: bh1,
                board_hash2: bh2,
                mv,
                atk_bits,
                def_bits,
                pn: INF,
                dn: 0,
                bound_atk: ba,
                bound_def: bd,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: MateLen::ZERO,
                captured: parent_captured,
                hd: false,
                has_bound: true,
                min_dist: BMETA_DIST_MAX,
                reprove_blocked,
            };
        }

        if !child_is_or && rem_c <= MateLen::from_plies(1) {
            let (ba, bd) = if self.use_dominance {
                match evasion_needed_hand_mut(board) {
                    Some(None) => (pack_hand(&MAX_HAND), 0u32),
                    Some(Some(hk)) => {
                        let mut dn_hand = [0u8; 7];
                        dn_hand[hk as usize] = 1;
                        (pack_hand(&MAX_HAND), pack_hand(&dn_hand))
                    }
                    None => {
                        debug_assert!(false, "unmated AND leaf must have an evasion");
                        (atk_bits, def_bits)
                    }
                }
            } else {
                (atk_bits, def_bits)
            };
            board.unmake_move(mv, undo);
            return BChildState {
                hash: child_hash,
                board_hash: bh1,
                board_hash2: bh2,
                mv,
                atk_bits,
                def_bits,
                pn: INF,
                dn: 0,
                bound_atk: ba,
                bound_def: bd,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: MateLen::from_plies(1),
                captured: parent_captured,
                hd: false,
                has_bound: true,
                min_dist: BMETA_DIST_MAX,
                reprove_blocked,
            };
        }

        let def_color = self.attacker_color.opp();
        let (pn, dn) = if child_is_or {
            static_eval_or_post(board, mv, parent_captured, was_king_move, def_color)
        } else {
            static_eval_and_post(board, mv, parent_captured, def_color)
        };
        board.unmake_move(mv, undo);
        BChildState {
            hash: child_hash,
            board_hash: bh1,
            board_hash2: bh2,
            mv,
            atk_bits,
            def_bits,
            pn: pn.min(EST_CLAMP),
            dn: dn.min(EST_CLAMP),
            bound_atk: 0,
            bound_def: 0,
            proven_len: MateLen::UNBOUNDED_PLUS_1,
            disproven_len: MateLen::MINUS_1,
            captured: parent_captured,
            hd: false,
            has_bound: false,
            min_dist: BMETA_DIST_MAX,
            reprove_blocked,
        }
    }

    fn search_node(
        &mut self,
        board: &mut Board,
        is_or: bool,
        rem: MateLen,
        thpn: u32,
        thdn: u32,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> NodeOut {
        if !self.step_budget() {
            return NodeOut {
                pn: 1,
                dn: 1,
                hd: false,
                bound: None,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: MateLen::MINUS_1,
            };
        }

        let bh = board.hash;
        self.path.push(bh);
        self.path_counts[(bh & 255) as usize] += 1;
        let res = self.search_inner(board, is_or, rem, thpn, thdn, reprove_avoid);
        self.path.pop();
        self.path_counts[(bh & 255) as usize] -= 1;
        res
    }

    fn search_inner(
        &mut self,
        board: &mut Board,
        is_or: bool,
        rem: MateLen,
        thpn: u32,
        thdn: u32,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> NodeOut {
        let visits_at_entry = self.visits;
        let is_root = self.path.len() == 1;
        let cur_atk = *board.hand(self.attacker_color);
        let cur_def = *board.hand(self.attacker_color.opp());
        let cur_atk_bits = pack_hand(&cur_atk);
        let cur_def_bits = pack_hand(&cur_def);

        if !is_or && is_mated(board) {
            let atk_need = [0u8; 7];
            let def_cap = if self.use_dominance {
                proof_def_cap_at_mated(board, &cur_def)
            } else {
                cur_def
            };
            let (ha, hd) = if self.use_dominance {
                (pack_hand(&atk_need), pack_hand(&def_cap))
            } else {
                (cur_atk_bits, cur_def_bits)
            };
            self.tt.store(
                board.board_hash,
                board.board_hash2,
                false,
                ha,
                hd,
                0,
                INF,
                MateLen::MINUS_1,
                MateLen::ZERO,
                rem,
                1,
                None,
                self.use_dominance,
            );
            return NodeOut {
                pn: 0,
                dn: INF,
                hd: false,
                bound: Some((ha, hd)),
                proven_len: MateLen::ZERO,
                disproven_len: MateLen::MINUS_1,
            };
        }

        if !is_or && !in_check(board, self.attacker_color.opp()) {
            if reprove_avoid.is_none() {
                self.bounds.record_unbounded_disproof(board);
            }
            return NodeOut {
                pn: INF,
                dn: 0,
                hd: false,
                bound: Some((cur_atk_bits, cur_def_bits)),
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: MateLen::UNBOUNDED,
            };
        }

        if rem <= MateLen::ZERO {
            let (ba, bd) = if self.use_dominance {
                (pack_hand(&MAX_HAND), 0u32)
            } else {
                (cur_atk_bits, cur_def_bits)
            };
            return NodeOut {
                pn: INF,
                dn: 0,
                hd: false,
                bound: Some((ba, bd)),
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: MateLen::ZERO,
            };
        }

        let mut hint_mv = None;
        if reprove_avoid.is_none() {
            match self.tt.lookup_keys(
                board.board_hash,
                board.board_hash2,
                cur_atk_bits,
                cur_def_bits,
                is_or,
                rem,
                self.use_dominance,
            ) {
                BLookupHit::Proven {
                    plen,
                    atk_need,
                    def_cap,
                    ..
                } => {
                    self.proof_reuse_hits += 1;
                    return NodeOut {
                        pn: 0,
                        dn: INF,
                        hd: false,
                        bound: Some((atk_need, def_cap)),
                        proven_len: plen,
                        disproven_len: MateLen::MINUS_1,
                    };
                }
                BLookupHit::Disproven {
                    dlen,
                    atk_cap,
                    def_need,
                    ..
                } => {
                    self.disproof_reuse_hits += 1;
                    return NodeOut {
                        pn: INF,
                        dn: 0,
                        hd: false,
                        bound: Some((atk_cap, def_need)),
                        proven_len: MateLen::UNBOUNDED_PLUS_1,
                        disproven_len: dlen,
                    };
                }
                BLookupHit::Exact { best_mv, .. } | BLookupHit::Hint { best_mv } => {
                    hint_mv = best_mv;
                }
                BLookupHit::Miss => {}
            }
        }

        if !is_or && rem <= MateLen::from_plies(1) {
            if is_root {
                self.bounds.record_disproof(board, MateLen::from_plies(1));
            }
            let (ba, bd) = if self.use_dominance {
                match evasion_needed_hand_mut(board) {
                    Some(None) => (pack_hand(&MAX_HAND), 0u32),
                    Some(Some(hk)) => {
                        let mut dn_hand = [0u8; 7];
                        dn_hand[hk as usize] = 1;
                        (pack_hand(&MAX_HAND), pack_hand(&dn_hand))
                    }
                    None => {
                        debug_assert!(false, "unmated AND leaf must have an evasion");
                        (cur_atk_bits, cur_def_bits)
                    }
                }
            } else {
                (cur_atk_bits, cur_def_bits)
            };
            return NodeOut {
                pn: INF,
                dn: 0,
                hd: false,
                bound: Some((ba, bd)),
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: MateLen::from_plies(1),
            };
        }

        let defer_start = if is_or {
            checking_moves_into(board, &mut self.scratch_moves);
            if self.scratch_moves.is_empty() {
                let mut atk_cap = [0u8; 7];
                for (k, &hk) in HandKind::ALL.iter().enumerate() {
                    atk_cap[k] = if !self.use_dominance {
                        cur_atk[k]
                    } else if cur_atk[k] > 0 || !can_drop_check_of_kind(board, hk) {
                        MAX_HAND[k]
                    } else {
                        0
                    };
                }
                let def_need = [0u8; 7];
                let (ha, hd) = if self.use_dominance {
                    (pack_hand(&atk_cap), pack_hand(&def_need))
                } else {
                    (cur_atk_bits, cur_def_bits)
                };
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    true,
                    ha,
                    hd,
                    INF,
                    0,
                    MateLen::UNBOUNDED,
                    MateLen::UNBOUNDED_PLUS_1,
                    rem,
                    1,
                    None,
                    self.use_dominance,
                );
                if reprove_avoid.is_none() {
                    self.bounds.record_unbounded_disproof(board);
                }
                return NodeOut {
                    pn: INF,
                    dn: 0,
                    hd: false,
                    bound: Some((ha, hd)),
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: MateLen::UNBOUNDED,
                };
            }
            if rem == MateLen::from_plies(1) {
                let mut mvs = std::mem::take(&mut self.scratch_moves);
                let mate_res = self.check_one_ply_mate(board, &mvs);
                mvs.clear();
                self.scratch_moves = mvs;
                match mate_res {
                    Ok(mv) => {
                        self.tt.store(
                            board.board_hash,
                            board.board_hash2,
                            true,
                            cur_atk_bits,
                            cur_def_bits,
                            0,
                            INF,
                            MateLen::MINUS_1,
                            MateLen::from_plies(1),
                            rem,
                            1,
                            Some(mv),
                            self.use_dominance,
                        );
                        return NodeOut {
                            pn: 0,
                            dn: INF,
                            hd: false,
                            bound: Some((cur_atk_bits, cur_def_bits)),
                            proven_len: MateLen::from_plies(1),
                            disproven_len: MateLen::MINUS_1,
                        };
                    }
                    Err(def_need) => {
                        let (ha, hd) = if self.use_dominance {
                            let mut atk_cap = [0u8; 7];
                            for (k, &hk) in HandKind::ALL.iter().enumerate() {
                                atk_cap[k] =
                                    if cur_atk[k] >= 1 || !can_drop_check_of_kind(board, hk) {
                                        MAX_HAND[k]
                                    } else {
                                        0
                                    };
                            }
                            (pack_hand(&atk_cap), pack_hand(&def_need))
                        } else {
                            (cur_atk_bits, cur_def_bits)
                        };
                        self.tt.store(
                            board.board_hash,
                            board.board_hash2,
                            true,
                            ha,
                            hd,
                            INF,
                            0,
                            MateLen::from_plies(1),
                            MateLen::UNBOUNDED_PLUS_1,
                            rem,
                            1,
                            None,
                            self.use_dominance,
                        );
                        if is_root && reprove_avoid.is_none() {
                            self.bounds.record_disproof(board, MateLen::from_plies(1));
                        }
                        return NodeOut {
                            pn: INF,
                            dn: 0,
                            hd: false,
                            bound: Some((ha, hd)),
                            proven_len: MateLen::UNBOUNDED_PLUS_1,
                            disproven_len: MateLen::from_plies(1),
                        };
                    }
                }
            }
            order_checking_moves(board, self.scratch_moves.as_mut_slice());
            if rem == MateLen::from_plies(3) && reprove_avoid.is_none() {
                if let Some(hmv) = hint_mv {
                    let slice = self.scratch_moves.as_mut_slice();
                    if let Some(pos) = slice.iter().position(|&m| m == hmv) {
                        slice.swap(0, pos);
                    }
                }
                let mvs = std::mem::take(&mut self.scratch_moves);
                let outcome = self.check_three_ply_mate(board, mvs.as_slice());
                self.scratch_moves = mvs;
                match outcome {
                    ThreePlyOutcome::Aborted => {
                        return NodeOut {
                            pn: 1,
                            dn: 1,
                            hd: false,
                            bound: None,
                            proven_len: MateLen::UNBOUNDED_PLUS_1,
                            disproven_len: MateLen::MINUS_1,
                        };
                    }
                    ThreePlyOutcome::Proven(mv, plies) => {
                        let plen = MateLen::from_plies(plies);
                        self.tt.store(
                            board.board_hash,
                            board.board_hash2,
                            true,
                            cur_atk_bits,
                            cur_def_bits,
                            0,
                            INF,
                            MateLen::MINUS_1,
                            plen,
                            rem,
                            1,
                            Some(mv),
                            self.use_dominance,
                        );
                        return NodeOut {
                            pn: 0,
                            dn: INF,
                            hd: false,
                            bound: Some((cur_atk_bits, cur_def_bits)),
                            proven_len: plen,
                            disproven_len: MateLen::MINUS_1,
                        };
                    }
                    ThreePlyOutcome::Disproven(atk_cap, def_need) => {
                        let (ha, hd) = if self.use_dominance {
                            (pack_hand(&atk_cap), pack_hand(&def_need))
                        } else {
                            (cur_atk_bits, cur_def_bits)
                        };
                        self.tt.store(
                            board.board_hash,
                            board.board_hash2,
                            true,
                            ha,
                            hd,
                            INF,
                            0,
                            MateLen::from_plies(3),
                            MateLen::UNBOUNDED_PLUS_1,
                            rem,
                            1,
                            None,
                            self.use_dominance,
                        );
                        if is_root {
                            self.bounds.record_disproof(board, MateLen::from_plies(3));
                        }
                        return NodeOut {
                            pn: INF,
                            dn: 0,
                            hd: false,
                            bound: Some((ha, hd)),
                            proven_len: MateLen::UNBOUNDED_PLUS_1,
                            disproven_len: MateLen::from_plies(3),
                        };
                    }
                    ThreePlyOutcome::PathTainted => {
                        // Fall through to the standard GHI-safe bounded df-pn
                        // loop with `self.scratch_moves` intact.
                    }
                }
            }
            self.scratch_moves.len()
        } else {
            evasion_moves_into(board, &mut self.scratch_real, &mut self.scratch_inter);
            if self.scratch_real.is_empty() && self.scratch_inter.is_empty() {
                let atk_need = [0u8; 7];
                let def_cap = if self.use_dominance {
                    proof_def_cap_at_mated(board, &cur_def)
                } else {
                    cur_def
                };
                let (ha, hd) = if self.use_dominance {
                    (pack_hand(&atk_need), pack_hand(&def_cap))
                } else {
                    (cur_atk_bits, cur_def_bits)
                };
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    false,
                    ha,
                    hd,
                    0,
                    INF,
                    MateLen::MINUS_1,
                    MateLen::ZERO,
                    rem,
                    1,
                    None,
                    self.use_dominance,
                );
                return NodeOut {
                    pn: 0,
                    dn: INF,
                    hd: false,
                    bound: Some((ha, hd)),
                    proven_len: MateLen::ZERO,
                    disproven_len: MateLen::MINUS_1,
                };
            }
            build_delayed_evasions_into(
                board,
                &self.scratch_real,
                &mut self.scratch_inter,
                &mut self.scratch_moves,
                &mut self.scratch_deferred,
            )
        };

        if self.or_nodrop_first && is_or && rem >= MateLen::from_plies(5) {
            self.scratch_moves
                .as_mut_slice()
                .sort_by_key(|m| usize::from(m.from.is_none()));
        }
        if let Some(hmv) = hint_mv {
            let lim = defer_start.min(self.scratch_moves.len());
            let slice = &mut self.scratch_moves.as_mut_slice()[..lim];
            if let Some(pos) = slice.iter().position(|&m| m == hmv) {
                slice.swap(0, pos);
            }
        } else if is_or && self.use_guidance && !self.bounds.proofs.is_empty() {
            if let Some(ip) = self.bounds.proofs.get(&ExactBoardKey::from_board(board)) {
                if let Some(hmv) = ip.attack_move {
                    let slice = self.scratch_moves.as_mut_slice();
                    if let Some(pos) = slice.iter().position(|&m| m == hmv) {
                        slice.swap(0, pos);
                    }
                }
            }
        }

        let rem_c = rem.sub_plies(1);
        let move_start = self.move_arena.len();
        self.move_arena
            .extend_from_slice(self.scratch_moves.as_slice());
        let total_moves = self.move_arena.len() - move_start;
        let child_start = self.child_arena.len();
        let initial_awake = defer_start.min(total_moves);

        if reprove_avoid.is_none() {
            for i in 0..initial_awake.min(16) {
                let bh1 = board.peek_board_hash(self.move_arena[move_start + i]);
                self.tt.prefetch(bh1);
            }
        }
        for i in 0..initial_awake {
            let mv = self.move_arena[move_start + i];
            let child = self.init_child(
                board,
                mv,
                !is_or,
                rem_c,
                cur_atk_bits,
                cur_def_bits,
                reprove_avoid,
            );
            self.child_arena.push(child);
        }

        let out = self.search_inner_loop(
            board,
            is_or,
            is_root,
            rem,
            rem_c,
            thpn,
            thdn,
            reprove_avoid,
            visits_at_entry,
            cur_atk,
            cur_def,
            cur_atk_bits,
            cur_def_bits,
            hint_mv,
            move_start,
            total_moves,
            child_start,
        );

        self.child_arena.truncate(child_start);
        self.move_arena.truncate(move_start);
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn search_inner_loop(
        &mut self,
        board: &mut Board,
        is_or: bool,
        is_root: bool,
        rem: MateLen,
        rem_c: MateLen,
        mut thpn: u32,
        mut thdn: u32,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
        visits_at_entry: u64,
        cur_atk: [u8; 7],
        cur_def: [u8; 7],
        cur_atk_bits: u32,
        cur_def_bits: u32,
        hint_mv: Option<Move>,
        move_start: usize,
        total_moves: usize,
        child_start: usize,
    ) -> NodeOut {
        let cur_depth = (self.path.len().min(usize::from(BMETA_DIST_MAX))) as u16;
        let mut loop_hd = false;
        let mut expanded_any = false;
        let mut last_best_mv: Option<Move> = hint_mv;
        let mut child_len = self.child_arena.len() - child_start;

        loop {
            if self.aborted {
                return NodeOut {
                    pn: 1,
                    dn: 1,
                    hd: false,
                    bound: None,
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: MateLen::MINUS_1,
                };
            }

            let deferred_remaining = total_moves - child_len;
            let children = &self.child_arena[child_start..child_start + child_len];

            let mut any_child_hd = false;
            let mut best_i: Option<usize> = None;
            let mut best_k = INF;
            let mut m1 = INF;
            let mut m1_idx = usize::MAX;
            let mut m2 = INF;
            let mut has_old_child = false;

            let (pn_n, dn_n, settled_idx, agg_live_cnt, and_defer_pen) = if is_or {
                let mut pn_min = INF;
                let mut dn_sum = 0u32;
                let mut dn_live_max = 0u32;
                let mut dn_live_cnt = 0u32;
                let mut winner = None;
                let mut winner_plen = MateLen::UNBOUNDED_PLUS_1;
                for (i, c) in children.iter().enumerate() {
                    if c.hd {
                        any_child_hd = true;
                    }
                    if c.pn < pn_min {
                        pn_min = c.pn;
                    }
                    if c.pn == 0 && (winner.is_none() || c.proven_len < winner_plen) {
                        winner = Some(i);
                        winner_plen = c.proven_len;
                    }
                    dn_sum = sat_add(dn_sum, c.dn);
                    if self.agg_maxcount && c.dn != 0 {
                        dn_live_cnt += 1;
                        if c.dn > dn_live_max {
                            dn_live_max = c.dn;
                        }
                    }
                    let k = c.pn;
                    if k < m1 {
                        m2 = m1;
                        m1 = k;
                        m1_idx = i;
                    } else if k < m2 {
                        m2 = k;
                    }
                    if c.pn != 0
                        && c.dn != 0
                        && !c.reprove_blocked
                        && c.min_dist < BMETA_DIST_MAX
                        && c.min_dist <= cur_depth
                    {
                        has_old_child = true;
                    }
                    if c.pn != 0 && c.dn != 0 && !c.reprove_blocked && k < best_k {
                        debug_assert!(!self.path.contains(&c.hash));
                        best_k = k;
                        best_i = Some(i);
                    }
                }
                // With max+count aggregation the dn side is
                // `max + (#live - 1)` over the live (dn != 0) children
                // instead of the sum; disproven children drop out of
                // the aggregate entirely. `dn_n == 0` iff every child
                // is disproven — the same terminal condition as the
                // sum (mirrors the `tt_dfpn` port).
                let dn_n = if self.agg_maxcount {
                    agg_maxcount_value(dn_live_max, dn_live_cnt)
                } else {
                    dn_sum
                };
                (pn_min, dn_n, winner, dn_live_cnt, 0u32)
            } else {
                let defer_pen = if deferred_remaining > 0 {
                    (deferred_remaining as u32).div_ceil(8)
                } else {
                    0
                };
                let mut dn_min = INF;
                let mut pn_sum = defer_pen;
                let mut pn_live_max = 0u32;
                let mut pn_live_cnt = 0u32;
                let mut clear_refute = None;
                let mut any_refute = None;
                for (i, c) in children.iter().enumerate() {
                    if c.hd {
                        any_child_hd = true;
                    }
                    if c.dn < dn_min {
                        dn_min = c.dn;
                    }
                    if c.dn == 0 {
                        if any_refute.is_none() {
                            any_refute = Some(i);
                        }
                        if !c.hd && c.has_bound && clear_refute.is_none() {
                            clear_refute = Some(i);
                        }
                    }
                    pn_sum = sat_add(pn_sum, c.pn);
                    if self.agg_maxcount && c.pn != 0 {
                        pn_live_cnt += 1;
                        if c.pn > pn_live_max {
                            pn_live_max = c.pn;
                        }
                    }
                    let k = c.dn;
                    if k < m1 {
                        m2 = m1;
                        m1 = k;
                        m1_idx = i;
                    } else if k < m2 {
                        m2 = k;
                    }
                    if c.pn != 0
                        && c.dn != 0
                        && !c.reprove_blocked
                        && c.min_dist < BMETA_DIST_MAX
                        && c.min_dist <= cur_depth
                    {
                        has_old_child = true;
                    }
                    if c.pn != 0 && c.dn != 0 && !c.reprove_blocked && k < best_k {
                        debug_assert!(!self.path.contains(&c.hash));
                        best_k = k;
                        best_i = Some(i);
                    }
                }
                if deferred_remaining > 0 && dn_min == INF {
                    dn_min = 1;
                }
                // With max+count aggregation the pn side is the defer
                // penalty plus `max + (#live - 1)` over the live
                // (pn != 0) awakened children instead of the sum;
                // proven children drop out of the aggregate entirely.
                // The aggregate is 0 iff the defer penalty is 0 and
                // every awakened child is proven — the same terminal
                // condition as the sum (mirrors the `tt_dfpn` port).
                let pn_n = if self.agg_maxcount {
                    sat_add(defer_pen, agg_maxcount_value(pn_live_max, pn_live_cnt))
                } else {
                    pn_sum
                };
                (
                    pn_n,
                    dn_min,
                    clear_refute.or(any_refute),
                    pn_live_cnt,
                    defer_pen,
                )
            };

            if pn_n == 0 {
                let (atk_need, def_cap, win_mv, plen) = if is_or {
                    let wi = settled_idx.expect("OR pn==0 must have winning child");
                    let c = &children[wi];
                    let (c_atk, c_def) = c.bound_pair().unwrap_or((cur_atk, cur_def));
                    (
                        adjust_atk_hand_back_or(c.mv, c.captured, c_atk),
                        c_def,
                        Some(c.mv),
                        c.proven_len.add_plies(1),
                    )
                } else {
                    debug_assert_eq!(child_len, total_moves);
                    let mut atk_need = [0u8; 7];
                    let mut def_cap = MAX_HAND;
                    let mut max_child_plen = MateLen::ZERO;
                    for c in children.iter() {
                        if c.proven_len > max_child_plen {
                            max_child_plen = c.proven_len;
                        }
                        let (c_atk, c_def) = c.bound_pair().unwrap_or((cur_atk, cur_def));
                        for (dst, src) in atk_need.iter_mut().zip(c_atk.iter()) {
                            if *src > *dst {
                                *dst = *src;
                            }
                        }
                        let adj_def = adjust_def_hand_back_and(c.mv, c.captured, c_def);
                        for (dst, src) in def_cap.iter_mut().zip(adj_def.iter()) {
                            if *src < *dst {
                                *dst = *src;
                            }
                        }
                    }
                    if self.use_dominance {
                        for (k, &hk) in HandKind::ALL.iter().enumerate() {
                            if cur_def[k] == 0 && can_drop_interposition_of_kind(board, hk) {
                                def_cap[k] = 0;
                            } else {
                                def_cap[k] = def_cap[k].max(cur_def[k]);
                            }
                        }
                    } else {
                        def_cap = cur_def;
                    }
                    (atk_need, def_cap, None, max_child_plen.add_plies(1))
                };
                let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                let (ha, hd) = if self.use_dominance {
                    (pack_hand(&atk_need), pack_hand(&def_cap))
                } else {
                    (cur_atk_bits, cur_def_bits)
                };
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    is_or,
                    ha,
                    hd,
                    0,
                    INF,
                    MateLen::MINUS_1,
                    plen,
                    rem,
                    amount,
                    win_mv,
                    self.use_dominance,
                );
                return NodeOut {
                    pn: 0,
                    dn: INF,
                    hd: false,
                    bound: Some((ha, hd)),
                    proven_len: plen,
                    disproven_len: MateLen::MINUS_1,
                };
            }

            if dn_n == 0 {
                if is_or {
                    let all_clear = children.iter().all(|c| !c.hd && c.has_bound);
                    if all_clear {
                        let mut def_need = [0u8; 7];
                        let mut atk_cap = MAX_HAND;
                        let mut all_unbounded = true;
                        let mut min_finite_dlen = MateLen::UNBOUNDED;
                        for c in children.iter() {
                            if !c.disproven_len.is_unbounded() {
                                all_unbounded = false;
                                let dl = c.disproven_len.add_plies(1);
                                if dl < min_finite_dlen {
                                    min_finite_dlen = dl;
                                }
                            }
                            let (c_cap, c_need) = c.bound_pair().unwrap();
                            for (dst, src) in def_need.iter_mut().zip(c_need.iter()) {
                                if *src > *dst {
                                    *dst = *src;
                                }
                            }
                            let adj = adjust_atk_hand_back_or(c.mv, c.captured, c_cap);
                            for (dst, src) in atk_cap.iter_mut().zip(adj.iter()) {
                                if *src < *dst {
                                    *dst = *src;
                                }
                            }
                        }
                        if self.use_dominance {
                            for (k, &hk) in HandKind::ALL.iter().enumerate() {
                                if cur_atk[k] == 0 && can_drop_check_of_kind(board, hk) {
                                    atk_cap[k] = 0;
                                } else {
                                    atk_cap[k] = atk_cap[k].max(cur_atk[k]);
                                }
                            }
                        } else {
                            atk_cap = cur_atk;
                        }
                        let dlen = if all_unbounded {
                            MateLen::UNBOUNDED
                        } else {
                            min_finite_dlen.max(rem)
                        };
                        let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                        let (ha, hd) = if self.use_dominance {
                            (pack_hand(&atk_cap), pack_hand(&def_need))
                        } else {
                            (cur_atk_bits, cur_def_bits)
                        };
                        if reprove_avoid.is_none() {
                            self.tt.store(
                                board.board_hash,
                                board.board_hash2,
                                true,
                                ha,
                                hd,
                                INF,
                                0,
                                dlen,
                                MateLen::UNBOUNDED_PLUS_1,
                                rem,
                                amount,
                                None,
                                self.use_dominance,
                            );
                            if is_root {
                                self.bounds.record_disproof(board, dlen);
                            } else if dlen.is_unbounded() || amount >= 32 {
                                self.bounds.record_disproof_non_root(board, dlen);
                            }
                        }
                        return NodeOut {
                            pn: INF,
                            dn: 0,
                            hd: false,
                            bound: Some((ha, hd)),
                            proven_len: MateLen::UNBOUNDED_PLUS_1,
                            disproven_len: dlen,
                        };
                    }
                    let root_cycle_disproof = is_root && reprove_avoid.is_none();
                    if root_cycle_disproof {
                        self.bounds.record_disproof(board, rem);
                    }
                    return NodeOut {
                        pn: INF,
                        dn: 0,
                        hd: !root_cycle_disproof,
                        bound: None,
                        proven_len: MateLen::UNBOUNDED_PLUS_1,
                        disproven_len: rem,
                    };
                } else {
                    let ri = settled_idx.expect("AND dn==0 must have refuting child");
                    let c = &children[ri];
                    if !c.hd {
                        if let Some((c_cap, c_need)) = c.bound_pair() {
                            let def_need = adjust_def_hand_back_and(c.mv, c.captured, c_need);
                            let dlen = c.disproven_len.add_plies(1).max(rem);
                            let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                            let (ha, hd) = if self.use_dominance {
                                (pack_hand(&c_cap), pack_hand(&def_need))
                            } else {
                                (cur_atk_bits, cur_def_bits)
                            };
                            if reprove_avoid.is_none() {
                                self.tt.store(
                                    board.board_hash,
                                    board.board_hash2,
                                    false,
                                    ha,
                                    hd,
                                    INF,
                                    0,
                                    dlen,
                                    MateLen::UNBOUNDED_PLUS_1,
                                    rem,
                                    amount,
                                    Some(c.mv),
                                    self.use_dominance,
                                );
                                if is_root {
                                    self.bounds.record_disproof(board, dlen);
                                } else if dlen.is_unbounded() || amount >= 32 {
                                    self.bounds.record_disproof_non_root(board, dlen);
                                }
                            }
                            return NodeOut {
                                pn: INF,
                                dn: 0,
                                hd: false,
                                bound: Some((ha, hd)),
                                proven_len: MateLen::UNBOUNDED_PLUS_1,
                                disproven_len: dlen,
                            };
                        }
                    }
                    if reprove_avoid.is_none() {
                        self.tt.store_move_hint(
                            board.board_hash,
                            board.board_hash2,
                            false,
                            cur_atk_bits,
                            cur_def_bits,
                            c.mv,
                        );
                    }
                    let root_cycle_disproof = is_root && reprove_avoid.is_none();
                    if root_cycle_disproof {
                        self.bounds.record_disproof(board, rem);
                    }
                    return NodeOut {
                        pn: INF,
                        dn: 0,
                        hd: !root_cycle_disproof,
                        bound: None,
                        proven_len: MateLen::UNBOUNDED_PLUS_1,
                        disproven_len: rem,
                    };
                }
            }

            if pn_n >= thpn || dn_n >= thdn {
                let mut tca_raised = false;
                if self.use_tca
                    && !expanded_any
                    && has_old_child
                    && best_i.is_some()
                    && pn_n < INF
                    && dn_n < INF
                {
                    if pn_n >= thpn && thpn < INF {
                        thpn = sat_add(pn_n, 1);
                        tca_raised = true;
                    }
                    if dn_n >= thdn && thdn < INF {
                        thdn = sat_add(dn_n, 1);
                        tca_raised = true;
                    }
                }
                if !tca_raised {
                    let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                    if reprove_avoid.is_none() {
                        self.tt.store_with_dist(
                            board.board_hash,
                            board.board_hash2,
                            is_or,
                            cur_atk_bits,
                            cur_def_bits,
                            pn_n.min(EST_CLAMP),
                            dn_n.min(EST_CLAMP),
                            MateLen::MINUS_1,
                            MateLen::UNBOUNDED_PLUS_1,
                            rem,
                            amount,
                            cur_depth,
                            last_best_mv,
                            self.use_dominance,
                        );
                    }
                    return NodeOut {
                        pn: pn_n,
                        dn: dn_n,
                        hd: loop_hd || any_child_hd,
                        bound: None,
                        proven_len: MateLen::UNBOUNDED_PLUS_1,
                        disproven_len: MateLen::MINUS_1,
                    };
                }
            }

            if best_i.is_none() {
                if !is_or && deferred_remaining > 0 {
                    let next_mv = self.move_arena[move_start + child_len];
                    let child = self.init_child(
                        board,
                        next_mv,
                        !is_or,
                        rem_c,
                        cur_atk_bits,
                        cur_def_bits,
                        reprove_avoid,
                    );
                    self.child_arena.push(child);
                    child_len += 1;
                    continue;
                }
                return NodeOut {
                    pn: pn_n,
                    dn: dn_n,
                    hd: true,
                    bound: None,
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: MateLen::MINUS_1,
                };
            }
            let best_i = best_i.unwrap();
            let second_val = if best_i == m1_idx { m2 } else { m1 };

            let (bpn, bdn) = (children[best_i].pn, children[best_i].dn);
            // 1 + ε trick (Pawlewicz & Lew, ε = 1/4): give the best child a
            // proportional cushion above `second_val` so nearly-tied children
            // do not thrash back and forth on every visit in a DAG.
            let min_bound = if second_val >= INF {
                INF
            } else {
                sat_add(sat_add(second_val, second_val >> 2), 1)
            };
            // Under max+count aggregation (`agg = max(live) + (#live - 1)`),
            // the exact threshold at which `best_i` pushes the parent aggregate
            // to `th` is `th - defer_pen - (#live - 1)`, rather than the sum
            // inversion `th - agg + child_val` which prematurely cuts off
            // children whose value is smaller than the current max.
            let (thpn_c, thdn_c) = if is_or {
                let thdn_child = if self.agg_maxcount {
                    if thdn >= INF {
                        INF
                    } else {
                        thdn.saturating_sub(agg_live_cnt.saturating_sub(1))
                    }
                } else {
                    sat_add(thdn.saturating_sub(dn_n), bdn)
                };
                let thpn_child = if self.seq_or_rem > MateLen::ZERO && rem <= self.seq_or_rem {
                    thpn
                } else {
                    thpn.min(min_bound)
                };
                (thpn_child, thdn_child)
            } else {
                let thpn_child = if self.agg_maxcount {
                    if thpn >= INF {
                        INF
                    } else {
                        thpn.saturating_sub(and_defer_pen)
                            .saturating_sub(agg_live_cnt.saturating_sub(1))
                    }
                } else {
                    sat_add(thpn.saturating_sub(pn_n), bpn)
                };
                (thpn_child, thdn.min(min_bound))
            };

            if bpn >= thpn_c || bdn >= thdn_c {
                if !is_or && deferred_remaining > 0 {
                    let next_mv = self.move_arena[move_start + child_len];
                    let child = self.init_child(
                        board,
                        next_mv,
                        !is_or,
                        rem_c,
                        cur_atk_bits,
                        cur_def_bits,
                        reprove_avoid,
                    );
                    self.child_arena.push(child);
                    child_len += 1;
                    continue;
                }
                return NodeOut {
                    pn: pn_n,
                    dn: dn_n,
                    hd: loop_hd || any_child_hd,
                    bound: None,
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: MateLen::MINUS_1,
                };
            }

            expanded_any = true;
            let mv = self.child_arena[child_start + best_i].mv;
            last_best_mv = Some(mv);
            let prev = (bpn, bdn);
            let undo = board.make_move(mv);
            let cres = self.search_node(board, !is_or, rem_c, thpn_c, thdn_c, reprove_avoid);
            board.unmake_move(mv, undo);

            if self.aborted {
                return NodeOut {
                    pn: 1,
                    dn: 1,
                    hd: false,
                    bound: None,
                    proven_len: MateLen::UNBOUNDED_PLUS_1,
                    disproven_len: MateLen::MINUS_1,
                };
            }

            let c_slot = &mut self.child_arena[child_start + best_i];
            c_slot.pn = cres.pn;
            c_slot.dn = cres.dn;
            c_slot.hd = cres.hd;
            c_slot.proven_len = cres.proven_len;
            c_slot.disproven_len = cres.disproven_len;
            if let Some((ba, bd)) = cres.bound {
                c_slot.has_bound = true;
                c_slot.bound_atk = ba;
                c_slot.bound_def = bd;
            } else {
                c_slot.has_bound = false;
            }
            if cres.pn == prev.0 && cres.dn == prev.1 {
                c_slot.reprove_blocked = true;
                loop_hd = true;
            }

            if self.use_dominance && !is_or && cres.pn == 0 {
                for j in 0..child_len {
                    if j == best_i {
                        continue;
                    }
                    let sib = &self.child_arena[child_start + j];
                    if sib.pn == 0 || sib.dn == 0 {
                        continue;
                    }
                    if let BLookupHit::Proven {
                        plen,
                        atk_need,
                        def_cap,
                        ..
                    } = self.tt.lookup_keys(
                        sib.board_hash,
                        sib.board_hash2,
                        sib.atk_bits,
                        sib.def_bits,
                        true,
                        rem_c,
                        true,
                    ) {
                        self.proof_reuse_hits += 1;
                        let sm = &mut self.child_arena[child_start + j];
                        sm.pn = 0;
                        sm.dn = INF;
                        sm.hd = false;
                        sm.has_bound = true;
                        sm.bound_atk = atk_need;
                        sm.bound_def = def_cap;
                        sm.proven_len = plen;
                    }
                }
            } else if self.use_dominance && is_or && cres.dn == 0 && !cres.hd {
                for j in 0..child_len {
                    if j == best_i {
                        continue;
                    }
                    let sib = &self.child_arena[child_start + j];
                    if sib.pn == 0 || sib.dn == 0 {
                        continue;
                    }
                    if let BLookupHit::Disproven {
                        dlen,
                        atk_cap,
                        def_need,
                        ..
                    } = self.tt.lookup_keys(
                        sib.board_hash,
                        sib.board_hash2,
                        sib.atk_bits,
                        sib.def_bits,
                        false,
                        rem_c,
                        true,
                    ) {
                        self.disproof_reuse_hits += 1;
                        let sm = &mut self.child_arena[child_start + j];
                        sm.pn = INF;
                        sm.dn = 0;
                        sm.hd = false;
                        sm.has_bound = true;
                        sm.bound_atk = atk_cap;
                        sm.bound_def = def_need;
                        sm.disproven_len = dlen;
                    }
                }
            }
        }
    }

    pub(super) fn extract_proof_dag(
        &mut self,
        board: &Board,
        rem: MateLen,
    ) -> Result<Option<ProofDag>, StopReason> {
        let mut dag = ProofDag::new();
        let mut memo: HashMap<BoardCoreKey, Vec<(ProofId, usize, StrictHandEnvelope)>> =
            HashMap::new();
        let mut exact_memo: HashMap<ExactBoardKey, (ProofId, usize, StrictHandEnvelope)> =
            HashMap::new();
        let mut subdag_maps: HashMap<usize, HashMap<ProofId, ProofId>> = HashMap::new();
        let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
        let mut work = board.clone();
        let root_opt = self.extract_rec(
            &mut work,
            true,
            rem,
            &mut dag,
            &mut memo,
            &mut exact_memo,
            &mut subdag_maps,
            &mut on_stack,
        )?;
        match root_opt {
            Some((root_pid, _, _)) => {
                dag.set_root(root_pid);
                Ok(Some(dag))
            }
            None => Ok(None),
        }
    }

    fn ordered_or_proof_candidates(&self, board: &mut Board, rem: MateLen) -> Vec<Move> {
        let mut checks = MoveList::new();
        checking_moves_into(board, &mut checks);
        let cur_atk = pack_hand(board.hand(self.attacker_color));
        let cur_def = pack_hand(board.hand(self.attacker_color.opp()));
        let hint_mv = match self.tt.lookup_keys(
            board.board_hash,
            board.board_hash2,
            cur_atk,
            cur_def,
            true,
            rem,
            self.use_dominance,
        ) {
            BLookupHit::Proven { best_mv, .. }
            | BLookupHit::Exact { best_mv, .. }
            | BLookupHit::Hint { best_mv } => best_mv,
            _ => None,
        };
        let rem_c = rem.sub_plies(1);
        let mut mated_cands = Vec::new();
        let mut tt_proven_cands: Vec<(MateLen, Move)> = Vec::new();
        for &mv in checks.as_slice() {
            let undo = board.make_move(mv);
            let mated = !any_evasion(board);
            let tt_plen = if !mated {
                let ca = pack_hand(board.hand(self.attacker_color));
                let cd = pack_hand(board.hand(self.attacker_color.opp()));
                match self.tt.lookup_keys(
                    board.board_hash,
                    board.board_hash2,
                    ca,
                    cd,
                    false,
                    rem_c,
                    self.use_dominance,
                ) {
                    BLookupHit::Proven { plen, .. } => Some(plen),
                    _ => None,
                }
            } else {
                None
            };
            board.unmake_move(mv, undo);
            if mated {
                mated_cands.push(mv);
            } else if let Some(plen) = tt_plen {
                tt_proven_cands.push((plen, mv));
            }
        }
        tt_proven_cands.sort_unstable_by_key(|&(len, _)| len);
        let mut out = Vec::with_capacity(mated_cands.len() + tt_proven_cands.len() + 1);
        if let Some(h) = hint_mv {
            if mated_cands.contains(&h) || tt_proven_cands.iter().any(|&(_, m)| m == h) {
                out.push(h);
            }
        }
        for m in mated_cands {
            if !out.contains(&m) {
                out.push(m);
            }
        }
        for (_, m) in tt_proven_cands {
            if !out.contains(&m) {
                out.push(m);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_rec(
        &mut self,
        board: &mut Board,
        is_or: bool,
        rem: MateLen,
        dag: &mut ProofDag,
        memo: &mut HashMap<BoardCoreKey, Vec<(ProofId, usize, StrictHandEnvelope)>>,
        exact_memo: &mut HashMap<ExactBoardKey, (ProofId, usize, StrictHandEnvelope)>,
        subdag_maps: &mut HashMap<usize, HashMap<ProofId, ProofId>>,
        on_stack: &mut HashSet<ExactBoardKey>,
    ) -> Result<Option<(ProofId, usize, StrictHandEnvelope)>, StopReason> {
        self.ctl.step()?;
        let use_env =
            hands_within_standard_bounds(board) && board.king_sq(self.attacker_color).is_none();
        let core_key = BoardCoreKey::from_board(board);
        let key = ExactBoardKey::from_board(board);
        if use_env {
            let cur_atk = pack_hand(board.hand(self.attacker_color));
            let cur_def = pack_hand(board.hand(self.attacker_color.opp()));
            if let Some(entries) = memo.get(&core_key) {
                for &(pid, plies, env) in entries {
                    if MateLen::from_plies(plies) <= rem && env.covers(cur_atk, cur_def) {
                        return Ok(Some((pid, plies, env)));
                    }
                }
            }
        }
        if let Some(&(pid, plies, env)) = exact_memo.get(&key) {
            if MateLen::from_plies(plies) <= rem {
                return Ok(Some((pid, plies, env)));
            }
        }
        if !on_stack.insert(key) {
            return Ok(None);
        }

        let rem_c = rem.sub_plies(1);
        let out: Result<Option<(ProofId, usize, StrictHandEnvelope)>, StopReason> = if !is_or {
            if is_mated(board) {
                Ok(Some((
                    ProofDag::MATED_ID,
                    0,
                    StrictHandEnvelope::for_mated(board, self.attacker_color),
                )))
            } else if rem <= MateLen::ZERO {
                Ok(None)
            } else {
                let mut evs = MoveList::new();
                let mut inter = MoveList::new();
                evasion_moves_into(board, &mut evs, &mut inter);
                for &mv in inter.as_slice() {
                    evs.push(mv);
                }
                if evs.is_empty() {
                    Ok(Some((
                        ProofDag::MATED_ID,
                        0,
                        StrictHandEnvelope::for_mated(board, self.attacker_color),
                    )))
                } else {
                    let mut replies = Vec::with_capacity(evs.len());
                    let mut envs_buf: Vec<(Move, Option<Piece>, StrictHandEnvelope)> =
                        Vec::with_capacity(evs.len());
                    let mut max_sub = 0usize;
                    let mut all_ok = true;
                    for &mv in evs.as_slice() {
                        let captured = if mv.from.is_some() {
                            board.squares[mv.to as usize]
                        } else {
                            None
                        };
                        let undo = board.make_move(mv);
                        let sub = self.extract_rec(
                            board,
                            true,
                            rem_c,
                            dag,
                            memo,
                            exact_memo,
                            subdag_maps,
                            on_stack,
                        );
                        board.unmake_move(mv, undo);
                        match sub? {
                            Some((cid, cp, cenv)) => {
                                if cp > max_sub {
                                    max_sub = cp;
                                }
                                replies.push((mv, cid));
                                envs_buf.push((mv, captured, cenv));
                            }
                            None => {
                                all_ok = false;
                                break;
                            }
                        }
                    }
                    if all_ok {
                        let env =
                            StrictHandEnvelope::for_defend(board, self.attacker_color, &envs_buf);
                        Ok(Some((dag.add_defend(replies), 1 + max_sub, env)))
                    } else {
                        Ok(None)
                    }
                }
            }
        } else if rem <= MateLen::ZERO {
            Ok(None)
        } else {
            let mut found = None;
            if self.use_guidance {
                if let Some(ip) = self.bounds.proofs.get(&key) {
                    if MateLen::from_plies(ip.exact_plies) <= rem {
                        let src = Arc::clone(&ip.dag);
                        let src_id = ip.proof_id;
                        let exact_plies = ip.exact_plies;
                        let map = subdag_maps.entry(Arc::as_ptr(&src) as usize).or_default();
                        let mut lv = HashSet::new();
                        if let Some(pid) =
                            copy_subdag_into(&src, src_id, dag, map, &mut lv, self.ctl)?
                        {
                            let env = StrictHandEnvelope::exact(board, self.attacker_color);
                            found = Some((pid, exact_plies, env));
                        }
                    }
                }
            }
            if found.is_none() {
                for mv in self.ordered_or_proof_candidates(board, rem) {
                    let undo = board.make_move(mv);
                    let sub = self.extract_rec(
                        board,
                        false,
                        rem_c,
                        dag,
                        memo,
                        exact_memo,
                        subdag_maps,
                        on_stack,
                    );
                    board.unmake_move(mv, undo);
                    if let Some((cid, cp, cenv)) = sub? {
                        let env =
                            StrictHandEnvelope::for_attack(board, self.attacker_color, mv, cenv);
                        found = Some((dag.add_attack(mv, cid), 1 + cp, env));
                        break;
                    }
                }
            }
            if found.is_none() {
                let saved_path = std::mem::take(&mut self.path);
                let saved_path_counts = std::mem::replace(&mut self.path_counts, [0u16; 256]);
                self.aborted = false;
                self.stop_reason = None;
                let res = self.search_node(board, true, rem, INF, INF, Some(on_stack));
                self.path = saved_path;
                self.path_counts = saved_path_counts;
                if let Some(r) = self.stop_reason {
                    on_stack.remove(&key);
                    return Err(r);
                }
                if res.pn == 0 {
                    for mv in self.ordered_or_proof_candidates(board, rem) {
                        let undo = board.make_move(mv);
                        let sub = self.extract_rec(
                            board,
                            false,
                            rem_c,
                            dag,
                            memo,
                            exact_memo,
                            subdag_maps,
                            on_stack,
                        );
                        board.unmake_move(mv, undo);
                        if let Some((cid, cp, cenv)) = sub? {
                            let env = StrictHandEnvelope::for_attack(
                                board,
                                self.attacker_color,
                                mv,
                                cenv,
                            );
                            found = Some((dag.add_attack(mv, cid), 1 + cp, env));
                            break;
                        }
                    }
                }
            }
            Ok(found)
        };

        on_stack.remove(&key);
        if let Ok(Some(entry)) = out {
            if use_env {
                let slot = memo.entry(core_key).or_default();
                if slot.len() < 16 {
                    slot.push(entry);
                } else {
                    exact_memo.insert(key, entry);
                }
            } else {
                exact_memo.insert(key, entry);
            }
        }
        out
    }
}

impl BoundedTt {
    /// Extract a finite-horizon [`BoundedDisproofCertificate`] certifying
    /// `¬StrictMate(root, max_plies)` using this TT as move-ordering guidance
    /// only. Extraction success proves nothing by itself: callers MUST pass
    /// the returned certificate through [`verify_bounded_disproof_certificate`]
    /// before promoting a result to [`ShortestOutcome::ExactMinimal`].
    pub(super) fn extract_bounded_disproof_certificate(
        &mut self,
        root: &Board,
        attacker: Color,
        bounds: &mut SharedBounds,
        max_plies: usize,
        ctl: &mut Control,
    ) -> Result<Option<BoundedDisproofCertificate>, StopReason> {
        if root.turn != attacker || max_plies > MAX_BOUNDED_CERT_DEPTH {
            return Ok(None);
        }
        if max_plies == 0 {
            return Ok(Some(BoundedDisproofCertificate {
                attacker,
                max_plies: 0,
                choices: HashMap::new(),
            }));
        }
        let mut choices: HashMap<BoardCoreKey, Vec<(u16, u32, u32, Move)>> = HashMap::new();
        let mut or_ok: HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>> = HashMap::new();
        let mut and_ok: HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>> = HashMap::new();
        let mut or_ok_exact: HashMap<ExactBoardKey, u16> = HashMap::new();
        let mut and_ok_exact: HashMap<ExactBoardKey, u16> = HashMap::new();
        let mut or_fail: HashMap<ExactBoardKey, u16> = HashMap::new();
        let mut and_fail: HashMap<ExactBoardKey, u16> = HashMap::new();
        let mut work = root.clone();
        let env_opt = self.extract_disproof_cert_rec(
            &mut work,
            true,
            max_plies as u16,
            attacker,
            bounds,
            &mut choices,
            &mut or_ok,
            &mut and_ok,
            &mut or_ok_exact,
            &mut and_ok_exact,
            &mut or_fail,
            &mut and_fail,
            ctl,
        )?;
        if env_opt.is_some() {
            Ok(Some(BoundedDisproofCertificate {
                attacker,
                max_plies,
                choices,
            }))
        } else {
            Ok(None)
        }
    }

    #[inline]
    fn record_choice(
        choices: &mut HashMap<BoardCoreKey, Vec<(u16, u32, u32, Move)>>,
        core_key: BoardCoreKey,
        rem: u16,
        env: DisproofHandEnvelope,
        mv: Move,
        use_env: bool,
    ) {
        let slot = choices.entry(core_key).or_default();
        if use_env {
            for &(r, h_atk, h_def, m) in slot.iter() {
                if m == mv
                    && r >= rem
                    && hand_geq(h_atk, env.atk_cap)
                    && hand_geq(env.def_need, h_def)
                {
                    return;
                }
            }
            slot.retain(|&(r, h_atk, h_def, m)| {
                !(m == mv
                    && rem >= r
                    && hand_geq(env.atk_cap, h_atk)
                    && hand_geq(h_def, env.def_need))
            });
            slot.push((rem, env.atk_cap, env.def_need, mv));
        } else {
            if let Some(existing) = slot
                .iter_mut()
                .find(|&&mut (_, h_atk, h_def, _)| h_atk == env.atk_cap && h_def == env.def_need)
            {
                if rem >= existing.0 {
                    *existing = (rem, env.atk_cap, env.def_need, mv);
                }
                return;
            }
            slot.push((rem, env.atk_cap, env.def_need, mv));
        }
    }

    /// Direct 1-ply OR disproof check (no hash-map allocation/storage).
    fn check_rem1_or_disproof(board: &mut Board, attacker: Color) -> Option<DisproofHandEnvelope> {
        let checks = checking_moves(board);
        let mut envs_buf: Vec<(Move, Option<Piece>, DisproofHandEnvelope)> =
            Vec::with_capacity(checks.len());
        for mv in checks {
            let captured = if mv.from.is_some() {
                board.squares[mv.to as usize]
            } else {
                None
            };
            let undo = board.make_move(mv);
            let (real, inter) = crate::movegen::evasion_moves(board);
            if real.is_empty() && inter.is_empty() {
                board.unmake_move(mv, undo);
                return None;
            }
            let cenv = DisproofHandEnvelope::for_and_leaf(board, attacker, &real, &inter);
            board.unmake_move(mv, undo);
            envs_buf.push((mv, captured, cenv));
        }
        Some(DisproofHandEnvelope::for_or(board, attacker, &envs_buf))
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_disproof_cert_rec(
        &mut self,
        board: &mut Board,
        is_or: bool,
        rem: u16,
        attacker: Color,
        bounds: &mut SharedBounds,
        choices: &mut HashMap<BoardCoreKey, Vec<(u16, u32, u32, Move)>>,
        or_ok: &mut HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>>,
        and_ok: &mut HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>>,
        or_ok_exact: &mut HashMap<ExactBoardKey, u16>,
        and_ok_exact: &mut HashMap<ExactBoardKey, u16>,
        or_fail: &mut HashMap<ExactBoardKey, u16>,
        and_fail: &mut HashMap<ExactBoardKey, u16>,
        ctl: &mut Control,
    ) -> Result<Option<DisproofHandEnvelope>, StopReason> {
        ctl.step()?;
        let core_sz = std::mem::size_of::<BoardCoreKey>() + 64;
        let exact_sz = std::mem::size_of::<ExactBoardKey>() + std::mem::size_of::<u16>();
        let mem_bytes = (choices.len() + or_ok.len() + and_ok.len())
            .saturating_mul(core_sz)
            .saturating_add(
                (or_ok_exact.len() + and_ok_exact.len() + or_fail.len() + and_fail.len())
                    .saturating_mul(exact_sz),
            );
        ctl.check_memory(mem_bytes)?;

        let use_dominance = bounds.use_dominance();
        let use_env = hands_within_standard_bounds(board) && board.king_sq(attacker).is_none();

        if is_or {
            if rem == 0 {
                return Ok(Some(DisproofHandEnvelope::for_rem_zero(board, attacker)));
            }
            if board.turn != attacker {
                return Ok(None);
            }
            if rem == 1 {
                return Ok(Self::check_rem1_or_disproof(board, attacker));
            }
            let core_key = BoardCoreKey::from_board(board);
            let exact_key = ExactBoardKey::from_board(board);
            let cur_atk = pack_hand(board.hand(attacker));
            let cur_def = pack_hand(board.hand(attacker.opp()));
            if let Some(env) = disproof_env_lookup(
                &core_key,
                &exact_key,
                cur_atk,
                cur_def,
                rem,
                use_env,
                or_ok,
                or_ok_exact,
            ) {
                return Ok(Some(env));
            }
            if or_fail.get(&exact_key).is_some_and(|&r| r <= rem) {
                return Ok(None);
            }
            let mut checks = checking_moves(board);
            // Move ordering at OR nodes (guidance only): try any TT-proven
            // checking move first so wrong defender choices fail fast instead
            // of expanding large disproven subtrees before discovering a mate.
            if rem >= 3 && checks.len() > 1 {
                let mut proven_idx: Option<usize> = None;
                if let BLookupHit::Proven {
                    best_mv: Some(pmv), ..
                } = self.lookup_keys(
                    board.board_hash,
                    board.board_hash2,
                    cur_atk,
                    cur_def,
                    true,
                    MateLen::from_plies(usize::from(rem)),
                    use_dominance,
                ) {
                    proven_idx = checks.iter().position(|&m| m == pmv);
                }
                if proven_idx.is_none() {
                    let rem_c_ml = MateLen::from_plies(usize::from(rem - 1));
                    for (idx, &mv) in checks.iter().enumerate() {
                        let undo = board.make_move(mv);
                        let ca = pack_hand(board.hand(attacker));
                        let cd = pack_hand(board.hand(attacker.opp()));
                        let is_proven = matches!(
                            self.lookup_keys(
                                board.board_hash,
                                board.board_hash2,
                                ca,
                                cd,
                                false,
                                rem_c_ml,
                                use_dominance,
                            ),
                            BLookupHit::Proven { .. }
                        );
                        board.unmake_move(mv, undo);
                        if is_proven {
                            proven_idx = Some(idx);
                            break;
                        }
                    }
                }
                if let Some(idx) = proven_idx {
                    if idx != 0 {
                        checks.swap(0, idx);
                    }
                }
            }
            let mut envs_buf: Vec<(Move, Option<Piece>, DisproofHandEnvelope)> =
                Vec::with_capacity(checks.len());
            for mv in checks {
                let captured = if mv.from.is_some() {
                    board.squares[mv.to as usize]
                } else {
                    None
                };
                let undo = board.make_move(mv);
                let sub = self.extract_disproof_cert_rec(
                    board,
                    false,
                    rem - 1,
                    attacker,
                    bounds,
                    choices,
                    or_ok,
                    and_ok,
                    or_ok_exact,
                    and_ok_exact,
                    or_fail,
                    and_fail,
                    ctl,
                );
                board.unmake_move(mv, undo);
                match sub? {
                    Some(cenv) => envs_buf.push((mv, captured, cenv)),
                    None => {
                        or_fail
                            .entry(exact_key)
                            .and_modify(|r| *r = (*r).min(rem))
                            .or_insert(rem);
                        return Ok(None);
                    }
                }
            }
            let env = DisproofHandEnvelope::for_or(board, attacker, &envs_buf);
            disproof_env_store(core_key, exact_key, rem, env, use_env, or_ok, or_ok_exact);
            Ok(Some(env))
        } else {
            if board.turn == attacker {
                return Ok(None);
            }
            let (real, inter) = crate::movegen::evasion_moves(board);
            if rem <= 1 {
                if real.is_empty() && inter.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(DisproofHandEnvelope::for_and_leaf(
                    board, attacker, &real, &inter,
                )));
            }
            let core_key = BoardCoreKey::from_board(board);
            let exact_key = ExactBoardKey::from_board(board);
            let cur_atk = pack_hand(board.hand(attacker));
            let cur_def = pack_hand(board.hand(attacker.opp()));
            if let Some(env) = disproof_env_lookup(
                &core_key,
                &exact_key,
                cur_atk,
                cur_def,
                rem,
                use_env,
                and_ok,
                and_ok_exact,
            ) {
                return Ok(Some(env));
            }
            if and_fail.get(&exact_key).is_some_and(|&r| r <= rem) {
                return Ok(None);
            }
            if real.is_empty() && inter.is_empty() {
                and_fail
                    .entry(exact_key)
                    .and_modify(|r| *r = (*r).min(rem))
                    .or_insert(rem);
                return Ok(None);
            }

            // Fast path for rem == 2 AND leaf (child of check_three_ply_mate):
            // verify directly without bloating `choices` or `and_ok`, matching
            // `verify_bounded_disproof_rec`'s 2-ply leaf rule.
            if rem == 2 {
                for &mv in real.iter().chain(inter.iter()) {
                    let captured = if mv.from.is_some() {
                        board.squares[mv.to as usize]
                    } else {
                        None
                    };
                    let undo = board.make_move(mv);
                    let cenv_opt = verify_rem1_or_disproof(board, attacker);
                    board.unmake_move(mv, undo);
                    if let Some(cenv) = cenv_opt {
                        return Ok(Some(DisproofHandEnvelope::for_and_choice(
                            board, attacker, mv, captured, cenv,
                        )));
                    }
                }
                return Ok(None);
            }

            // Tier 0 fast path: try TT-recorded refutation move immediately.
            let and_hit = self.lookup_keys(
                board.board_hash,
                board.board_hash2,
                cur_atk,
                cur_def,
                false,
                MateLen::from_plies(usize::from(rem)),
                use_dominance,
            );
            let and_already_disproven = matches!(and_hit, BLookupHit::Disproven { .. });
            let mut tt_hint_mv = match and_hit {
                BLookupHit::Disproven { best_mv, .. }
                | BLookupHit::Exact { best_mv, .. }
                | BLookupHit::Hint { best_mv } => best_mv,
                _ => None,
            };

            // If TT has no refutation move hint and no disproof entry at this
            // deep AND node (e.g. evicted or unexplored subtree), run a small
            // bounded df-pn probe to populate a refutation hint or fail fast.
            // Soundness is unaffected because the final certificate is
            // independently verified without consulting the TT.
            if tt_hint_mv.is_none() && !and_already_disproven {
                let mut sub_ctl = ctl.sub_budget(50_000);
                let res = {
                    let mut solver = BoundedTtDfpn::new(self, bounds, false, &mut sub_ctl);
                    solver.solve(board, false, MateLen::from_plies(usize::from(rem)))
                };
                ctl.absorb_child(&sub_ctl);
                if let Some(r) = ctl.stop_reason() {
                    return Err(r);
                }
                if res.pn == 0 {
                    and_fail
                        .entry(exact_key)
                        .and_modify(|r| *r = (*r).min(rem))
                        .or_insert(rem);
                    return Ok(None);
                }
                if res.dn == 0 {
                    tt_hint_mv = match self.lookup_keys(
                        board.board_hash,
                        board.board_hash2,
                        cur_atk,
                        cur_def,
                        false,
                        MateLen::from_plies(usize::from(rem)),
                        use_dominance,
                    ) {
                        BLookupHit::Disproven { best_mv, .. }
                        | BLookupHit::Exact { best_mv, .. }
                        | BLookupHit::Hint { best_mv } => best_mv,
                        _ => None,
                    };
                }
            }

            let rem_c = rem - 1;
            if let Some(hmv) = tt_hint_mv {
                if real.contains(&hmv) || inter.contains(&hmv) {
                    let captured = if hmv.from.is_some() {
                        board.squares[hmv.to as usize]
                    } else {
                        None
                    };
                    let undo = board.make_move(hmv);
                    let sub = self.extract_disproof_cert_rec(
                        board,
                        true,
                        rem_c,
                        attacker,
                        bounds,
                        choices,
                        or_ok,
                        and_ok,
                        or_ok_exact,
                        and_ok_exact,
                        or_fail,
                        and_fail,
                        ctl,
                    );
                    board.unmake_move(hmv, undo);
                    if let Some(cenv) = sub? {
                        let env = DisproofHandEnvelope::for_and_choice(
                            board, attacker, hmv, captured, cenv,
                        );
                        Self::record_choice(choices, core_key, rem, env, hmv, use_env);
                        disproof_env_store(
                            core_key,
                            exact_key,
                            rem,
                            env,
                            use_env,
                            and_ok,
                            and_ok_exact,
                        );
                        return Ok(Some(env));
                    }
                }
            }

            // Score remaining evasions using memo + TT guidance only.
            let rem_c_ml = MateLen::from_plies(usize::from(rem_c));
            let mut scored: Vec<(u8, Move)> = Vec::with_capacity(real.len() + inter.len());
            for &mv in real.iter().chain(inter.iter()) {
                if tt_hint_mv == Some(mv) {
                    continue;
                }
                let captured = if mv.from.is_some() {
                    board.squares[mv.to as usize]
                } else {
                    None
                };
                let undo = board.make_move(mv);
                let c_core = BoardCoreKey::from_board(board);
                let c_exact = ExactBoardKey::from_board(board);
                let ca = pack_hand(board.hand(attacker));
                let cd = pack_hand(board.hand(attacker.opp()));
                let c_use_env =
                    hands_within_standard_bounds(board) && board.king_sq(attacker).is_none();
                if let Some(cenv) = disproof_env_lookup(
                    &c_core,
                    &c_exact,
                    ca,
                    cd,
                    rem_c,
                    c_use_env,
                    or_ok,
                    or_ok_exact,
                ) {
                    board.unmake_move(mv, undo);
                    let env =
                        DisproofHandEnvelope::for_and_choice(board, attacker, mv, captured, cenv);
                    Self::record_choice(choices, core_key, rem, env, mv, use_env);
                    disproof_env_store(
                        core_key,
                        exact_key,
                        rem,
                        env,
                        use_env,
                        and_ok,
                        and_ok_exact,
                    );
                    return Ok(Some(env));
                }
                let skip = or_fail.get(&c_exact).is_some_and(|&r| r <= rem_c);
                let tier = if skip {
                    u8::MAX
                } else {
                    match self.lookup_keys(
                        board.board_hash,
                        board.board_hash2,
                        ca,
                        cd,
                        true,
                        rem_c_ml,
                        use_dominance,
                    ) {
                        BLookupHit::Disproven { .. } => 1u8,
                        BLookupHit::Proven { .. } => 4u8,
                        _ if mv.from.is_some() => 2u8,
                        _ => 3u8,
                    }
                };
                board.unmake_move(mv, undo);
                if tier != u8::MAX {
                    scored.push((tier, mv));
                }
            }
            scored.sort_by_key(|&(tier, _)| tier);
            let mut deferred: Vec<Move> = Vec::new();
            for (tier, mv) in scored {
                let captured = if mv.from.is_some() {
                    board.squares[mv.to as usize]
                } else {
                    None
                };
                let undo = board.make_move(mv);
                if tier >= 2 {
                    let c_exact = ExactBoardKey::from_board(board);
                    let mut sub_ctl = ctl.sub_budget(50_000);
                    let res = {
                        let mut solver = BoundedTtDfpn::new(self, bounds, false, &mut sub_ctl);
                        solver.solve(board, true, rem_c_ml)
                    };
                    ctl.absorb_child(&sub_ctl);
                    if let Some(r) = ctl.stop_reason() {
                        board.unmake_move(mv, undo);
                        return Err(r);
                    }
                    if res.pn == 0 {
                        or_fail
                            .entry(c_exact)
                            .and_modify(|r| *r = (*r).min(rem_c))
                            .or_insert(rem_c);
                        board.unmake_move(mv, undo);
                        continue;
                    }
                    if res.dn != 0 {
                        board.unmake_move(mv, undo);
                        deferred.push(mv);
                        continue;
                    }
                }
                let sub = self.extract_disproof_cert_rec(
                    board,
                    true,
                    rem_c,
                    attacker,
                    bounds,
                    choices,
                    or_ok,
                    and_ok,
                    or_ok_exact,
                    and_ok_exact,
                    or_fail,
                    and_fail,
                    ctl,
                );
                board.unmake_move(mv, undo);
                if let Some(cenv) = sub? {
                    let env =
                        DisproofHandEnvelope::for_and_choice(board, attacker, mv, captured, cenv);
                    Self::record_choice(choices, core_key, rem, env, mv, use_env);
                    disproof_env_store(
                        core_key,
                        exact_key,
                        rem,
                        env,
                        use_env,
                        and_ok,
                        and_ok_exact,
                    );
                    return Ok(Some(env));
                }
            }
            for mv in deferred {
                let captured = if mv.from.is_some() {
                    board.squares[mv.to as usize]
                } else {
                    None
                };
                let undo = board.make_move(mv);
                let sub = self.extract_disproof_cert_rec(
                    board,
                    true,
                    rem_c,
                    attacker,
                    bounds,
                    choices,
                    or_ok,
                    and_ok,
                    or_ok_exact,
                    and_ok_exact,
                    or_fail,
                    and_fail,
                    ctl,
                );
                board.unmake_move(mv, undo);
                if let Some(cenv) = sub? {
                    let env =
                        DisproofHandEnvelope::for_and_choice(board, attacker, mv, captured, cenv);
                    Self::record_choice(choices, core_key, rem, env, mv, use_env);
                    disproof_env_store(
                        core_key,
                        exact_key,
                        rem,
                        env,
                        use_env,
                        and_ok,
                        and_ok_exact,
                    );
                    return Ok(Some(env));
                }
            }
            and_fail
                .entry(exact_key)
                .and_modify(|r| *r = (*r).min(rem))
                .or_insert(rem);
            Ok(None)
        }
    }
}

pub(super) fn seed_bounds_into_tt(bounds: &SharedBounds, tt: &mut BoundedTt, use_guidance: bool) {
    let attacker = bounds.attacker();
    let use_dom = bounds.use_dominance();
    let split_hands = |k: &ExactBoardKey| -> (u32, u32) {
        let (atk, def) = if attacker == Color::Black {
            (k.hand_black(), k.hand_white())
        } else {
            (k.hand_white(), k.hand_black())
        };
        (pack_hand(atk), pack_hand(def))
    };
    // Deterministic insertion order, same as the proof seeding below:
    // HashMap iteration order must not decide which entries win TT
    // cluster replacement (Codex review P2-2 on the z045 fix).
    let mut entries: Vec<_> = bounds
        .entries
        .iter()
        .map(|(k, e)| ((k.board_hashes(), *k.hand_black(), *k.hand_white()), k, e))
        .collect();
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.position_cmp(b.1)));
    for (_, k, e) in entries {
        if e.disproven_len > MateLen::MINUS_1 {
            let (bh1, bh2) = k.board_hashes();
            let (ha, hd) = split_hands(k);
            tt.store(
                bh1,
                bh2,
                k.turn() == attacker,
                ha,
                hd,
                INF,
                0,
                e.disproven_len,
                MateLen::UNBOUNDED_PLUS_1,
                MateLen::MINUS_1,
                1,
                None,
                use_dom,
            );
        }
    }
    // Method A: certified unbounded disproofs transferred verbatim
    // from the proof TT. Same store shape as the `SharedBounds`
    // disproof entries above (`disproven_len = UNBOUNDED`, never
    // widened); the hand bounds are already attacker-relative,
    // exactly as the proof TT stored them.
    for f in bounds.transferred_disproofs() {
        tt.store(
            f.key_lo,
            f.key_hi,
            f.is_or,
            f.hand_atk,
            f.hand_def,
            INF,
            0,
            MateLen::UNBOUNDED,
            MateLen::UNBOUNDED_PLUS_1,
            MateLen::MINUS_1,
            1,
            f.best_mv,
            use_dom,
        );
    }
    if use_guidance {
        // Deterministic insertion order keeps replacement and move guidance stable.
        let mut proofs: Vec<_> = bounds
            .proofs
            .iter()
            .map(|(k, ip)| ((k.board_hashes(), *k.hand_black(), *k.hand_white()), k, ip))
            .collect();
        proofs.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.position_cmp(b.1)));
        for (_, k, ip) in proofs {
            let plen = MateLen::from_plies(ip.exact_plies);
            if !plen.is_unbounded() {
                let (bh1, bh2) = k.board_hashes();
                let (ha, hd) = split_hands(k);
                tt.store(
                    bh1,
                    bh2,
                    k.turn() == attacker,
                    ha,
                    hd,
                    0,
                    INF,
                    MateLen::MINUS_1,
                    plen,
                    MateLen::UNBOUNDED_PLUS_1,
                    1,
                    ip.attack_move,
                    use_dom,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_cluster_count_bounds_oversized_requests() {
        // Regression: `RT_MIN_TT_CLUSTERS=2^63` (i64::MAX + 1) used to pass the
        // power-of-two filter in `min_tt_clusters` and panic with
        // "capacity overflow" on `vec![BCluster::default(); 2^63]`.
        assert_eq!(clamp_cluster_count(1 << 63), MAX_TT_CLUSTERS);
        assert_eq!(clamp_cluster_count(usize::MAX), MAX_TT_CLUSTERS);
        assert_eq!(clamp_cluster_count(MAX_TT_CLUSTERS), MAX_TT_CLUSTERS);
        assert_eq!(clamp_cluster_count(MAX_TT_CLUSTERS + 1), MAX_TT_CLUSTERS);
        assert_eq!(clamp_cluster_count(0), 64);
        assert_eq!(clamp_cluster_count(1), 64);
        assert_eq!(clamp_cluster_count(64), 64);
        assert_eq!(clamp_cluster_count(65), 128);
        assert_eq!(clamp_cluster_count(100), 128);
    }

    #[test]
    fn seed_bounds_into_tt_is_insertion_order_independent() {
        // Regression (z045 determinism, Codex P2-1/P2-2): seeding must not
        // depend on the insertion order of `SharedBounds` entries/proofs
        // (HashMap iteration order differs between maps/processes). Two
        // bounds populated in opposite orders must produce byte-identical
        // TT clusters, including cluster-replacement outcomes at the
        // minimum cluster count.
        const SFENS: [&str; 50] = [
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            "9/9/3p2+P2/5l3/4+p1s2/2B1k4/2S3+R2/2p6/9 b RNb4g2s3n3l14p 1",
            "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
            "2l6/3RS4/B1nSp4/3k1+p3/9/1s2P4/9/9/9 b RSb4g3n3l15p 1",
            "9/9/6l2/5p3/3+pp4/4k4/3R5/9/4B4 b RBG3g4s4n3l15p 1",
            "9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1",
            "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
            "9/9/4n4/2l6/+P3+B4/2k1S4/1+b7/9/1+p7 b RGLr3g3s3n2l16p 1",
            "9/9/4+bSl2/9/4ks3/2+R6/5R3/9/9 b 2SNb4g3n3l18p 1",
            "9/9/7R1/4ppk2/5gB1b/4P4/6L2/6r2/9 b GN2g4s3n3l15p 1",
            "9/9/3l5/2+r6/9/1S1Pk+pB+R1/1p4N2/1+B3G+p2/9 b SL3g2s3n2l14p 1",
            "3+P2+b2/1ppP5/2k6/+P2s5/+p3N4/3pN4/5s3/9/9 b RB2N2Lr4g2s2l11p 1",
            "1R+b6/4+b4/5l3/+p3S4/2kL3+R1/1L6K/2NS5/9/2L6 b 4g2s3n17p 1",
            "7pb/5p1k1/5n3/7g1/6PGp/9/9/9/9 b RBGNrg4s2n4l14p 1",
            "9/9/9/3p5/6P2/2nG2+r2/4k4/2S4B1/5L3 b BGNLr2g3s2n2l16p 1",
            "9/9/9/9/1S7/1N2P1n2/+pl1ks4/1s7/1P2+B4 b 2RGSb3g2n3l15p 1",
            "9/9/7n1/9/5+rB1p/8k/8s/5S3/6L2 b BG2N3Lr3g2sn17p 1",
            "4+R1l2/9/4lk1p+B/6N2/8+P/3+B5/4N4/9/9 b r4g4s2n2l16p 1",
            "9/2+Rgl+bS2/4k4/3nbL3/4K4/2NrLPN2/9/9/9 b N3g3sl17p 1",
            "9/7kp/5gs2/9/8N/9/9/9/9 b 2R2B3g3s3n4l17p 1",
            "9/9/9/6+P2/1R5+bn/6P2/4g1B2/6k2/4PL1Ls b R2Gg3s3n2l15p 1",
            "5+B3/2kSp4/1p1N1+rP2/9/3+R5/3+p5/9/9/9 b GNb3g3s2n4l14p 1",
            "8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1",
            "8S/4B1sR1/6ppk/8p/9/7g1/9/9/9 b B2SNr3g3n4l15p 1",
            "6+bnl/4nB1kp/5P3/7N1/6+p1L/9/9/9/9 b R2Gr2g4sn2l15p 1",
            "5b+P2/5+B2k/9/9/6P2/7r1/9/9/9 b RGSP3g3s4n4l15p 1",
            "4lg1+B1/5+P3/3+P2s2/9/5kl2/9/3S3+R1/9/9 b RNb3g2s3n2l16p 1",
            "5+b3/5+B3/9/Sg7/p2+P5/S1k2r3/3L1G3/3S2+r2/1N1G5 b gs3n3l16p 1",
            "7r1/9/9/9/8k/9/9/9/7R1 b BG2Pb3g4s4n4l16p 1",
            "9/9/3+p5/3LkL3/3+p5/3LN+B3/9/9/9 b 2G2N2rb2g4snl16p 1",
            "9/9/8B/6+R2/5S3/9/6Sp1/2+p3k1N/4P+r1s+p b BL4gs3n3l14p 1",
            "9/9/5Pl1n/3n3l+R/5Bk2/9/2+p2+b2P/4N2P1/2+p6 b R2GSL2g3snl13p 1",
            "9/9/9/6S2/6pn1/8+p/5+bk1S/4+Rp3/5+b2G b 2G2Nrg2sn4l15p 1",
            "9/9/9/4+P4/5S3/1K1k1s+b2/1B2r+R3/2g2g3/4sS3 b 4N4L2g17p 1",
            "9/9/6p2/3s3n1/6Sn1/4k4/+RB4+p2/2pS5/4G+Bs2 b 2Nr3g4l15p 1",
            "4n4/9/5R3/3+R+P4/3p1Bp2/5k1+p1/9/1+B+PP5/6N2 b 2L4g4s2n2l12p 1",
            "2n6/1P7/+P1sn5/S1k6/p8/N2+R5/P8/1+r6B/4b4 b 4L4g2sn14p 1",
            "9/4nl3/1p5S1/9/2Bk2s2/5P3/9/1BR6/9 b G2Nr3g2sn3l16p 1",
            "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
            "6knl/4+B4/5S1pp/7+b1/7P1/8N/9/9/9 b SL2r4g2s2n2l15p 1",
            "9/9/9/9/5R2p/5G1kB/6+b1n/6L+s1/7L1 b 3S2NLr3gnl17p 1",
            "b1kgp4/p1p6/n4S3/1+R7/N+pS6/1N7/9/9/9 b Br3g2sn4l14p 1",
            "9/9/6+P2/3S1p1+B1/7S1/3p5/4pk1P1/3R1N3/6rS1 b 2Nb4gsn4l13p 1",
            "9/5n1+P1/4pP1P1/7kp/5G3/5S2P/2b3N2/9/9 b BN2r3g3sn4l12p 1",
            "7r1/9/6B1p/5g1Pk/5+R1l1/8l/5P3/8S/9 b B3g3s4n2l15p 1",
            "9/9/3n5/2+bl+P1p2/1spk1S3/n4N3/2r2+r3/1+B7/P2N5 b 3G2S2Lgl14p 1",
            "9/4n3s/2r4pg/6P1n/4B+RN1k/6p2/8S/9/9 b Pb3g2sn4l14p 1",
            "5n1n1/5+B1g1/4lS3/3S2P2/4+pkp1B/2R3+p2/7r1/5N3/9 b GSN2gs3l14p 1",
            "9/9/5R3/9/8+B/9/4R4/8L/8k b b4g4s4n3l18p 1",
            "5rkl1/4g4/6B2/8B/6L2/9/6N2/9/9 b r3g4s3n2l18p 1",
        ];
        let boards: Vec<Board> = SFENS.iter().map(|s| Board::from_sfen(s).unwrap()).collect();
        let mut seed = |reverse: bool| {
            let mut bounds = SharedBounds::new(Color::Black, false);
            let mut idx: Vec<usize> = (0..boards.len()).collect();
            if reverse {
                idx.reverse();
            }
            for &i in &idx {
                bounds.record_disproof(&boards[i], MateLen::from_plies(5));
                let key = ExactBoardKey::from_board(&boards[i]);
                bounds.proofs.insert(
                    key,
                    IndexedProof {
                        exact_plies: 5,
                        dag: std::sync::Arc::new(ProofDag::new()),
                        proof_id: ProofDag::MATED_ID,
                        attack_move: None,
                    },
                );
            }
            let mut tt = BoundedTt::with_clusters(64);
            seed_bounds_into_tt(&bounds, &mut tt, true);
            tt
        };
        let dump = |tt: &BoundedTt| {
            tt.clusters
                .iter()
                .flat_map(|c| {
                    c.tags.iter().copied().chain(c.slots.iter().flat_map(|s| {
                        [
                            s.key_hi,
                            u64::from(s.hand_atk),
                            u64::from(s.hand_def),
                            u64::from(s.pn),
                            u64::from(s.dn),
                            u64::from(s.amount),
                            u64::from(s.disproven_len),
                            u64::from(s.proven_len),
                            u64::from(s.est_rem),
                            u64::from(s.best_mv),
                            u64::from(s.meta),
                        ]
                    }))
                })
                .collect::<Vec<u64>>()
        };
        // Several independently built map pairs: HashMap iteration order
        // is randomized per map, so a single pair could in principle
        // iterate in the same order by chance.
        for _ in 0..8 {
            let tt_a = seed(false);
            let tt_b = seed(true);
            assert!(tt_a.stored_entries() > 0);
            assert_eq!(tt_a.stored_entries(), tt_b.stored_entries());
            assert_eq!(dump(&tt_a), dump(&tt_b));
        }
    }

    #[test]
    fn position_cmp_gives_permutation_independent_total_order() {
        // The seeding sort keys must order distinct positions identically
        // regardless of the order they are presented in.
        const SFENS: [&str; 4] = [
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
            "9/9/6l2/5p3/3+pp4/4k4/3R5/9/4B4 b RBG3g4s4n3l15p 1",
            "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        ];
        let keys: Vec<ExactBoardKey> = SFENS
            .iter()
            .map(|s| ExactBoardKey::from_board(&Board::from_sfen(s).unwrap()))
            .collect();
        let sort_keys = |mut v: Vec<ExactBoardKey>| {
            v.sort_unstable_by(|a, b| {
                (a.board_hashes(), *a.hand_black(), *a.hand_white())
                    .cmp(&(b.board_hashes(), *b.hand_black(), *b.hand_white()))
                    .then_with(|| a.position_cmp(b))
            });
            v
        };
        let mut reversed = keys.clone();
        reversed.reverse();
        assert!(sort_keys(keys) == sort_keys(reversed));
    }

    #[test]
    fn position_cmp_breaks_ties_between_distinct_positions() {
        // Direct tie-break check: `position_cmp` must strictly order any
        // two distinct positions (all squares, then turn) and be
        // antisymmetric, so the seeding sort never leaves a pair unordered.
        const SFENS: [&str; 4] = [
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
            "9/9/6l2/5p3/3+pp4/4k4/3R5/9/4B4 b RBG3g4s4n3l15p 1",
            "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        ];
        let keys: Vec<ExactBoardKey> = SFENS
            .iter()
            .map(|s| ExactBoardKey::from_board(&Board::from_sfen(s).unwrap()))
            .collect();
        for a in &keys {
            assert_eq!(a.position_cmp(a), std::cmp::Ordering::Equal);
            for b in &keys {
                if a != b {
                    assert_ne!(a.position_cmp(b), std::cmp::Ordering::Equal);
                    assert_eq!(a.position_cmp(b), b.position_cmp(a).reverse());
                }
            }
        }
    }

    #[test]
    fn agg_maxcount_value_is_max_plus_live_count_minus_one() {
        // No live children: 0 — the terminal value the sum also
        // produces when every child is settled on this side, so the
        // aggregation swap preserves the terminal conditions.
        assert_eq!(agg_maxcount_value(0, 0), 0);
        // A single live child contributes exactly its own value.
        assert_eq!(agg_maxcount_value(7, 1), 7);
        assert_eq!(agg_maxcount_value(1, 1), 1);
        // max + (count - 1): settled children contribute nothing,
        // unlike the sum.
        assert_eq!(agg_maxcount_value(7, 4), 10);
        assert_eq!(agg_maxcount_value(3, 5), 7);
        // Strictly below the sum whenever at least two live children
        // have values above 1 (the guidance difference the port
        // relies on), and never above it.
        assert!(agg_maxcount_value(50, 3) < 50 + 40 + 30);
        assert!(agg_maxcount_value(2, 6) <= 2 * 6);
        // Saturates at INF like sat_add.
        assert_eq!(agg_maxcount_value(INF, 3), INF);
        assert_eq!(agg_maxcount_value(INF - 2, 5), INF);
    }

    #[test]
    fn mate_in_3_leaf_parity_with_oracle_and_soundness_boundaries() {
        use crate::oracle::{oracle_solve, OracleVerdict};
        use crate::proof::{check_proof_dag_for, verify_proof_dag_covering};

        // (name, sfen, expect_mate_in_3, expect_strict_plies_if_mate)
        let cases: &[(&str, &str, bool, Option<usize>)] = &[
            // 1-ply head-gold mate
            ("mate_1ply", "3lkl3/9/4P4/9/9/9/9/9/9 b G 1", true, Some(1)),
            // 3-ply mate (toybox_01)
            (
                "toybox_01_3ply",
                "3sks3/9/4+P4/9/9/+B8/9/9/9 b S2rb4gs4n4l17p 1",
                true,
                Some(3),
            ),
            // 3-ply mate with defender interposition drop (from dfpn_tests)
            (
                "interposition_strict_3ply",
                "3gkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1",
                true,
                Some(3),
            ),
            // Uchifuzume: only pawn in hand facing king with blocked escapes — illegal drop mate
            (
                "uchifuzume_illegal",
                "3lkl3/9/4P4/9/9/9/9/9/9 b P 1",
                false,
                None,
            ),
            // 9-ply strict mate (z076): must disprove at rem=3 with FINITE dlen=3, NEVER UNBOUNDED
            (
                "z076_strict_9ply",
                "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
                false,
                None,
            ),
            // 11-ply strict mate (z027): must disprove at rem=3 with FINITE dlen=3, NEVER UNBOUNDED
            (
                "z027_strict_11ply",
                "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
                false,
                None,
            ),
        ];

        for &(name, sfen, expect_mate_in_3, expected_plies) in cases {
            let board = Board::from_sfen(sfen).unwrap();
            let mut tt = BoundedTt::with_clusters(256);
            let mut bounds = SharedBounds::new(Color::Black, true);
            let mut ctl = Control::new(None, None, Some(200_000));
            let mut solver = BoundedTtDfpn::new(&mut tt, &mut bounds, false, &mut ctl);
            let res = solver.solve(&board, true, MateLen::from_plies(3));
            assert!(
                res.stop_reason.is_none(),
                "{name}: unexpected stop {:?}",
                res.stop_reason
            );

            // Differential parity against oracle_solve (independent LFP oracle)
            let (oracle_v, _) = oracle_solve(&board, 20_000);
            match oracle_v {
                OracleVerdict::Mate(d) => {
                    assert_eq!(
                        d <= 3,
                        res.pn == 0,
                        "{name}: mate_in_3 leaf solver (pn={}) disagreed with oracle Mate({d})",
                        res.pn
                    );
                }
                OracleVerdict::NoMate => {
                    assert_ne!(
                        res.pn, 0,
                        "{name}: mate_in_3 leaf solver proved mate on oracle NoMate"
                    );
                }
                OracleVerdict::Unknown => {}
            }
            assert_eq!(
                res.pn == 0,
                expect_mate_in_3,
                "{name}: unexpected mate_in_3 outcome (pn={}, dn={})",
                res.pn,
                res.dn
            );

            if expect_mate_in_3 {
                assert_eq!(res.dn, INF, "{name}: proven mate must have dn == INF");
                let dag = solver
                    .extract_proof_dag(&board, MateLen::from_plies(3))
                    .expect("extract must not abort")
                    .expect("proven mate_in_3 must extract a ProofDag");
                assert!(
                    check_proof_dag_for(&board, &dag, Color::Black),
                    "{name}: extracted ProofDag failed exact check_proof_dag_for"
                );
                let verified = verify_proof_dag_covering(
                    &board,
                    &dag,
                    Color::Black,
                    &mut Control::new(None, None, None),
                )
                .expect("verify_proof_dag_covering must not abort")
                .expect("extracted ProofDag must pass covering verification");
                assert!(
                    verified.upper_bound <= 3,
                    "{name}: verified bound {} > 3",
                    verified.upper_bound
                );
                if let Some(ep) = expected_plies {
                    assert_eq!(verified.upper_bound, ep, "{name}: strict plies mismatch");
                }
            } else {
                assert_eq!(res.dn, 0, "{name}: disproven mate_in_3 must have dn == 0");
                assert_eq!(
                    res.pn, INF,
                    "{name}: disproven mate_in_3 must have pn == INF"
                );
                if name.contains("9ply") || name.contains("11ply") {
                    // Must NEVER widen a 3-ply leaf disproof to UNBOUNDED on a mating position!
                    assert_eq!(
                        res.disproven_len,
                        MateLen::from_plies(3),
                        "{name}: 3-ply leaf disproof must stay finite (dlen=3), got {:?}",
                        res.disproven_len
                    );
                }
            }
        }

        // Budget exhaustion inside check_three_ply_mate must return undecided, NEVER Disproven.
        let z076 =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut tt = BoundedTt::with_clusters(256);
        let mut bounds = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(2));
        let mut solver = BoundedTtDfpn::new(&mut tt, &mut bounds, false, &mut ctl);
        let res = solver.solve(&z076, true, MateLen::from_plies(3));
        assert!(
            res.stop_reason.is_some(),
            "tight budget must report stop_reason"
        );
        assert!(
            res.pn > 0 && res.dn > 0,
            "aborted 3-ply leaf must be undecided, got pn={} dn={}",
            res.pn,
            res.dn
        );
    }

    #[test]
    fn adaptive_grow_in_place_preserves_all_entries_and_bounds() {
        let max_clusters = INITIAL_TT_CLUSTERS * 4;
        let mut tt = BoundedTt::with_clusters_op(max_clusters, None);
        assert_eq!(tt.clusters.len(), INITIAL_TT_CLUSTERS);
        assert_eq!(tt.max_clusters, max_clusters);

        // Insert enough distinct keys to trigger at least two in-place doublings
        // (2048 -> 4096 -> 8192 clusters) across Proven, Disproven, and Exact slots.
        let n_entries = INITIAL_TT_CLUSTERS * B_CLUSTER_WAYS / 2 + 256;
        for i in 1..=(n_entries as u64) {
            let key_lo = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let key_hi = i.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let kind = i % 3;
            match kind {
                0 => tt.store(
                    key_lo,
                    key_hi,
                    true,
                    10,
                    20,
                    0,
                    INF,
                    MateLen::MINUS_1,
                    MateLen::from_plies(5),
                    MateLen::from_plies(9),
                    1,
                    None,
                    false,
                ),
                1 => tt.store(
                    key_lo,
                    key_hi,
                    false,
                    10,
                    20,
                    INF,
                    0,
                    MateLen::from_plies(7),
                    MateLen::UNBOUNDED_PLUS_1,
                    MateLen::from_plies(7),
                    1,
                    None,
                    false,
                ),
                _ => tt.store(
                    key_lo,
                    key_hi,
                    true,
                    10,
                    20,
                    3,
                    11,
                    MateLen::MINUS_1,
                    MateLen::UNBOUNDED_PLUS_1,
                    MateLen::from_plies(9),
                    2,
                    None,
                    false,
                ),
            }
        }

        assert_eq!(
            tt.clusters.len(),
            max_clusters,
            "table should have doubled up to max_clusters"
        );
        assert_eq!(tt.mask, max_clusters - 1);

        // Every stored entry that was not evicted by random hash collision must
        // remain retrievable with its exact terminal/undecided semantics.
        let mut found = 0usize;
        for i in 1..=(n_entries as u64) {
            let key_lo = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let key_hi = i.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            match i % 3 {
                0 => match tt.lookup_keys(
                    key_lo,
                    key_hi,
                    10,
                    20,
                    true,
                    MateLen::from_plies(9),
                    false,
                ) {
                    BLookupHit::Proven { plen, .. } => {
                        assert_eq!(plen, MateLen::from_plies(5));
                        found += 1;
                    }
                    BLookupHit::Miss => {}
                    _ => panic!("corrupted Proven slot after grow_in_place"),
                },
                1 => match tt.lookup_keys(
                    key_lo,
                    key_hi,
                    10,
                    20,
                    false,
                    MateLen::from_plies(7),
                    false,
                ) {
                    BLookupHit::Disproven { dlen, .. } => {
                        assert_eq!(dlen, MateLen::from_plies(7));
                        found += 1;
                    }
                    BLookupHit::Miss => {}
                    _ => panic!("corrupted Disproven slot after grow_in_place"),
                },
                _ => match tt.lookup_keys(
                    key_lo,
                    key_hi,
                    10,
                    20,
                    true,
                    MateLen::from_plies(9),
                    false,
                ) {
                    BLookupHit::Exact { pn, dn, .. } => {
                        assert_eq!((pn, dn), (3, 11));
                        found += 1;
                    }
                    BLookupHit::Miss => {}
                    _ => panic!("corrupted Exact slot after grow_in_place"),
                },
            }
        }
        assert_eq!(
            found,
            tt.stored_entries(),
            "every stored entry must survive grow_in_place without loss or corruption"
        );
    }
}

#[cfg(test)]
mod s2a_tests {
    use super::*;

    const LO: u64 = 0x1000;
    const HI: u64 = 0xAAAA;

    fn undec_store(
        tt: &mut BoundedTt,
        hand_atk: u32,
        hand_def: u32,
        pn: u32,
        dn: u32,
        est_rem: usize,
        amount: u32,
    ) {
        tt.store(
            LO,
            HI,
            true,
            hand_atk,
            hand_def,
            pn,
            dn,
            MateLen::MINUS_1,
            MateLen::UNBOUNDED_PLUS_1,
            MateLen::from_plies(est_rem),
            amount,
            None,
            false,
        );
    }

    fn lookup(tt: &BoundedTt, hand_atk: u32, hand_def: u32, rem: usize) -> BLookupHit {
        tt.lookup_keys(
            LO,
            HI,
            hand_atk,
            hand_def,
            true,
            MateLen::from_plies(rem),
            false,
        )
    }

    #[test]
    fn s2a_disabled_keeps_signatures_separate() {
        let mut tt = BoundedTt::with_clusters_op(64, None);
        undec_store(&mut tt, 10, 20, 5, 7, 9, 3);
        undec_store(&mut tt, 11, 20, 3, 9, 9, 5);
        assert_eq!(tt.stored_entries(), 2);
        match lookup(&tt, 11, 20, 9) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (3, 9)),
            _ => panic!("expected exact hit for stored signature"),
        }
        match lookup(&tt, 12, 20, 9) {
            BLookupHit::Miss => {}
            _ => panic!("expected miss for unseen signature while disabled"),
        }
    }

    #[test]
    fn s2a_min_aggregates_per_board_and_rem() {
        let mut tt = BoundedTt::with_clusters_op(64, Some(S2aOp::Min));
        undec_store(&mut tt, 10, 20, 5, 7, 9, 3);
        undec_store(&mut tt, 11, 20, 3, 9, 9, 5);
        // The second signature converted the entry into the
        // aggregate: still a single slot for the board.
        assert_eq!(tt.stored_entries(), 1);
        let (hits, folds, converts) = tt.agg_stats();
        assert_eq!((folds, converts), (0, 1));
        // A third, unseen signature is served by the aggregate with
        // the synthesized (min, min) estimate.
        match lookup(&tt, 12, 20, 9) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (3, 7)),
            _ => panic!("expected aggregate exact hit"),
        }
        assert_eq!(tt.agg_stats().0, hits + 1);
        // A different est_rem is not served by the aggregate.
        match lookup(&tt, 12, 20, 11) {
            BLookupHit::Miss => {}
            _ => panic!("expected miss for different est_rem"),
        }
        // A further signature folds in without a new slot.
        undec_store(&mut tt, 13, 20, 8, 2, 9, 1);
        assert_eq!(tt.stored_entries(), 1);
        assert_eq!(tt.agg_stats().1, 1);
        match lookup(&tt, 14, 20, 9) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (3, 2)),
            _ => panic!("expected aggregate exact hit after fold"),
        }
    }

    #[test]
    fn s2a_max_aggregates_with_pessimistic_synthesis() {
        let mut tt = BoundedTt::with_clusters_op(64, Some(S2aOp::Max));
        undec_store(&mut tt, 10, 20, 5, 7, 9, 3);
        undec_store(&mut tt, 11, 20, 3, 9, 9, 5);
        assert_eq!(tt.stored_entries(), 1);
        // The synthesized estimate is the component-wise maximum.
        match lookup(&tt, 12, 20, 9) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (5, 9)),
            _ => panic!("expected aggregate exact hit"),
        }
        // Folding a larger estimate raises the aggregate; folding a
        // smaller one leaves it unchanged.
        undec_store(&mut tt, 13, 20, 8, 2, 9, 1);
        match lookup(&tt, 14, 20, 9) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (8, 9)),
            _ => panic!("expected aggregate exact hit after fold"),
        }
        undec_store(&mut tt, 15, 20, 1, 1, 9, 1);
        match lookup(&tt, 16, 20, 9) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (8, 9)),
            _ => panic!("expected aggregate exact hit after small fold"),
        }
    }

    #[test]
    fn s2a_multiple_est_rem_aggregates_coexist() {
        let mut tt = BoundedTt::with_clusters_op(64, Some(S2aOp::Min));
        // Aggregate for est_rem = 9: (min pn, min dn) = (3, 7).
        undec_store(&mut tt, 10, 20, 5, 7, 9, 3);
        undec_store(&mut tt, 11, 20, 3, 9, 9, 5);
        // Aggregate for est_rem = 11: (min pn, min dn) = (2, 6).
        undec_store(&mut tt, 10, 20, 4, 8, 11, 3);
        undec_store(&mut tt, 11, 20, 2, 6, 11, 5);
        assert_eq!(tt.stored_entries(), 2);
        // Each lookup must be served by the aggregate of its own
        // est_rem, even though the other aggregate sits in the same
        // cluster (and is scanned first).
        match lookup(&tt, 12, 20, 11) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (2, 6)),
            _ => panic!("expected aggregate exact hit for est_rem 11"),
        }
        match lookup(&tt, 12, 20, 9) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (3, 7)),
            _ => panic!("expected aggregate exact hit for est_rem 9"),
        }
    }

    #[test]
    fn s2a_terminal_store_never_merges_into_aggregate() {
        let mut tt = BoundedTt::with_clusters_op(64, Some(S2aOp::Min));
        undec_store(&mut tt, 10, 20, 5, 7, 9, 3);
        undec_store(&mut tt, 11, 20, 3, 9, 9, 5);
        assert_eq!(tt.stored_entries(), 1);
        // Terminal store for the representative hand (11, 20) must
        // land in its own slot, not in the aggregate.
        tt.store(
            LO,
            HI,
            true,
            11,
            20,
            0,
            INF,
            MateLen::MINUS_1,
            MateLen::from_plies(5),
            MateLen::from_plies(9),
            1,
            None,
            false,
        );
        assert_eq!(tt.stored_entries(), 2);
        match lookup(&tt, 11, 20, 9) {
            BLookupHit::Proven { plen, .. } => {
                assert_eq!(plen, MateLen::from_plies(5));
            }
            _ => panic!("expected proven hit from the terminal entry"),
        }
        // The aggregate still serves other signatures.
        match lookup(&tt, 12, 20, 9) {
            BLookupHit::Exact { pn, dn, .. } => assert_eq!((pn, dn), (3, 7)),
            _ => panic!("expected aggregate exact hit after terminal store"),
        }
    }

    #[test]
    fn bounded_tt_small_tree_gc_never_evicts_terminal_bounds() {
        let mut tt = BoundedTt::with_clusters_op(64, None);
        tt.use_small_tree_gc = true;
        // 64 clusters * 8 ways = 512 slots; 75% trigger = 384.
        for k in 0..8u64 {
            tt.store_with_dist(
                k,
                1000 + k,
                true,
                1,
                0,
                0,
                INF,
                MateLen::MINUS_1,
                MateLen::from_plies(5),
                MateLen::from_plies(5),
                1,
                3,
                None,
                false,
            );
            tt.store_with_dist(
                100 + k,
                2000 + k,
                false,
                1,
                0,
                INF,
                0,
                MateLen::from_plies(7),
                MateLen::UNBOUNDED_PLUS_1,
                MateLen::from_plies(7),
                1,
                4,
                None,
                false,
            );
        }
        for k in 1000..1400u64 {
            tt.store_with_dist(
                k,
                3000 + k,
                true,
                1,
                0,
                5,
                9,
                MateLen::MINUS_1,
                MateLen::UNBOUNDED_PLUS_1,
                MateLen::from_plies(11),
                1,
                1525,
                None,
                false,
            );
        }
        assert!(tt.gc_count >= 1, "BoundedTt Small-Tree GC must trigger");
        for k in 0..8u64 {
            assert!(matches!(
                tt.lookup_keys(k, 1000 + k, 1, 0, true, MateLen::from_plies(5), false),
                BLookupHit::Proven { .. }
            ));
            assert!(matches!(
                tt.lookup_keys(
                    100 + k,
                    2000 + k,
                    1,
                    0,
                    false,
                    MateLen::from_plies(7),
                    false
                ),
                BLookupHit::Disproven { .. }
            ));
        }
        let actual_valid: usize = tt
            .clusters
            .iter()
            .flat_map(|c| c.slots.iter())
            .filter(|e| e.valid())
            .count();
        assert_eq!(tt.stored_entries(), actual_valid);
    }

    #[test]
    fn evasion_needed_hand_parity_and_hand_need_cases() {
        // 1. Mated position (no evasions) -> None, matches is_mated == true.
        let mated = Board::from_sfen("3lkl3/4G4/4P4/9/9/9/9/9/9 w - 1").unwrap();
        assert!(is_mated(&mated));
        assert_eq!(evasion_needed_hand(&mated), None);

        // 2. King move evasion -> Some(None).
        let king_esc = Board::from_sfen("4k4/9/4R4/9/9/9/9/9/9 w - 1").unwrap();
        assert!(!is_mated(&king_esc));
        assert_eq!(evasion_needed_hand(&king_esc), Some(None));

        // 3. Drop-only interposition against sliding Rook check (king escapes blocked by own pieces).
        // White king on 5a, own lances on 4a/6a, own pawns on 4b/6b blocking 4b/6b,
        // black rook on 5d checking along file 5; white has only a Gold in hand -> must drop Gold.
        let drop_only = Board::from_sfen("3lkl3/3p1p3/9/4R4/9/9/9/9/9 w g 1").unwrap();
        assert!(!is_mated(&drop_only));
        assert_eq!(evasion_needed_hand(&drop_only), Some(Some(HandKind::Gold)));

        // 4. Same board with no defender hand -> mated (None).
        let drop_only_mated = Board::from_sfen("3lkl3/3p1p3/9/4R4/9/9/9/9/9 w - 1").unwrap();
        assert!(is_mated(&drop_only_mated));
        assert_eq!(evasion_needed_hand(&drop_only_mated), None);

        // 5. Double check (rook + bishop) with drop in hand: interposition cannot resolve double check.
        let dbl_check_mated = Board::from_sfen("3lkl3/3pB4/4R4/9/9/9/9/9/9 w g 1").unwrap();
        assert_eq!(
            evasion_needed_hand(&dbl_check_mated).is_none(),
            is_mated(&dbl_check_mated)
        );
    }

    #[test]
    fn disproof_leaf_dominance_generalization_soundness() {
        // rem == 1 OR leaf: White king on 5a, own lances on 4a/6a, Black pawn on 5c defending 5b.
        // With only Pawn in Black's hand, P*5b is uchifuzume (illegal -> disproven at rem=1).
        // Generalized atk_cap MUST keep Gold = 0 (since G*5b mates in 1 ply!), while
        // non-checking or already-held pieces can widen.
        let b = Board::from_sfen("3lkl3/9/4P4/9/9/9/9/9/9 b P 1").unwrap();
        let mut tt = BoundedTt::with_clusters_op(256, None);
        let mut bounds = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(100_000));
        let mut solver = BoundedTtDfpn::new(&mut tt, &mut bounds, false, &mut ctl);
        let res = solver.solve(&b, true, MateLen::from_plies(1));
        assert_eq!(res.dn, 0, "pawn-only cannot mate in 1 ply (uchifuzume)");
        // Now query the SAME TT with Gold in Black's hand (G*5b IS 1-ply mate!):
        // dominance MUST NOT falsely return Disproven!
        let b_with_gold = Board::from_sfen("3lkl3/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
        let mut solver2 = BoundedTtDfpn::new(&mut tt, &mut bounds, false, &mut ctl);
        let res2 = solver2.solve(&b_with_gold, true, MateLen::from_plies(1));
        assert_eq!(
            res2.pn, 0,
            "Gold in hand must still prove 1-ply mate (no false disproof)"
        );
    }

    #[test]
    fn shared_bounds_non_root_cap_preserves_root() {
        let mut bounds = SharedBounds::new(Color::Black, false);
        // Fill non-root entries up to cap with distinct hand counts.
        let base = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b - 1").unwrap();
        let mut b = base.clone();
        let cap = SharedBounds::max_non_root_disproofs();
        for i in 0..(cap.min(32) + 8) {
            b.hand_black[0] = (i % 18) as u8;
            b.hand_black[1] = ((i / 18) % 4) as u8;
            bounds.record_disproof_non_root(&b, MateLen::from_plies(3));
        }
        // Root record_disproof always succeeds regardless of non-root cap.
        let root_b = Board::from_sfen("3lkl3/9/4P4/9/9/9/9/9/9 b - 1").unwrap();
        bounds.record_disproof(&root_b, MateLen::from_plies(5));
        let (dlen, _) = bounds.final_range(&root_b, Color::Black);
        assert_eq!(dlen, MateLen::from_plies(5));
    }

    #[test]
    fn king_escape_info_soundness_edge_cases_and_corpus_parity() {
        // Helper: verify that for EVERY legal checking move on `board`,
        // `info.move_has_king_escape(board, cmv) => evasion_needed_hand_mut(after) == Some(None)`.
        let check_all_checks = |label: &str, board: &mut Board| -> (usize, usize) {
            let mut checks = Vec::new();
            crate::movegen::checking_moves_into(board, &mut checks);
            let info = KingEscapeInfo::build(board).expect("defender king required");
            let mut skipped = 0usize;
            for &cmv in &checks {
                let skip = info.move_has_king_escape(board, cmv);
                let u = board.make_move(cmv);
                let needed = evasion_needed_hand_mut(board);
                board.unmake_move(cmv, u);
                if skip {
                    assert_eq!(
                        needed,
                        Some(None),
                        "{label}: KingEscapeInfo false reject on move {cmv:?} (needed={needed:?})"
                    );
                    skipped += 1;
                }
            }
            (checks.len(), skipped)
        };

        // 1. X-ray through defender king (Rook on 5d, King on 5b -> 5a is attacked via X-ray).
        // 2. Discovered attack through `from_sq` (Black Silver on 4c blocks Black Rook on 4e
        //    from attacking 4a/4b; moving Silver to 5c gives check AND uncovers 4a/4b).
        // 3. Undefended drop inside `safe_bb` vs defended head-gold 1-ply mate.
        // 4. Interposition-only `Some(Some(hk))` (must NOT skip!).
        // 5. `sq == from_sq` (undefended attacker piece adjacent to king moves away).
        // 6. Promotion changing attack set (Pawn -> Tokin, Silver -> PromotedSilver).
        // 7. Attacker king adjacent/moving next to defender king.
        let edge_sfens: &[(&str, &str)] = &[
            ("xray_rook_behind_king", "3l1l3/4k4/9/4R4/9/9/9/9/9 b G 1"),
            ("discovered_rook_check", "3lkl3/9/3S5/9/3R5/9/9/9/9 b G 1"),
            ("discovered_bishop_check", "3lkl3/9/3S5/2B6/9/9/9/9/9 b G 1"),
            ("discovered_lance_check", "3lkl3/9/4S4/9/4L4/9/9/9/9 b G 1"),
            (
                "undefended_drop_vs_head_gold",
                "3lkl3/9/4P4/9/9/9/9/9/9 b GSRBLNP 1",
            ),
            (
                "interposition_only_def_need",
                "3lkl3/3p1p3/9/9/9/9/9/9/9 b Rl 1",
            ),
            ("sq_eq_from_sq_undefended", "4k4/4S4/9/9/9/9/9/9/9 b - 1"),
            ("promo_pawn_silver", "3lkl3/3P1S3/9/9/9/9/9/9/9 b - 1"),
            ("attacker_king_nearby", "3lkl3/9/4K4/9/9/9/9/9/9 b G 1"),
            ("white_attacker_lance", "9/9/9/9/4l4/9/4s4/9/3LKL3 w g 1"),
        ];
        for &(label, sfen) in edge_sfens {
            let mut b = Board::from_sfen(sfen).unwrap();
            check_all_checks(label, &mut b);
        }

        // Exhaustive 2-ply subtree parity over real corpus positions (z076, z027, z144, z038).
        let corpus_sfens: &[(&str, &str)] = &[
            (
                "z076",
                "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            ),
            (
                "z027",
                "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
            ),
            (
                "z144",
                "9/9/3n5/2+bl+P1p2/1spk1S3/n4N3/2r2+r3/1+B7/P2N5 b 3G2S2Lgl14p 1",
            ),
            (
                "z038",
                "5n1n1/5+B1g1/4lS3/3S2P2/4+pkp1B/2R3+p2/7r1/5N3/9 b GSN2gs3l14p 1",
            ),
        ];
        let mut total_checks = 0usize;
        let mut total_skipped = 0usize;
        let mut ply1 = Vec::new();
        let mut ev_real = Vec::new();
        let mut ev_inter = Vec::new();
        for &(name, sfen) in corpus_sfens {
            let mut b = Board::from_sfen(sfen).unwrap();
            crate::movegen::checking_moves_into(&b, &mut ply1);
            for &mv in &ply1.clone() {
                let u1 = b.make_move(mv);
                crate::movegen::evasion_moves_into(&b, &mut ev_real, &mut ev_inter);
                for &ev in ev_real.iter().chain(ev_inter.iter()).take(4) {
                    let u2 = b.make_move(ev);
                    let (c, s) = check_all_checks(name, &mut b);
                    total_checks += c;
                    total_skipped += s;
                    b.unmake_move(ev, u2);
                }
                b.unmake_move(mv, u1);
            }
        }
        assert!(
            total_checks > 1000,
            "expected >1000 corpus ply-3 checks, got {total_checks}"
        );
        assert!(
            total_skipped > 500,
            "expected substantial skips, got {total_skipped}/{total_checks}"
        );
    }

    #[test]
    fn can_drop_mate1_candidate_soundness_and_rem3_parity() {
        // 1. Pawn drop is always false (uchifuzume forbids 1-ply pawn-drop mate; step piece
        //    cannot require interposition), whereas Gold drop on 5b IS a 1-ply mate -> true.
        let mut head_gold = Board::from_sfen("3lkl3/9/4P4/9/9/9/9/9/9 b - 1").unwrap();
        let info = KingEscapeInfo::build(&head_gold).unwrap();
        assert!(!info.can_drop_mate1_candidate(&head_gold, HandKind::Pawn));
        assert!(info.can_drop_mate1_candidate(&head_gold, HandKind::Gold));
        #[cfg(debug_assertions)]
        info.debug_assert_no_drop_mate1(&mut head_gold, HandKind::Pawn);

        // 2. Interposition-only slider drop (king boxed in, defender has Lance in hand):
        //    Rook drop along file 5 requires defender hand -> MUST return true (never skip!).
        let inter_only = Board::from_sfen("3lkl3/3p1p3/9/9/9/9/9/9/9 b l 1").unwrap();
        let info2 = KingEscapeInfo::build(&inter_only).unwrap();
        assert!(info2.can_drop_mate1_candidate(&inter_only, HandKind::Rook));
        assert!(info2.can_drop_mate1_candidate(&inter_only, HandKind::Lance));

        // 3. Open king (many safe escapes): non-pawn drop cannot cover all escapes -> false,
        //    verified exhaustively against evasion_needed_hand_mut.
        let mut open_king = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b - 1").unwrap();
        let info3 = KingEscapeInfo::build(&open_king).unwrap();
        for hk in HandKind::ALL {
            assert!(
                !info3.can_drop_mate1_candidate(&open_king, hk),
                "open king should have no 1-ply drop mate candidate for {hk:?}"
            );
            #[cfg(debug_assertions)]
            info3.debug_assert_no_drop_mate1(&mut open_king, hk);
        }

        // 4. Exhaustive 2-ply corpus parity over all 7 HandKinds on z076, z027, z144, z038.
        let corpus_sfens: &[&str] = &[
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
            "9/9/3n5/2+bl+P1p2/1spk1S3/n4N3/2r2+r3/1+B7/P2N5 b 3G2S2Lgl14p 1",
            "5n1n1/5+B1g1/4lS3/3S2P2/4+pkp1B/2R3+p2/7r1/5N3/9 b GSN2gs3l14p 1",
        ];
        let mut ply1 = Vec::new();
        let mut ev_real = Vec::new();
        let mut ev_inter = Vec::new();
        let mut false_count = 0usize;
        for &sfen in corpus_sfens {
            let mut b = Board::from_sfen(sfen).unwrap();
            crate::movegen::checking_moves_into(&b, &mut ply1);
            for &mv in &ply1.clone() {
                let u1 = b.make_move(mv);
                crate::movegen::evasion_moves_into(&b, &mut ev_real, &mut ev_inter);
                for &ev in ev_real.iter().chain(ev_inter.iter()).take(3) {
                    let u2 = b.make_move(ev);
                    let inf = KingEscapeInfo::build(&b).unwrap();
                    for hk in HandKind::ALL {
                        if !inf.can_drop_mate1_candidate(&b, hk) {
                            false_count += 1;
                            #[cfg(debug_assertions)]
                            inf.debug_assert_no_drop_mate1(&mut b, hk);
                        }
                    }
                    b.unmake_move(ev, u2);
                }
                b.unmake_move(mv, u1);
            }
        }
        assert!(
            false_count > 100,
            "expected >100 proven-safe hand-kind checks, got {false_count}"
        );
    }
}
