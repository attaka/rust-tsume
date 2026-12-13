//! Stack-based df-pn+ engine backed by a fixed-memory 8-way associative
//! transposition table (`TtTable`) with 128-bit board keys, bit-packed
//! bi-directional hand dominance (proof & disproof hands with `def_cap` /
//! `atk_cap` upward generalization), horizontal mirror symmetry pruning,
//! zero-clone `make_move`/`unmake_move` search, O(1) static df-pn+ + 1-ply
//! mate detection, and delayed interposition chains (Phase T-3 + T-4).

use crate::board::{file_of, make_sq, rank_of, Board, Move, Square};
use crate::control::{Control, StopReason};
use crate::dfpn::{
    build_delayed_evasions, count_attackers_on, gen_moves, order_checking_moves, sat_add, INF,
};
use crate::movegen::{
    any_evasion, can_drop_check_of_kind, can_drop_interposition_of_kind, checking_moves,
    evasion_moves, is_mated, piece_attacks_square,
};
use crate::piece::{Color, HandKind, Piece, PieceKind};
use crate::proof::{
    hands_within_standard_bounds, BoardCoreKey, ExactBoardKey, ProofDag, ProofId,
    StrictHandEnvelope,
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const EST_CLAMP: u32 = 1_000_000;
pub(crate) const MAX_HAND: [u8; 7] = [18, 4, 4, 4, 4, 2, 2];

/// Maximum recursion depth (in AND/OR node levels) for certificate
/// extraction (`extract_rec` / `extract_disproof_rec`). Extraction is
/// part of the certification boundary: it must fail (`None` / `false`,
/// which callers map to `Unknown`), never crash the process. Without
/// a cap, a strategy search on a position whose raw verdict was wrong
/// dives along simple paths longer than the thread stack holds
/// (adversarial review finding F1: stack overflow aborting the
/// process at a 600k step budget on a 4 MiB stack, and at 1M steps
/// on an 8 MiB stack). 2048 levels cover the 1525-ply Mikrokosmos
/// class of proofs with margin (depth counts plies from the root;
/// the deepest admitted frame is depth 2048). Measured post-fix
/// stack use for a capped dive is between 1 and 2 MiB (clean
/// failure at 2 MiB, overflow at 1 MiB), so extraction is safe on
/// standard Rust thread stacks (>= 2 MiB) but not on 1 MiB stacks.
/// Extraction failure only loses completeness; soundness is gated
/// by the independent verifiers, never by extraction success.
const MAX_EXTRACT_DEPTH: usize = 2048;

/// Default maximum recursion depth (in AND/OR node levels) for `TtSolver`
/// search (`search_node`), including combined `(extract_rec + search_node)`
/// depth during on-demand re-proving. Matches `MAX_EXTRACT_DEPTH` (2048) and
/// `MIN_DIST_MAX` (2047), covering 1525-ply Mikrokosmos-class proofs with
/// margin while preventing stack overflow on pathological deep dives.
/// Reaching this limit unconditionally sets `aborted` (and `depth_limited`)
/// and unwinds without TT writes so the verdict degrades safely to `Unknown`.
pub const DEFAULT_MAX_SEARCH_DEPTH: usize = 2048;

/// Hard upper bound enforced by [`TtSolver::set_max_search_depth`].
///
/// Matches [`DEFAULT_MAX_SEARCH_DEPTH`], `MAX_EXTRACT_DEPTH` (2048), and
/// `MIN_DIST_MAX` (2047): stack safety on 2 MiB worker threads and proof
/// extraction compatibility are only verified up to this bound, so callers
/// cannot raise the search depth limit above it (e.g. via `usize::MAX`) and
/// disable stack-overflow protection.
pub const MAX_SEARCH_DEPTH_CAP: usize = DEFAULT_MAX_SEARCH_DEPTH;

// Bit-packed hand layout inside `u32` (values 0..=MAX_HAND[k], separated by 1
// zero guard bit above each field so subtraction borrow propagation detects any
// componentwise `<` via `(a.wrapping_sub(b) & HAND_BORROW_MASK) != 0`).
const HAND_SHIFTS: [u32; 7] = [0, 6, 10, 14, 18, 22, 25];
const HAND_MASKS: [u8; 7] = [31, 7, 7, 7, 7, 3, 3];
const HAND_BORROW_MASK: u32 =
    (1 << 5) | (1 << 9) | (1 << 13) | (1 << 17) | (1 << 21) | (1 << 24) | (1 << 27);

#[inline]
pub fn pack_hand(h: &[u8; 7]) -> u32 {
    let mut v = 0u32;
    let mut k = 0;
    while k < 7 {
        let clamped = if h[k] > HAND_MASKS[k] {
            HAND_MASKS[k]
        } else {
            h[k]
        };
        v |= u32::from(clamped) << HAND_SHIFTS[k];
        k += 1;
    }
    v
}

#[inline]
pub fn unpack_hand(v: u32) -> [u8; 7] {
    let mut out = [0u8; 7];
    let mut k = 0;
    while k < 7 {
        out[k] = ((v >> HAND_SHIFTS[k]) as u8) & HAND_MASKS[k];
        k += 1;
    }
    out
}

/// True iff `a[k] >= b[k]` for all 7 hand piece kinds in O(1).
#[inline]
pub fn hand_geq(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) & HAND_BORROW_MASK) == 0
}

#[inline]
fn hand_kind_index(hk: HandKind) -> usize {
    hk as usize
}

/// Adjust a packed hand for the mover side after playing `mv`: a drop
/// decrements the dropped kind, a capture increments the captured kind.
/// Ported from the Stage 6 tt_dfpn for the BoundedTtDfpn table.
#[inline]
pub(crate) fn adjust_packed_hand_forward(bits: u32, mv: Move, captured: Option<Piece>) -> u32 {
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hk as usize;
            let shift = HAND_SHIFTS[idx];
            let mask = u32::from(HAND_MASKS[idx]);
            if ((bits >> shift) & mask) > 0 {
                return bits - (1u32 << shift);
            }
        }
    } else if let Some(cap) = captured {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let idx = hk as usize;
            let shift = HAND_SHIFTS[idx];
            let mask = u32::from(HAND_MASKS[idx]);
            if ((bits >> shift) & mask) < mask {
                return bits + (1u32 << shift);
            }
        }
    }
    bits
}

/// Pack a `Move` into `u16` (`0` means `None`).
/// Bits `0..7`: `to` (0..81), `7..14`: `from` (0..81) or `81 + drop_hk`,
/// `14`: promote, `15`: valid (`1`).
#[inline]
pub(crate) fn pack_move(mv: Option<Move>) -> u16 {
    let Some(m) = mv else {
        return 0;
    };
    let to = u16::from(m.to) & 0x7F;
    let from_field = match m.from {
        Some(f) => u16::from(f) & 0x7F,
        None => {
            let hk = m
                .drop_kind
                .and_then(|k| k.as_hand_kind())
                .map_or(0, hand_kind_index);
            81 + hk as u16
        }
    };
    let prom = u16::from(m.promote) << 14;
    (1u16 << 15) | prom | (from_field << 7) | to
}

#[inline]
pub(crate) fn unpack_move(raw: u16) -> Option<Move> {
    if (raw & (1u16 << 15)) == 0 {
        return None;
    }
    let to = (raw & 0x7F) as Square;
    if to >= 81 {
        return None;
    }
    let from_field = (raw >> 7) & 0x7F;
    let promote = ((raw >> 14) & 1) != 0;
    if from_field < 81 {
        Some(Move {
            from: Some(from_field as Square),
            to,
            promote,
            drop_kind: None,
        })
    } else {
        let idx = (from_field - 81) as usize;
        let hk = HandKind::ALL.get(idx)?;
        Some(Move {
            from: None,
            to,
            promote: false,
            drop_kind: Some(hk.to_piece_kind()),
        })
    }
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct TtEntry {
    key_lo: u64,
    key_hi: u64,
    hand_atk: u32,
    hand_def: u32,
    pn: u32,
    dn: u32,
    amount: u32,
    meta: u32,
}

const META_VALID: u32 = 1;
const META_IS_OR: u32 = 1 << 1;
const META_GEN_SHIFT: u32 = 2;
const META_GEN_MASK: u32 = 0xFF << META_GEN_SHIFT;
/// History-dependence taint of a non-terminal entry: set when the stored
/// `(pn, dn)` aggregate involved a history-dependent (`hd`) child, so a
/// later hit from a different path cannot silently present the aggregate
/// as path-independent. Always clear on terminal (`pn == 0` / `dn == 0`)
/// entries, which are only stored from hd-free aggregations.
const META_HD: u32 = 1 << 10;
const META_MV_SHIFT: u32 = 16;
/// Low 21 bits of `TtEntry::amount` store subtree visit count (clamped to
/// `AMOUNT_MASK` = 2,097,151); high 11 bits store Kishimoto TCA `min_dist`
/// (minimum distance from root, 0..=2047, covering 1525-ply Mikrokosmos).
const AMOUNT_MASK: u32 = (1 << 21) - 1;
const MIN_DIST_SHIFT: u32 = 21;
const MIN_DIST_MAX: u16 = 0x7FF;

pub(crate) fn env_flag_default_on(name: &str) -> bool {
    std::env::var(name)
        .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
        .unwrap_or(true)
}

impl TtEntry {
    #[inline]
    fn valid(self) -> bool {
        (self.meta & META_VALID) != 0
    }

    #[inline]
    fn is_or(self) -> bool {
        (self.meta & META_IS_OR) != 0
    }

    #[inline]
    fn generation(self) -> u8 {
        ((self.meta & META_GEN_MASK) >> META_GEN_SHIFT) as u8
    }

    #[inline]
    fn best_mv(self) -> Option<Move> {
        unpack_move((self.meta >> META_MV_SHIFT) as u16)
    }

    #[inline]
    fn hd(self) -> bool {
        (self.meta & META_HD) != 0
    }

    #[inline]
    fn amount_val(self) -> u32 {
        self.amount & AMOUNT_MASK
    }

    #[inline]
    fn min_dist(self) -> u16 {
        ((self.amount >> MIN_DIST_SHIFT) & u32::from(MIN_DIST_MAX)) as u16
    }

    #[inline]
    fn pack_amount_dist(amount: u32, min_dist: u16) -> u32 {
        amount.min(AMOUNT_MASK) | (u32::from(min_dist.min(MIN_DIST_MAX)) << MIN_DIST_SHIFT)
    }

    fn pack_meta(is_or: bool, generation: u8, best_mv: Option<Move>, hd: bool) -> u32 {
        META_VALID
            | (u32::from(is_or) << 1)
            | (u32::from(generation) << META_GEN_SHIFT)
            | if hd { META_HD } else { 0 }
            | (u32::from(pack_move(best_mv)) << META_MV_SHIFT)
    }
}

enum LookupHit {
    Proven {
        proof_hand: ([u8; 7], [u8; 7]),
        best_mv: Option<Move>,
        via_dom: bool,
    },
    Disproven {
        atk_cap: [u8; 7],
        def_need: [u8; 7],
        via_dom: bool,
    },
    Exact {
        pn: u32,
        dn: u32,
        best_mv: Option<Move>,
        /// History-dependence taint recorded on the entry (see `META_HD`).
        hd: bool,
        min_dist: u16,
    },
    Miss,
}

const CLUSTER_WAYS: usize = 8;
type Cluster = [TtEntry; CLUSTER_WAYS];

/// Fixed-memory transposition table of the unbounded TT engine.
///
/// This type is deliberately **private to this module**: `TtSolver` is its
/// sole owner, and no other search can name, hold, or share a `TtTable`.
/// In particular the depth-bounded search (`BoundedDfpn` in
/// `src/shortest.rs`) works on remaining-plies semantics that TT keys do
/// not encode; sharing a table between the two would be structurally
/// unsound, so the prohibition is enforced by visibility (type level),
/// not by convention.
struct TtTable {
    clusters: Vec<Cluster>,
    mask: usize,
    generation: u8,
    stored_entries: usize,
    use_small_tree_gc: bool,
    gc_next_trigger: usize,
    gc_count: u64,
    hits: Cell<u64>,
    misses: Cell<u64>,
    stores: Cell<u64>,
    replacements: Cell<u64>,
}

impl TtTable {
    fn with_mb(mb: usize) -> Self {
        let cluster_bytes = std::mem::size_of::<Cluster>();
        let target_bytes = mb.max(1).saturating_mul(1024 * 1024);
        let max_clusters = (target_bytes / cluster_bytes).max(1024);
        let mut num_clusters = 1024usize;
        while num_clusters.saturating_mul(2) <= max_clusters {
            num_clusters *= 2;
        }
        Self::with_cluster_pow2(num_clusters)
    }

    fn with_clusters_for_test(clusters_pow2: usize) -> Self {
        let n = clusters_pow2.next_power_of_two().max(1);
        Self::with_cluster_pow2(n)
    }

    fn with_cluster_pow2(num_clusters: usize) -> Self {
        let cap = num_clusters * CLUSTER_WAYS;
        Self {
            clusters: vec![[TtEntry::default(); CLUSTER_WAYS]; num_clusters],
            mask: num_clusters - 1,
            generation: 0,
            stored_entries: 0,
            use_small_tree_gc: env_flag_default_on("RT_SMALL_TREE_GC"),
            gc_next_trigger: (cap * 3) / 4,
            gc_count: 0,
            hits: Cell::new(0),
            misses: Cell::new(0),
            stores: Cell::new(0),
            replacements: Cell::new(0),
        }
    }

    /// Small-Tree GC: sweep small-`amount` non-terminal entries when occupancy
    /// reaches `gc_next_trigger`, freeing space so hot clusters stop evicting
    /// large subtrees or terminal bounds. Terminal entries (`pn == 0 || dn == 0`)
    /// are NEVER deleted, preserving proof/disproof soundness and extraction.
    #[cold]
    fn gc_small_trees(&mut self) {
        let cap = self.capacity_entries();
        if cap == 0 {
            return;
        }
        let target_free = (cap / 4).max(1);
        let mut freed = 0usize;
        let mut level = 1u32;
        while freed < target_free && level <= 64 {
            for c in &mut self.clusters {
                for e in c.iter_mut() {
                    if e.valid() && e.pn != 0 && e.dn != 0 && e.amount_val() <= level {
                        *e = TtEntry::default();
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

    fn clear(&mut self) {
        let cap = self.capacity_entries();
        self.generation = self.generation.wrapping_add(1);
        for c in &mut self.clusters {
            for e in c.iter_mut() {
                *e = TtEntry::default();
            }
        }
        self.stored_entries = 0;
        self.gc_next_trigger = (cap * 3) / 4;
        self.gc_count = 0;
        self.hits.set(0);
        self.misses.set(0);
        self.stores.set(0);
        self.replacements.set(0);
    }

    fn hits(&self) -> u64 {
        self.hits.get()
    }
    fn misses(&self) -> u64 {
        self.misses.get()
    }
    fn stores(&self) -> u64 {
        self.stores.get()
    }
    fn replacements(&self) -> u64 {
        self.replacements.get()
    }

    fn stored_entries(&self) -> usize {
        self.stored_entries
    }

    #[allow(dead_code)]
    fn capacity_entries(&self) -> usize {
        self.clusters.len() * CLUSTER_WAYS
    }

    #[inline]
    fn cluster_idx(&self, key_lo: u64) -> usize {
        (key_lo as usize) & self.mask
    }

    #[inline(always)]
    fn prefetch(&self, key_lo: u64) {
        let idx = self.cluster_idx(key_lo);
        let ptr = (&self.clusters[idx] as *const Cluster).cast::<u8>();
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

    #[inline]
    fn lookup(
        &self,
        board: &Board,
        attacker_color: Color,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        self.lookup_keys(
            board.board_hash,
            board.board_hash2,
            pack_hand(board.hand(attacker_color)),
            pack_hand(board.hand(attacker_color.opp())),
            is_or,
            use_dominance,
        )
    }

    fn lookup_keys(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        let hit = self.lookup_keys_inner(key_lo, key_hi, cur_atk, cur_def, is_or, use_dominance);
        if matches!(&hit, LookupHit::Miss) {
            self.misses.set(self.misses.get() + 1);
        } else {
            self.hits.set(self.hits.get() + 1);
        }
        hit
    }

    fn lookup_keys_inner(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        let cluster = &self.clusters[self.cluster_idx(key_lo)];
        let mut exact_slot: Option<TtEntry> = None;
        for &e in cluster {
            if !e.valid() || e.key_lo != key_lo || e.key_hi != key_hi || e.is_or() != is_or {
                continue;
            }
            if use_dominance {
                if e.pn == 0 && hand_geq(cur_atk, e.hand_atk) && hand_geq(e.hand_def, cur_def) {
                    return LookupHit::Proven {
                        proof_hand: (unpack_hand(e.hand_atk), unpack_hand(e.hand_def)),
                        best_mv: e.best_mv(),
                        via_dom: e.hand_atk != cur_atk || e.hand_def != cur_def,
                    };
                }
                if e.dn == 0 && hand_geq(e.hand_atk, cur_atk) && hand_geq(cur_def, e.hand_def) {
                    return LookupHit::Disproven {
                        atk_cap: unpack_hand(e.hand_atk),
                        def_need: unpack_hand(e.hand_def),
                        via_dom: e.hand_atk != cur_atk || e.hand_def != cur_def,
                    };
                }
            }
            if e.hand_atk == cur_atk && e.hand_def == cur_def {
                exact_slot = Some(e);
            }
        }

        if let Some(e) = exact_slot {
            if e.pn == 0 {
                return LookupHit::Proven {
                    proof_hand: (unpack_hand(e.hand_atk), unpack_hand(e.hand_def)),
                    best_mv: e.best_mv(),
                    via_dom: false,
                };
            }
            if e.dn == 0 {
                return LookupHit::Disproven {
                    atk_cap: unpack_hand(e.hand_atk),
                    def_need: unpack_hand(e.hand_def),
                    via_dom: false,
                };
            }
            return LookupHit::Exact {
                pn: e.pn,
                dn: e.dn,
                best_mv: e.best_mv(),
                hd: e.hd(),
                min_dist: e.min_dist(),
            };
        }

        LookupHit::Miss
    }

    #[allow(clippy::too_many_arguments)]
    fn store(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        pn: u32,
        dn: u32,
        amount: u32,
        best_mv: Option<Move>,
        use_dominance: bool,
        hd: bool,
    ) {
        self.store_with_dist(
            key_lo,
            key_hi,
            is_or,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount,
            MIN_DIST_MAX,
            best_mv,
            use_dominance,
            hd,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn store_with_dist(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        pn: u32,
        dn: u32,
        amount: u32,
        min_dist: u16,
        best_mv: Option<Move>,
        use_dominance: bool,
        hd: bool,
    ) {
        if self.use_small_tree_gc && self.stored_entries >= self.gc_next_trigger {
            self.gc_small_trees();
        }
        // History-dependence taint is only meaningful on non-terminal
        // entries; terminal values are hd-free by the store-time invariant.
        let hd = hd && pn != 0 && dn != 0;
        self.stores.set(self.stores.get() + 1);
        let gen = self.generation;
        let idx = self.cluster_idx(key_lo);
        let cluster = &mut self.clusters[idx];

        let mut empty_slot: Option<usize> = None;
        let mut worst_slot: usize = 0;
        let mut worst_prio: u64 = u64::MAX;

        for (i, e) in cluster.iter_mut().enumerate() {
            if !e.valid() {
                if empty_slot.is_none() {
                    empty_slot = Some(i);
                }
                continue;
            }
            if e.key_lo == key_lo && e.key_hi == key_hi && e.is_or() == is_or {
                if e.hand_atk == hand_atk && e.hand_def == hand_def {
                    if (e.pn == 0 && pn > 0) || (e.dn == 0 && dn > 0) {
                        return;
                    }
                    let kept_dist = e.min_dist().min(min_dist);
                    if e.pn == 0 && pn == 0 && e.best_mv().is_some() {
                        e.amount = TtEntry::pack_amount_dist(e.amount_val().max(amount), kept_dist);
                        return;
                    }
                    let kept_mv = best_mv.or_else(|| e.best_mv());
                    let new_amt = if e.generation() == gen {
                        e.amount_val().max(amount)
                    } else {
                        amount
                    };
                    e.pn = pn;
                    e.dn = dn;
                    e.amount = TtEntry::pack_amount_dist(new_amt, kept_dist);
                    e.meta = TtEntry::pack_meta(is_or, gen, kept_mv, hd);
                    return;
                }
                if use_dominance {
                    if pn == 0 && e.pn == 0 {
                        if hand_geq(hand_atk, e.hand_atk) && hand_geq(e.hand_def, hand_def) {
                            return;
                        }
                        if hand_geq(e.hand_atk, hand_atk) && hand_geq(hand_def, e.hand_def) {
                            let kept_mv = best_mv.or_else(|| e.best_mv());
                            let kept_dist = e.min_dist().min(min_dist);
                            *e = TtEntry {
                                key_lo,
                                key_hi,
                                hand_atk,
                                hand_def,
                                pn: 0,
                                dn: INF,
                                amount: TtEntry::pack_amount_dist(
                                    e.amount_val().max(amount),
                                    kept_dist,
                                ),
                                meta: TtEntry::pack_meta(is_or, gen, kept_mv, false),
                            };
                            return;
                        }
                    }
                    if dn == 0 && e.dn == 0 {
                        if hand_geq(e.hand_atk, hand_atk) && hand_geq(hand_def, e.hand_def) {
                            return;
                        }
                        if hand_geq(hand_atk, e.hand_atk) && hand_geq(e.hand_def, hand_def) {
                            let kept_dist = e.min_dist().min(min_dist);
                            *e = TtEntry {
                                key_lo,
                                key_hi,
                                hand_atk,
                                hand_def,
                                pn: INF,
                                dn: 0,
                                amount: TtEntry::pack_amount_dist(
                                    e.amount_val().max(amount),
                                    kept_dist,
                                ),
                                meta: TtEntry::pack_meta(is_or, gen, best_mv, false),
                            };
                            return;
                        }
                    }
                }
            }
            let is_term = u64::from(e.pn == 0 || e.dn == 0);
            let same_gen = u64::from(e.generation() == gen);
            let prio = (is_term << 40) | (same_gen << 39) | u64::from(e.amount_val());
            if prio < worst_prio {
                worst_prio = prio;
                worst_slot = i;
            }
        }

        let target = if let Some(slot) = empty_slot {
            self.stored_entries += 1;
            slot
        } else {
            worst_slot
        };
        let replaced = cluster[target].valid()
            && !(cluster[target].key_lo == key_lo
                && cluster[target].key_hi == key_hi
                && cluster[target].is_or() == is_or
                && cluster[target].hand_atk == hand_atk
                && cluster[target].hand_def == hand_def);
        if replaced {
            self.replacements.set(self.replacements.get() + 1);
        }
        cluster[target] = TtEntry {
            key_lo,
            key_hi,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount: TtEntry::pack_amount_dist(amount, min_dist),
            meta: TtEntry::pack_meta(is_or, gen, best_mv, hd),
        };
    }
}

#[inline]
fn mirror_sq(sq: Square) -> Square {
    (sq / 9) * 9 + (8 - (sq % 9))
}

#[inline]
fn mirror_move(mv: Move) -> Move {
    Move {
        from: mv.from.map(mirror_sq),
        to: mirror_sq(mv.to),
        promote: mv.promote,
        drop_kind: mv.drop_kind,
    }
}

fn is_horizontally_symmetric(board: &Board) -> bool {
    if let Some(ksq) = board.king_sq(Color::White) {
        if ksq % 9 != 4 {
            return false;
        }
    }
    if let Some(ksq) = board.king_sq(Color::Black) {
        if ksq % 9 != 4 {
            return false;
        }
    }
    for rank in 0..9 {
        let base = rank * 9;
        for file in 0..4 {
            if board.squares[base + file] != board.squares[base + (8 - file)] {
                return false;
            }
        }
    }
    true
}

fn filter_mirror_duplicate_checks(moves: Vec<Move>) -> Vec<Move> {
    let mut kept = Vec::with_capacity(moves.len());
    for mv in moves {
        let mm = mirror_move(mv);
        if mv == mm || !kept.contains(&mm) {
            kept.push(mv);
        }
    }
    kept
}

/// Adjust a mover-hand bound (`atk_need` or `atk_cap`) backward across an OR
/// move `mv` played from `parent` (where `captured` is the piece originally at `mv.to`).
#[inline]
pub(crate) fn adjust_atk_hand_back_or(
    mv: Move,
    captured: Option<Piece>,
    child_atk: [u8; 7],
) -> [u8; 7] {
    let mut hand = child_atk;
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hand_kind_index(hk);
            hand[idx] = hand[idx].saturating_add(1).min(MAX_HAND[idx]);
        }
    } else if let Some(cap) = captured {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let idx = hand_kind_index(hk);
            hand[idx] = hand[idx].saturating_sub(1);
        }
    }
    hand
}

/// Adjust a defender-hand bound (`def_cap` or `def_need`) backward across an
/// AND evasion `mv` played from `parent` (where `captured` was at `mv.to`).
#[inline]
pub(crate) fn adjust_def_hand_back_and(
    mv: Move,
    captured: Option<Piece>,
    child_def: [u8; 7],
) -> [u8; 7] {
    let mut hand = child_def;
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hand_kind_index(hk);
            hand[idx] = hand[idx].saturating_add(1).min(MAX_HAND[idx]);
        }
    } else if let Some(cap) = captured {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let idx = hand_kind_index(hk);
            hand[idx] = hand[idx].saturating_sub(1);
        }
    }
    hand
}

/// Upward-generalized defender proof cap at a checkmated AND leaf.
pub(crate) fn proof_def_cap_at_mated(board: &Board, cur_def: &[u8; 7]) -> [u8; 7] {
    let mut cap = [0u8; 7];
    for (k, &hk) in HandKind::ALL.iter().enumerate() {
        cap[k] = if cur_def[k] > 0 || !can_drop_interposition_of_kind(board, hk) {
            MAX_HAND[k]
        } else {
            0
        };
    }
    cap
}

/// O(1) static df-pn+ initial `(pn, dn)` for a newly created AND child
/// (`child` is post-move; `captured` is `undo.captured`) without cloning `parent`.
pub(crate) fn static_eval_and_post(
    child: &Board,
    mv: Move,
    captured: Option<Piece>,
    def_color: Color,
) -> (u32, u32) {
    const UNIT: u32 = 2;
    let atk_color = def_color.opp();
    let mut pn = UNIT;
    let mut dn = UNIT;
    let to = mv.to;
    let atk_sup = count_attackers_on(child, to, atk_color) + 1;
    let def_sup = count_attackers_on(child, to, def_color);
    if def_sup >= 2 {
        pn += UNIT;
    }
    if atk_sup > def_sup {
        dn += UNIT;
    } else if let Some(cap) = captured {
        if matches!(
            cap.kind,
            PieceKind::Gold
                | PieceKind::Silver
                | PieceKind::Tokin
                | PieceKind::PromotedLance
                | PieceKind::PromotedKnight
                | PieceKind::PromotedSilver
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            dn += UNIT;
        } else {
            pn += UNIT;
        }
    } else {
        pn += UNIT;
    }
    if let Some(ksq) = child.king_sq(def_color) {
        let kf = file_of(ksq);
        let kr = rank_of(ksq);
        let moved_pc = child.squares[to as usize];
        let mut escapes = 0u32;
        for df in -1..=1 {
            for dr in -1..=1 {
                if df == 0 && dr == 0 {
                    continue;
                }
                let Some(nsq) = make_sq(kf + df, kr + dr) else {
                    continue;
                };
                if child.squares[nsq as usize].is_some_and(|p| p.color == def_color) {
                    continue;
                }
                if moved_pc.is_some_and(|mp| piece_attacks_square(child, to, mp, nsq)) {
                    continue;
                }
                escapes += 1;
            }
        }
        if escapes <= 1 {
            dn += UNIT;
        } else if escapes >= 4 {
            pn += UNIT;
        }
        let tf = file_of(to);
        let tr = rank_of(to);
        if ((tf - kf).abs() > 1 || (tr - kr).abs() > 1)
            && (mv.from.is_none()
                || moved_pc.is_some_and(|mp| piece_attacks_square(child, to, mp, ksq)))
        {
            pn += UNIT;
        }
    }
    (pn, dn)
}

/// O(1) static df-pn+ initial `(pn, dn)` for a newly created OR child
/// (`child` is post-evasion; `captured` is `undo.captured`, `was_king_move` was
/// checked before `make_move`).
pub(crate) fn static_eval_or_post(
    child: &Board,
    mv: Move,
    captured: Option<Piece>,
    was_king_move: bool,
    def_color: Color,
) -> (u32, u32) {
    let atk_color = def_color.opp();
    if captured.is_some() {
        return (4, 2);
    }
    if was_king_move {
        let tf = file_of(mv.to);
        let tr = rank_of(mv.to);
        let mut escapes = 0u32;
        for df in -1..=1 {
            for dr in -1..=1 {
                if df == 0 && dr == 0 {
                    continue;
                }
                let Some(nsq) = make_sq(tf + df, tr + dr) else {
                    continue;
                };
                if !child.squares[nsq as usize].is_some_and(|p| p.color == def_color) {
                    escapes += 1;
                }
            }
        }
        return if escapes >= 4 {
            (4, 2)
        } else if escapes <= 1 {
            (2, 4)
        } else {
            (2, 2)
        };
    }
    let atk_sup = count_attackers_on(child, mv.to, atk_color);
    let def_sup = count_attackers_on(child, mv.to, def_color) + 1;
    if atk_sup < def_sup {
        (4, 2)
    } else {
        (2, 4)
    }
}

#[derive(Clone)]
struct ChildState {
    mv: Move,
    captured: Option<Piece>,
    hash: u64,
    board_hash: u64,
    board_hash2: u64,
    atk_bits: u32,
    def_bits: u32,
    pn: u32,
    dn: u32,
    hd: bool,
    ph: Option<([u8; 7], [u8; 7])>,
    dh: Option<([u8; 7], [u8; 7])>,
    min_dist: u16,
    reprove_blocked: bool,
}

type SearchNodeOut = (
    u32,
    u32,
    bool,
    Option<([u8; 7], [u8; 7])>,
    Option<([u8; 7], [u8; 7])>,
);

/// Raw outcome of the TT search, **unverified**. A raw `Mate` / `NoMate`
/// rests on TT entries and hand-dominance transfers whose internal
/// invariants are engineering claims, not proof; it must never be
/// presented to a consumer as a definite verdict. Use
/// [`TtSolver::solve_verified`] for verdicts that carry an independently
/// verified certificate ([`TtVerifiedVerdict`]).
///
/// Public-scope restriction (finding F5): in the default build no
/// public entry point returns this verdict as the outcome of a search.
/// It is reachable only as diagnostic data inside [`TtVerifiedStats`]
/// (what the raw search claimed, for downgrade accounting) and through
/// the feature-gated research entry point
/// `TtSolver::solve_unverified` (feature `research-tt-raw`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtRawVerdict {
    Mate,
    NoMate,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct TtSearchStats {
    pub verdict: TtRawVerdict,
    pub visits: u64,
    pub tt_entries: usize,
    pub max_depth: usize,
    pub depth_limited: bool,
    pub dom_proof_hits: u64,
    pub dom_disproof_hits: u64,
    pub proof_ms: u128,
    pub proof_us: u64,
    pub tt_hits: u64,
    pub tt_misses: u64,
    pub tt_stores: u64,
    pub tt_replacements: u64,
    pub depth_visits: Vec<u64>,
    pub est_calls: u64,
    pub est_ns: u64,
    pub est_calls_by_depth: Vec<u64>,
    pub est_ns_by_depth: Vec<u64>,
    pub pn_trace: Vec<(u64, u32, u32)>,
}

/// A positional defender strategy certifying `NoMate` under the engine
/// model (repetition = attacker failure): a set of positions closed under
/// every legal checking move at attacker (OR) nodes and under one chosen
/// legal evasion at defender (AND) nodes. Cycles are permitted: following
/// the recorded choices, the defender avoids mate forever or reaches an
/// OR position with no checking move. Verify with
/// [`verify_disproof_certificate`]; the certificate is self-contained and
/// its verification never consults a transposition table.
#[derive(Clone)]
pub struct DisproofCertificate {
    attacker: Color,
    /// AND-node key -> chosen legal evasion.
    choices: HashMap<ExactBoardKey, Move>,
    /// All OR-node keys in the strategy.
    or_nodes: HashSet<ExactBoardKey>,
    /// All AND-node keys in the strategy.
    and_nodes: HashSet<ExactBoardKey>,
}

impl DisproofCertificate {
    pub fn attacker(&self) -> Color {
        self.attacker
    }

    /// Number of certified positions (OR + AND).
    pub fn len(&self) -> usize {
        self.or_nodes.len() + self.and_nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.or_nodes.is_empty() && self.and_nodes.is_empty()
    }
}

/// Approximate live byte footprint of a [`DisproofCertificate`]'s
/// collections. Used for shared memory-budget enforcement across TT
/// certification (issue #32 / finding F4): certificate extraction and
/// replay verification charge this metric against one shared `Control`.
fn disproof_cert_bytes(cert: &DisproofCertificate) -> usize {
    let key = std::mem::size_of::<ExactBoardKey>();
    cert.or_nodes
        .len()
        .saturating_mul(key)
        .saturating_add(cert.and_nodes.len().saturating_mul(key))
        .saturating_add(
            cert.choices
                .len()
                .saturating_mul(key.saturating_add(std::mem::size_of::<Move>())),
        )
}

/// A verdict of [`TtSolver::solve_verified`]. Definite variants carry the
/// certificate that an independent replay-based verifier accepted, so a
/// consumer never receives a bare definite claim from the TT engine.
#[derive(Clone)]
pub enum TtVerifiedVerdict {
    Mate(Arc<ProofDag>),
    NoMate(DisproofCertificate),
    Unknown,
}

#[derive(Clone)]
pub struct TtVerifiedStats {
    pub verdict: TtVerifiedVerdict,
    /// The underlying raw (unverified) search outcome and statistics.
    /// Diagnostic data only: it records what the raw search claimed
    /// (used for downgrade accounting and performance measurement) and
    /// is **not** a verdict; `verdict` is the only determination in
    /// this struct.
    pub raw: TtSearchStats,
    /// True if on-demand re-proving inside `extract_proof_dag` hit the
    /// recursion depth limit during certification. Diagnostic data only;
    /// it does not alter the verified verdict.
    pub reprove_depth_limited: bool,
    /// Single-pass strict verification witness (`upper_bound`, `pv`) produced
    /// during `certify_raw` for `TtVerifiedVerdict::Mate`, avoiding redundant
    /// re-traversal of the exact same `ProofDag` in `DfpnSolver::solve_inner_tt`.
    pub(crate) verified_proof: Option<crate::proof::VerifiedProof>,
}

/// Independently verify a [`DisproofCertificate`] for `root` by replaying
/// real board transitions. Uses no transposition table, no hand
/// dominance, and no hash-only identity: child positions are rebuilt with
/// `Board::apply` and re-keyed with `ExactBoardKey::from_board`.
///
/// Checks, for the strategy rooted at `root`:
/// - every OR position is attacker-to-move and every one of its legal
///   checking moves leads to an AND position in the certificate;
/// - every AND position is defender-to-move, has a recorded choice that
///   is a legal evasion, and that choice leads to an OR position in the
///   certificate (in particular a checkmated AND position, which has no
///   legal evasion, can never be certified);
/// - every certificate position is reachable from `root` this way.
pub fn verify_disproof_certificate(
    root: &Board,
    cert: &DisproofCertificate,
    ctl: &mut Control,
) -> Result<bool, StopReason> {
    if cert.attacker != root.turn {
        return Ok(false);
    }
    let root_key = ExactBoardKey::from_board(root);
    if !cert.or_nodes.contains(&root_key) {
        return Ok(false);
    }
    let mut boards: HashMap<ExactBoardKey, Board> = HashMap::new();
    boards.insert(root_key, root.clone());
    let mut seen: HashSet<ExactBoardKey> = HashSet::new();
    let mut stack: Vec<(ExactBoardKey, bool)> = vec![(root_key, true)];
    while let Some((key, is_or)) = stack.pop() {
        if !seen.insert(key) {
            continue;
        }
        ctl.step()?;
        let boards_bytes = boards
            .len()
            .saturating_mul(std::mem::size_of::<Board>() + std::mem::size_of::<ExactBoardKey>())
            .saturating_add(
                seen.len()
                    .saturating_mul(std::mem::size_of::<ExactBoardKey>()),
            );
        ctl.check_memory(boards_bytes)?;
        let board = boards
            .get(&key)
            .expect("every queued key has a replayed board")
            .clone();
        if is_or {
            if board.turn != cert.attacker {
                return Ok(false);
            }
            for mv in checking_moves(&board) {
                let child = board.apply(mv);
                let ck = ExactBoardKey::from_board(&child);
                if !cert.and_nodes.contains(&ck) {
                    return Ok(false);
                }
                boards.entry(ck).or_insert(child);
                stack.push((ck, false));
            }
        } else {
            if board.turn == cert.attacker {
                return Ok(false);
            }
            let Some(&mv) = cert.choices.get(&key) else {
                return Ok(false);
            };
            let (real, inter) = evasion_moves(&board);
            if !real.contains(&mv) && !inter.contains(&mv) {
                return Ok(false);
            }
            let child = board.apply(mv);
            let ck = ExactBoardKey::from_board(&child);
            if !cert.or_nodes.contains(&ck) {
                return Ok(false);
            }
            boards.entry(ck).or_insert(child);
            stack.push((ck, true));
        }
    }
    Ok(seen.len() == cert.len())
}

/// A certified (terminal) disproof fact exported from the proof TT
/// (see [`TtSolver::export_disproof_facts`]). The hand bounds are
/// attacker-relative packed hands, verbatim from the TT entry: the
/// fact certifies "no forced mate" for every position with the same
/// board whose attacker hand is component-wise `<= hand_atk` and
/// whose defender hand is component-wise `>= hand_def` — exactly the
/// coverage rule of the proof TT's own dominance lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TtDisproofFact {
    pub key_lo: u64,
    pub key_hi: u64,
    pub is_or: bool,
    pub hand_atk: u32,
    pub hand_def: u32,
    /// Certified subtree size recorded on the entry; used only to
    /// prioritize which facts are transferred under a count cap.
    pub amount: u32,
    /// Refuting defence move recorded on AND disproof entries (guidance
    /// hint for bounded disproof certificate extraction).
    pub best_mv: Option<Move>,
}

pub struct TtSolver {
    tt: TtTable,
    attacker_color: Color,
    use_dominance: bool,
    delayed_interpositions: bool,
    /// Experiment (shtsume port, 2026-12-03): when true, the AND-node pn
    /// and OR-node dn aggregations use shtsume's `proof_number` /
    /// `disproof_number` form (max over children + number of unsettled
    /// children - 1) instead of the classical sum. Guidance only: the
    /// terminal conditions are preserved (AND pn == 0 iff every child
    /// is proven; OR dn == 0 iff every child is disproven; the min-based
    /// sides are untouched). Default on since the 50-work bench
    /// (Issue #25, configuration DA) verified it; `RT_AGG_MAXCOUNT=0`
    /// (or `false`) restores the classical sum.
    agg_maxcount: bool,
    use_tca: bool,
    visit_budget: u64,
    max_search_depth: usize,
    depth_base: usize,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    visits: u64,
    max_depth: usize,
    dom_proof_hits: u64,
    dom_disproof_hits: u64,
    aborted: bool,
    depth_limited: bool,
    reprove_depth_limited: bool,
    profile_est: bool,
    path: Vec<u64>,
    path_counts: [u16; 256],
    child_arena: Vec<ChildState>,
    depth_visits: Vec<u64>,
    est_calls: u64,
    est_ns: u64,
    est_calls_by_depth: Vec<u64>,
    est_ns_by_depth: Vec<u64>,
    pn_trace: Vec<(u64, u32, u32)>,
    next_trace: u64,
    start: Instant,
}

impl TtSolver {
    pub fn new(tt_mb: usize) -> Self {
        Self {
            tt: TtTable::with_mb(tt_mb),
            attacker_color: Color::Black,
            use_dominance: true,
            delayed_interpositions: true,
            agg_maxcount: env_flag_default_on("RT_AGG_MAXCOUNT"),
            use_tca: env_flag_default_on("RT_TCA"),
            visit_budget: 100_000_000,
            max_search_depth: DEFAULT_MAX_SEARCH_DEPTH,
            depth_base: 0,
            stop: None,
            deadline: None,
            visits: 0,
            max_depth: 0,
            dom_proof_hits: 0,
            dom_disproof_hits: 0,
            aborted: false,
            depth_limited: false,
            reprove_depth_limited: false,
            profile_est: std::env::var_os("RT_DFPN_PROFILE").is_some(),
            path: Vec::with_capacity(256),
            path_counts: [0u16; 256],
            child_arena: Vec::with_capacity(2048),
            depth_visits: vec![0; 256],
            est_calls: 0,
            est_ns: 0,
            est_calls_by_depth: vec![0; 256],
            est_ns_by_depth: vec![0; 256],
            pn_trace: Vec::new(),
            next_trace: 1_000_000,
            start: Instant::now(),
        }
    }

    pub fn with_clusters_for_test(clusters_pow2: usize) -> Self {
        let mut s = Self::new(1);
        s.tt = TtTable::with_clusters_for_test(clusters_pow2);
        s
    }

    pub fn configure(
        &mut self,
        use_dominance: bool,
        delayed_interpositions: bool,
        visit_budget: u64,
        stop: Option<Arc<AtomicBool>>,
        deadline: Option<Instant>,
    ) {
        self.use_dominance = use_dominance;
        self.delayed_interpositions = delayed_interpositions;
        self.visit_budget = visit_budget;
        self.stop = stop;
        self.deadline = deadline;
    }

    /// Set the maximum recursion depth (in AND/OR node levels) for `search_node`
    /// (and combined `extract_rec + search_node` depth during on-demand
    /// re-proving). Reaching the limit unconditionally aborts to `Unknown`.
    ///
    /// # Safety Bound
    ///
    /// Each recursion level allocates a stack frame in `search_node` (plus
    /// `extract_rec` during on-demand re-proving). Stack safety on 2 MiB worker
    /// threads—as well as compatibility with `MAX_EXTRACT_DEPTH` (2048) and
    /// `MIN_DIST_MAX` (2047)—is only verified up to [`MAX_SEARCH_DEPTH_CAP`]
    /// (`2048`). Any `limit` above `MAX_SEARCH_DEPTH_CAP` is clamped to
    /// `MAX_SEARCH_DEPTH_CAP` so callers cannot bypass stack-overflow
    /// protection. Inspect the effective cap via [`Self::max_search_depth`].
    pub fn set_max_search_depth(&mut self, limit: usize) {
        self.max_search_depth = limit.min(MAX_SEARCH_DEPTH_CAP);
    }

    pub fn max_search_depth(&self) -> usize {
        self.max_search_depth
    }

    fn cancelled_with(&self, ext_stop: Option<&AtomicBool>) -> bool {
        if let Some(flag) = ext_stop {
            if flag.load(Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(flag) = &self.stop {
            if flag.load(Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(dl) = self.deadline {
            if Instant::now() >= dl {
                return true;
            }
        }
        false
    }

    /// Raw TT search (crate-internal). The verdict in the returned
    /// stats is **unverified** ([`TtRawVerdict`]); definite raw
    /// verdicts must not be consumed as determinations. The public
    /// boundary is [`TtSolver::solve_verified`]; research code reaches
    /// this search through `solve_unverified` (feature
    /// `research-tt-raw`). `DfpnSolver::solve_inner_tt` (PR #229 fix4)
    /// also calls this entry point directly so it can bill the raw
    /// search's executed nodes to the caller's shared [`Control`]
    /// before running [`TtSolver::certify_raw`] on that control.
    pub(crate) fn solve_raw(&mut self, board: &Board) -> TtSearchStats {
        self.tt.clear();
        self.attacker_color = board.turn;
        self.visits = 0;
        self.depth_visits.iter_mut().for_each(|v| *v = 0);
        self.est_calls = 0;
        self.est_ns = 0;
        self.est_calls_by_depth.iter_mut().for_each(|v| *v = 0);
        self.est_ns_by_depth.iter_mut().for_each(|v| *v = 0);
        self.pn_trace.clear();
        self.next_trace = 1_000_000;
        self.start = Instant::now();
        self.max_depth = 0;
        self.depth_base = 0;
        self.dom_proof_hits = 0;
        self.dom_disproof_hits = 0;
        self.aborted = false;
        self.depth_limited = false;
        self.path.clear();
        self.path_counts.fill(0);
        self.child_arena.clear();

        let mut work = board.clone();
        let t0 = Instant::now();
        let (pn, dn, hd, _, _) = self.search_node(&mut work, true, INF, INF, None, None);
        let elapsed = t0.elapsed();

        let verdict = if self.aborted {
            TtRawVerdict::Unknown
        } else if pn == 0 {
            TtRawVerdict::Mate
        } else if dn == 0 && !hd {
            TtRawVerdict::NoMate
        } else {
            TtRawVerdict::Unknown
        };

        TtSearchStats {
            verdict,
            visits: self.visits,
            tt_entries: self.tt.stored_entries(),
            max_depth: self.max_depth,
            depth_limited: self.depth_limited,
            dom_proof_hits: self.dom_proof_hits,
            dom_disproof_hits: self.dom_disproof_hits,
            proof_ms: elapsed.as_millis(),
            proof_us: elapsed.as_micros() as u64,
            tt_hits: self.tt.hits(),
            tt_misses: self.tt.misses(),
            tt_stores: self.tt.stores(),
            tt_replacements: self.tt.replacements(),
            depth_visits: self.depth_visits.clone(),
            est_calls: self.est_calls,
            est_ns: self.est_ns,
            est_calls_by_depth: self.est_calls_by_depth.clone(),
            est_ns_by_depth: self.est_ns_by_depth.clone(),
            pn_trace: self.pn_trace.clone(),
        }
    }

    /// Export the live terminal (`dn == 0`, `pn != 0`) entries of the
    /// proof TT as certified disproof facts (Method A transfer). Each
    /// fact is verbatim: the board hashes, the node kind, and the
    /// attacker-relative hand bounds under which the disproof was
    /// certified (`hand_atk` is the attacker hand cap, `hand_def` is
    /// the defender hand need), plus the certified subtree size
    /// (`amount`) used only to prioritize the transfer. Terminal
    /// entries are hd-free by the store-time invariant.
    pub fn export_disproof_facts(&self) -> Vec<TtDisproofFact> {
        let mut out = Vec::new();
        for cluster in &self.tt.clusters {
            for e in cluster {
                if e.valid() && e.dn == 0 && e.pn != 0 {
                    out.push(TtDisproofFact {
                        key_lo: e.key_lo,
                        key_hi: e.key_hi,
                        is_or: e.is_or(),
                        hand_atk: e.hand_atk,
                        hand_def: e.hand_def,
                        amount: e.amount_val(),
                        best_mv: e.best_mv(),
                    });
                }
            }
        }
        out
    }

    /// Verified solve: runs the raw search, then only returns a definite
    /// verdict together with a certificate accepted by an independent,
    /// replay-based verifier.
    ///
    /// - `Mate`: a `ProofDag` extracted from the TT and accepted by
    ///   `check_proof_dag_for_controlled` + `verify_proof_dag_covering`.
    /// - `NoMate`: a [`DisproofCertificate`] (positional defender
    ///   strategy) extracted from the TT and accepted by
    ///   [`verify_disproof_certificate`], which does not consult the TT.
    ///
    /// Any certification failure downgrades the verdict to `Unknown`.
    /// This is the only `TtSolver` entry point whose definite verdicts may
    /// be consumed as determinations.
    pub fn solve_verified(
        &mut self,
        board: &Board,
        ctl: &mut Control,
    ) -> Result<TtVerifiedStats, StopReason> {
        let raw = self.solve_raw(board);
        self.certify_raw(board, raw, ctl)
    }

    /// TEST-ONLY fault injection (feature `fault-injection`, never
    /// enabled in production builds): run the genuine raw search, then
    /// lie about its verdict and hand the falsified outcome to the same
    /// certification path [`TtSolver::solve_verified`] uses. This
    /// simulates the failure the verified boundary exists to contain —
    /// a wrong raw `Mate` / `NoMate` — and lets tests prove, at the
    /// public API boundary, that the falsified claim cannot escape as
    /// a definite verdict: certification either produces a genuine
    /// certificate for the claimed direction or downgrades to
    /// `Unknown` (see `tests/tt_fault_injection_tests.rs`).
    #[cfg(feature = "fault-injection")]
    pub fn solve_verified_with_injected_raw_verdict(
        &mut self,
        board: &Board,
        injected: TtRawVerdict,
        ctl: &mut Control,
    ) -> Result<TtVerifiedStats, StopReason> {
        let mut raw = self.solve_raw(board);
        raw.verdict = injected;
        self.certify_raw(board, raw, ctl)
    }

    /// Certification half of [`TtSolver::solve_verified`]: turn a raw
    /// search outcome into a verified verdict by extracting the
    /// certificate for the claimed direction and passing it through
    /// the independent replay-based verifiers. Any certification
    /// failure downgrades to [`TtVerifiedVerdict::Unknown`]; a control
    /// abort propagates as `Err` (callers map it to `Unknown`).
    ///
    /// Crate-internal (PR #229 fix4): `DfpnSolver::solve_inner_tt`
    /// invokes this directly on the caller's shared [`Control`] after
    /// billing the raw search's executed nodes, so the certificate
    /// extraction and verification are charged to that control and a
    /// budget exhaustion downgrades the verdict to `Unknown`.
    pub(crate) fn certify_raw(
        &mut self,
        board: &Board,
        raw: TtSearchStats,
        ctl: &mut Control,
    ) -> Result<TtVerifiedStats, StopReason> {
        self.reprove_depth_limited = false;
        let (verdict, verified_proof) = match raw.verdict {
            TtRawVerdict::Mate => match self.extract_proof_dag(board, ctl)? {
                Some((dag, _root_id)) => match crate::proof::verify_proof_dag_strict(
                    board,
                    &dag,
                    self.attacker_color,
                    ctl,
                )? {
                    Some(vp) => (TtVerifiedVerdict::Mate(Arc::new(dag)), Some(vp)),
                    None => (TtVerifiedVerdict::Unknown, None),
                },
                None => (TtVerifiedVerdict::Unknown, None),
            },
            TtRawVerdict::NoMate => match self.extract_disproof_certificate(board, ctl)? {
                Some(cert) if verify_disproof_certificate(board, &cert, ctl)? => {
                    (TtVerifiedVerdict::NoMate(cert), None)
                }
                _ => (TtVerifiedVerdict::Unknown, None),
            },
            TtRawVerdict::Unknown => (TtVerifiedVerdict::Unknown, None),
        };
        Ok(TtVerifiedStats {
            verdict,
            raw,
            reprove_depth_limited: self.reprove_depth_limited,
            verified_proof,
        })
    }

    /// Research-only access to the raw, unverified TT search
    /// ([`TtSearchStats`] carrying a [`TtRawVerdict`]).
    ///
    /// This entry point exists for benchmarks and differential studies
    /// that need to observe what the TT search claims *before*
    /// certification (e.g. `examples/tt_cert_perf.rs`). It is behind
    /// the `research-tt-raw` feature so that the default public API of
    /// this crate returns only verified verdicts
    /// ([`TtSolver::solve_verified`]); a raw `Mate` / `NoMate` is never
    /// a determination and must not be presented to consumers as one
    /// (finding F5).
    #[cfg(feature = "research-tt-raw")]
    pub fn solve_unverified(&mut self, board: &Board) -> TtSearchStats {
        self.solve_raw(board)
    }

    /// Extract a positional defender strategy (see
    /// [`DisproofCertificate`]) for a position the raw search reported as
    /// `NoMate`. The TT is used only to order candidate evasions; the
    /// extracted certificate stands on its own and must still pass
    /// [`verify_disproof_certificate`]. Returns `None` when no strategy
    /// can be extracted (e.g. the raw disproof depended on the search
    /// path, or the control budget ran out mid-extraction without an
    /// abort being signalled through `ctl`).
    pub fn extract_disproof_certificate(
        &mut self,
        root: &Board,
        ctl: &mut Control,
    ) -> Result<Option<DisproofCertificate>, StopReason> {
        self.attacker_color = root.turn;
        let attacker = self.attacker_color;
        let use_dom = self.use_dominance;
        let tt = &self.tt;
        extract_disproof_certificate_guided(root, ctl, |board| {
            match tt.lookup(board, attacker, true, use_dom) {
                LookupHit::Disproven { .. } => 0,
                LookupHit::Proven { .. } => u32::MAX,
                LookupHit::Exact { pn, dn, .. } => 1u32
                    .saturating_add(dn.min(1_000_000))
                    .saturating_sub(pn.min(1000) / 1000),
                LookupHit::Miss => 10_000,
            }
        })
    }
}

/// Extract a positional defender strategy (`DisproofCertificate`) using a
/// caller-supplied guidance priority `or_priority` (smaller value = tried first)
/// to order candidate evasions. Guidance affects ordering only; the resulting
/// certificate must always be verified independently with
/// [`verify_disproof_certificate`].
pub(crate) fn extract_disproof_certificate_guided<F>(
    root: &Board,
    ctl: &mut Control,
    mut or_priority: F,
) -> Result<Option<DisproofCertificate>, StopReason>
where
    F: FnMut(&Board) -> u32,
{
    let mut cert = DisproofCertificate {
        attacker: root.turn,
        choices: HashMap::new(),
        or_nodes: HashSet::new(),
        and_nodes: HashSet::new(),
    };
    let mut failed: HashSet<ExactBoardKey> = HashSet::new();
    let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
    let mut work = root.clone();
    let ok = extract_disproof_rec_guided(
        &mut work,
        true,
        &mut cert,
        &mut failed,
        &mut on_stack,
        ctl,
        0,
        &mut or_priority,
    )?;
    Ok(if ok { Some(cert) } else { None })
}

#[allow(clippy::too_many_arguments)]
fn extract_disproof_rec_guided<F>(
    board: &mut Board,
    is_or: bool,
    cert: &mut DisproofCertificate,
    failed: &mut HashSet<ExactBoardKey>,
    on_stack: &mut HashSet<ExactBoardKey>,
    ctl: &mut Control,
    depth: usize,
    or_priority: &mut F,
) -> Result<bool, StopReason>
where
    F: FnMut(&Board) -> u32,
{
    if depth > MAX_EXTRACT_DEPTH {
        // Depth-capped failure (finding F1): soundness is
        // unaffected (extraction success proves nothing without
        // verification); only completeness is lost, degrading the
        // verdict to Unknown.
        return Ok(false);
    }
    ctl.step()?;
    let cert_bytes = disproof_cert_bytes(cert)
        .saturating_add(
            failed
                .len()
                .saturating_mul(std::mem::size_of::<ExactBoardKey>()),
        )
        .saturating_add(
            on_stack
                .len()
                .saturating_mul(std::mem::size_of::<ExactBoardKey>()),
        );
    ctl.check_memory(cert_bytes)?;
    let key = ExactBoardKey::from_board(board);
    if (is_or && cert.or_nodes.contains(&key)) || (!is_or && cert.and_nodes.contains(&key)) {
        return Ok(true);
    }
    if failed.contains(&key) {
        return Ok(false);
    }
    if on_stack.contains(&key) {
        // Coinductive assumption: a cycle back to an ancestor is a
        // candidate repetition line. The assumption is only ever
        // discharged by the independent certificate verification;
        // extraction success alone proves nothing.
        return Ok(true);
    }
    on_stack.insert(key);
    let ok = if is_or {
        let mut all = true;
        for mv in checking_moves(board) {
            let undo = board.make_move(mv);
            let sub = extract_disproof_rec_guided(
                board,
                false,
                cert,
                failed,
                on_stack,
                ctl,
                depth + 1,
                or_priority,
            );
            board.unmake_move(mv, undo);
            if !sub? {
                all = false;
                break;
            }
        }
        all
    } else {
        let (real, inter) = evasion_moves(board);
        let mut evasions: Vec<Move> = real;
        evasions.extend(inter);
        // Guidance: prefer evasions that immediately close a cycle (`on_stack`)
        // or merge into an already-certified OR position (`cert.or_nodes`),
        // then TT-proven disproofs, then non-drop evasions (which avoid handing
        // new pieces to the attacker), then drop interpositions, ordered by
        // `or_priority` within each tier. Ordering only; every candidate is
        // still explored on failure.
        let mut scored: Vec<(u8, u32, Move)> = Vec::with_capacity(evasions.len());
        for mv in evasions {
            let undo = board.make_move(mv);
            let ck = ExactBoardKey::from_board(board);
            let (tier, prio) = if cert.or_nodes.contains(&ck) || on_stack.contains(&ck) {
                (0u8, 0u32)
            } else if failed.contains(&ck) {
                (4u8, u32::MAX)
            } else {
                let p = or_priority(board);
                if p == 0 {
                    (1u8, 0u32)
                } else if mv.from.is_some() {
                    (2u8, p)
                } else {
                    (3u8, p)
                }
            };
            board.unmake_move(mv, undo);
            scored.push((tier, prio, mv));
        }
        scored.sort_by_key(|&(tier, prio, _)| (tier, prio));
        let mut chosen = None;
        for (_, _, mv) in scored {
            let undo = board.make_move(mv);
            let sub = extract_disproof_rec_guided(
                board,
                true,
                cert,
                failed,
                on_stack,
                ctl,
                depth + 1,
                or_priority,
            );
            board.unmake_move(mv, undo);
            if sub? {
                chosen = Some(mv);
                break;
            }
        }
        match chosen {
            Some(mv) => {
                cert.choices.insert(key, mv);
                true
            }
            None => false,
        }
    };
    on_stack.remove(&key);
    if ok {
        if is_or {
            cert.or_nodes.insert(key);
        } else {
            cert.and_nodes.insert(key);
        }
    } else {
        failed.insert(key);
    }
    Ok(ok)
}

impl TtSolver {
    #[inline(always)]
    fn is_on_path(&self, hash: u64) -> bool {
        self.path_counts[(hash & 255) as usize] != 0 && self.path.contains(&hash)
    }

    #[allow(clippy::too_many_arguments)]
    fn init_child(
        &mut self,
        board: &mut Board,
        mv: Move,
        child_is_or: bool,
        parent_atk_bits: u32,
        parent_def_bits: u32,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> ChildState {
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

        let was_king_move = mv.from == board.king_sq(board.turn);
        let mut undo_opt = None;
        let reprove_blocked = if let Some(avoid) = reprove_avoid {
            let undo = board.make_move(mv);
            let blocked = avoid.contains(&ExactBoardKey::from_board(board));
            undo_opt = Some(undo);
            blocked
        } else {
            false
        };

        if self.is_on_path(child_hash) || reprove_blocked {
            if let Some(undo) = undo_opt {
                board.unmake_move(mv, undo);
            }
            return ChildState {
                mv,
                captured: parent_captured,
                hash: child_hash,
                board_hash: bh1,
                board_hash2: bh2,
                atk_bits,
                def_bits,
                pn: INF,
                dn: 0,
                hd: true,
                ph: None,
                dh: None,
                min_dist: MIN_DIST_MAX,
                reprove_blocked,
            };
        }

        match self.tt.lookup_keys(
            bh1,
            bh2,
            atk_bits,
            def_bits,
            child_is_or,
            self.use_dominance,
        ) {
            LookupHit::Proven {
                proof_hand,
                via_dom,
                ..
            } => {
                if via_dom {
                    self.dom_proof_hits += 1;
                }
                if let Some(undo) = undo_opt {
                    board.unmake_move(mv, undo);
                }
                return ChildState {
                    mv,
                    captured: parent_captured,
                    hash: child_hash,
                    board_hash: bh1,
                    board_hash2: bh2,
                    atk_bits,
                    def_bits,
                    pn: 0,
                    dn: INF,
                    hd: false,
                    ph: Some(proof_hand),
                    dh: None,
                    min_dist: MIN_DIST_MAX,
                    reprove_blocked,
                };
            }
            LookupHit::Disproven {
                atk_cap,
                def_need,
                via_dom,
            } => {
                if via_dom {
                    self.dom_disproof_hits += 1;
                }
                if let Some(undo) = undo_opt {
                    board.unmake_move(mv, undo);
                }
                return ChildState {
                    mv,
                    captured: parent_captured,
                    hash: child_hash,
                    board_hash: bh1,
                    board_hash2: bh2,
                    atk_bits,
                    def_bits,
                    pn: INF,
                    dn: 0,
                    hd: false,
                    ph: None,
                    dh: Some((atk_cap, def_need)),
                    min_dist: MIN_DIST_MAX,
                    reprove_blocked,
                };
            }
            LookupHit::Exact {
                pn,
                dn,
                hd,
                min_dist,
                ..
            } => {
                if let Some(undo) = undo_opt {
                    board.unmake_move(mv, undo);
                }
                return ChildState {
                    mv,
                    captured: parent_captured,
                    hash: child_hash,
                    board_hash: bh1,
                    board_hash2: bh2,
                    atk_bits,
                    def_bits,
                    pn: pn.min(EST_CLAMP),
                    dn: dn.min(EST_CLAMP),
                    // Propagate the recorded history-dependence taint: an
                    // aggregate computed with repetition leaves on another
                    // path must not re-enter this path as path-independent.
                    hd,
                    ph: None,
                    dh: None,
                    min_dist,
                    reprove_blocked,
                };
            }
            LookupHit::Miss => {}
        }

        let undo = match undo_opt {
            Some(u) => u,
            None => board.make_move(mv),
        };
        debug_assert_eq!(child_hash, board.hash);
        debug_assert_eq!(bh1, board.board_hash);
        debug_assert_eq!(bh2, board.board_hash2);
        debug_assert_eq!(atk_bits, pack_hand(board.hand(self.attacker_color)));
        debug_assert_eq!(def_bits, pack_hand(board.hand(self.attacker_color.opp())));

        if !child_is_or {
            debug_assert_eq!(!any_evasion(board), is_mated(board));
        }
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
                1,
                None,
                self.use_dominance,
                false,
            );
            board.unmake_move(mv, undo);
            return ChildState {
                mv,
                captured: parent_captured,
                hash: child_hash,
                board_hash: bh1,
                board_hash2: bh2,
                atk_bits,
                def_bits,
                pn: 0,
                dn: INF,
                hd: false,
                ph: Some((atk_need, def_cap)),
                dh: None,
                min_dist: MIN_DIST_MAX,
                reprove_blocked,
            };
        }

        let def_color = self.attacker_color.opp();
        let t_est = if self.profile_est {
            Some(Instant::now())
        } else {
            None
        };
        let (pn, dn) = if child_is_or {
            static_eval_or_post(board, mv, parent_captured, was_king_move, def_color)
        } else {
            static_eval_and_post(board, mv, parent_captured, def_color)
        };
        if let Some(t0) = t_est {
            self.est_calls += 1;
            let est_elapsed = t0.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
            self.est_ns += est_elapsed;
            let est_depth = (self.path.len() + 1).min(255);
            self.est_calls_by_depth[est_depth] += 1;
            self.est_ns_by_depth[est_depth] += est_elapsed;
        }
        board.unmake_move(mv, undo);
        ChildState {
            mv,
            captured: parent_captured,
            hash: child_hash,
            board_hash: bh1,
            board_hash2: bh2,
            atk_bits,
            def_bits,
            pn: pn.min(EST_CLAMP),
            dn: dn.min(EST_CLAMP),
            hd: false,
            ph: None,
            dh: None,
            min_dist: MIN_DIST_MAX,
            reprove_blocked,
        }
    }

    fn search_node(
        &mut self,
        board: &mut Board,
        is_or: bool,
        thpn: u32,
        thdn: u32,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
        ext_stop: Option<&AtomicBool>,
    ) -> SearchNodeOut {
        if self.depth_base.saturating_add(self.path.len()) >= self.max_search_depth {
            self.aborted = true;
            self.depth_limited = true;
            return (1, 1, false, None, None);
        }
        self.visits += 1;
        if self.visits > self.visit_budget
            || ((self.visits == 1 || self.visits.is_multiple_of(64))
                && self.cancelled_with(ext_stop))
        {
            self.aborted = true;
            return (1, 1, false, None, None);
        }

        let bh = board.hash;
        self.path.push(bh);
        self.path_counts[(bh & 255) as usize] += 1;
        let depth = self.path.len().min(255);
        self.depth_visits[depth] += 1;
        if self.path.len() > self.max_depth {
            self.max_depth = self.path.len();
        }
        let res = self.search_inner(board, is_or, thpn, thdn, reprove_avoid, ext_stop);
        self.path.pop();
        self.path_counts[(bh & 255) as usize] -= 1;
        res
    }

    fn search_inner(
        &mut self,
        board: &mut Board,
        is_or: bool,
        thpn: u32,
        thdn: u32,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
        ext_stop: Option<&AtomicBool>,
    ) -> SearchNodeOut {
        let visits_at_entry = self.visits;
        let cur_atk = *board.hand(self.attacker_color);
        let cur_def = *board.hand(self.attacker_color.opp());
        let cur_atk_bits = pack_hand(&cur_atk);
        let cur_def_bits = pack_hand(&cur_def);

        let hint_mv = if reprove_avoid.is_none() {
            match self
                .tt
                .lookup(board, self.attacker_color, is_or, self.use_dominance)
            {
                LookupHit::Proven {
                    proof_hand,
                    via_dom,
                    ..
                } => {
                    if via_dom {
                        self.dom_proof_hits += 1;
                    }
                    return (0, INF, false, Some(proof_hand), None);
                }
                LookupHit::Disproven {
                    atk_cap,
                    def_need,
                    via_dom,
                } => {
                    if via_dom {
                        self.dom_disproof_hits += 1;
                    }
                    return (INF, 0, false, None, Some((atk_cap, def_need)));
                }
                LookupHit::Exact { best_mv, .. } => best_mv,
                LookupHit::Miss => None,
            }
        } else {
            None
        };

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
                1,
                None,
                self.use_dominance,
                false,
            );
            return (0, INF, false, Some((atk_need, def_cap)), None);
        }

        let (mut moves, defer_start) = if is_or {
            let mut mvs = checking_moves(board);
            if mvs.is_empty() {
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
                    1,
                    None,
                    self.use_dominance,
                    false,
                );
                return (INF, 0, false, None, Some((atk_cap, def_need)));
            }
            if reprove_avoid.is_none() && is_horizontally_symmetric(board) {
                mvs = filter_mirror_duplicate_checks(mvs);
            }
            order_checking_moves(board, &mut mvs);
            let ds = mvs.len();
            (mvs, ds)
        } else if self.delayed_interpositions {
            let (real, inter) = evasion_moves(board);
            if real.is_empty() && inter.is_empty() {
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
                    1,
                    None,
                    self.use_dominance,
                    false,
                );
                return (0, INF, false, Some((atk_need, def_cap)), None);
            }
            build_delayed_evasions(board, real, inter)
        } else {
            let mvs = gen_moves(board, false);
            if mvs.is_empty() {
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
                    1,
                    None,
                    self.use_dominance,
                    false,
                );
                return (0, INF, false, Some((atk_need, def_cap)), None);
            }
            let ds = mvs.len();
            (mvs, ds)
        };

        if let Some(hmv) = hint_mv {
            if let Some(pos) = moves[..defer_start].iter().position(|&m| m == hmv) {
                moves.swap(0, pos);
            }
        }

        let initial_awake = defer_start.min(moves.len());
        if reprove_avoid.is_none() {
            for &mv in &moves[..initial_awake.min(16)] {
                self.tt.prefetch(board.peek_board_hash(mv));
            }
        }
        let child_start = self.child_arena.len();
        for &mv in &moves[..initial_awake] {
            let cs = self.init_child(board, mv, !is_or, cur_atk_bits, cur_def_bits, reprove_avoid);
            self.child_arena.push(cs);
        }
        let res = self.search_inner_loop(
            board,
            is_or,
            thpn,
            thdn,
            reprove_avoid,
            ext_stop,
            visits_at_entry,
            cur_atk,
            cur_def,
            cur_atk_bits,
            cur_def_bits,
            hint_mv,
            &moves,
            child_start,
        );
        self.child_arena.truncate(child_start);
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn search_inner_loop(
        &mut self,
        board: &mut Board,
        is_or: bool,
        mut thpn: u32,
        mut thdn: u32,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
        ext_stop: Option<&AtomicBool>,
        visits_at_entry: u64,
        cur_atk: [u8; 7],
        cur_def: [u8; 7],
        cur_atk_bits: u32,
        cur_def_bits: u32,
        hint_mv: Option<Move>,
        moves: &[Move],
        child_start: usize,
    ) -> SearchNodeOut {
        let cur_depth = (self.path.len().min(usize::from(MIN_DIST_MAX))) as u16;
        let mut loop_hd = false;
        let mut expanded_any = false;
        let mut last_best_mv: Option<Move> = hint_mv;

        loop {
            if self.aborted {
                return (1, 1, false, None, None);
            }

            let children_len = self.child_arena.len() - child_start;
            let deferred_remaining = moves.len() - children_len;
            let mut any_child_hd = false;
            let mut all_clear_or = true;

            // Fused single pass over `self.child_arena[child_start..]`:
            // computes `any_child_hd`, `(pn_n, dn_n, settled_idx)` (both
            // classical sum and `agg_maxcount`), `best_i`, and the global
            // two lowest keys `(min1_val, min1_idx, min2_val)` needed to
            // reconstruct `second_val` identically to the multi-pass loop.
            let mut mc_k = 0u32;
            let mut mc_defer_pen = 0u32;
            let mut best_i: Option<usize> = None;
            let mut best_key = INF;
            let mut min1_val = INF;
            let mut min1_idx: Option<usize> = None;
            let mut min2_val = INF;
            let mut has_old_child = false;

            let (pn_n, dn_n, settled_idx) = if is_or {
                let mut pn_min = INF;
                let mut dn_sum = 0u32;
                let mut dn_max = 0u32;
                let mut winner = None;
                for (i, c) in self.child_arena[child_start..].iter().enumerate() {
                    any_child_hd |= c.hd;
                    all_clear_or &= !c.hd && c.dh.is_some();
                    let cpn = c.pn;
                    let cdn = c.dn;
                    if cpn < pn_min {
                        pn_min = cpn;
                        if cpn == 0 {
                            winner = Some(i);
                        }
                    }
                    if self.agg_maxcount {
                        if cdn != 0 {
                            mc_k += 1;
                            if cdn > dn_max {
                                dn_max = cdn;
                            }
                        }
                    } else {
                        dn_sum = sat_add(dn_sum, cdn);
                    }
                    if cpn < min1_val {
                        min2_val = min1_val;
                        min1_val = cpn;
                        min1_idx = Some(i);
                    } else if cpn < min2_val {
                        min2_val = cpn;
                    }
                    if cpn != 0
                        && cdn != 0
                        && !c.reprove_blocked
                        && c.min_dist < MIN_DIST_MAX
                        && c.min_dist <= cur_depth
                    {
                        has_old_child = true;
                    }
                    if cpn != 0
                        && cdn != 0
                        && !c.reprove_blocked
                        && cpn < best_key
                        && !self.is_on_path(c.hash)
                    {
                        best_key = cpn;
                        best_i = Some(i);
                    }
                }
                let dn_agg = if self.agg_maxcount {
                    if mc_k == 0 {
                        0
                    } else {
                        sat_add(dn_max, mc_k - 1)
                    }
                } else {
                    dn_sum
                };
                (pn_min, dn_agg, winner)
            } else {
                let defer_pen = if deferred_remaining > 0 {
                    (deferred_remaining as u32).div_ceil(8)
                } else {
                    0
                };
                mc_defer_pen = defer_pen;
                let mut dn_min = INF;
                let mut pn_sum = defer_pen;
                let mut pn_max = 0u32;
                let mut clear_refute = None;
                let mut any_refute = None;
                for (i, c) in self.child_arena[child_start..].iter().enumerate() {
                    any_child_hd |= c.hd;
                    let cpn = c.pn;
                    let cdn = c.dn;
                    if cdn < dn_min {
                        dn_min = cdn;
                    }
                    if cdn == 0 {
                        if any_refute.is_none() {
                            any_refute = Some(i);
                        }
                        if !c.hd && c.dh.is_some() && clear_refute.is_none() {
                            clear_refute = Some(i);
                        }
                    }
                    if self.agg_maxcount {
                        if cpn != 0 {
                            mc_k += 1;
                            if cpn > pn_max {
                                pn_max = cpn;
                            }
                        }
                    } else {
                        pn_sum = sat_add(pn_sum, cpn);
                    }
                    if cdn < min1_val {
                        min2_val = min1_val;
                        min1_val = cdn;
                        min1_idx = Some(i);
                    } else if cdn < min2_val {
                        min2_val = cdn;
                    }
                    if cpn != 0
                        && cdn != 0
                        && !c.reprove_blocked
                        && c.min_dist < MIN_DIST_MAX
                        && c.min_dist <= cur_depth
                    {
                        has_old_child = true;
                    }
                    if cpn != 0
                        && cdn != 0
                        && !c.reprove_blocked
                        && cdn < best_key
                        && !self.is_on_path(c.hash)
                    {
                        best_key = cdn;
                        best_i = Some(i);
                    }
                }
                if deferred_remaining > 0 && dn_min == INF {
                    dn_min = 1;
                }
                let pn_agg = if self.agg_maxcount {
                    let agg = if mc_k == 0 {
                        0
                    } else {
                        sat_add(pn_max, mc_k - 1)
                    };
                    sat_add(defer_pen, agg)
                } else {
                    pn_sum
                };
                (pn_agg, dn_min, clear_refute.or(any_refute))
            };

            if pn_n == 0 {
                let (atk_need, def_cap, win_mv) = if is_or {
                    let wi = settled_idx.expect("OR pn==0 must have winning child");
                    let c = &self.child_arena[child_start + wi];
                    let (c_atk, c_def) = c.ph.unwrap_or((cur_atk, cur_def));
                    (
                        adjust_atk_hand_back_or(c.mv, c.captured, c_atk),
                        c_def,
                        Some(c.mv),
                    )
                } else {
                    debug_assert_eq!(self.child_arena.len() - child_start, moves.len());
                    let mut atk_need = [0u8; 7];
                    let mut def_cap = MAX_HAND;
                    for c in &self.child_arena[child_start..] {
                        let (c_atk, c_def) = c.ph.unwrap_or((cur_atk, cur_def));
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
                    (atk_need, def_cap, None)
                };
                let amount = self
                    .visits
                    .saturating_sub(visits_at_entry)
                    .clamp(1, u64::from(u32::MAX)) as u32;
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
                    amount,
                    win_mv,
                    self.use_dominance,
                    false,
                );
                return (0, INF, false, Some((atk_need, def_cap)), None);
            }

            if self.path.len() == 1 && self.visits >= self.next_trace {
                self.pn_trace
                    .push((self.start.elapsed().as_millis() as u64, pn_n, dn_n));
                self.next_trace = self.visits.saturating_add(1_000_000);
            }

            if dn_n == 0 {
                if is_or {
                    if all_clear_or {
                        let mut def_need = [0u8; 7];
                        let mut atk_cap = MAX_HAND;
                        for c in &self.child_arena[child_start..] {
                            let (c_cap, c_need) = c.dh.unwrap();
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
                        let amount =
                            self.visits
                                .saturating_sub(visits_at_entry)
                                .clamp(1, u64::from(u32::MAX)) as u32;
                        if reprove_avoid.is_none() {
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
                                amount,
                                None,
                                self.use_dominance,
                                false,
                            );
                        }
                        return (INF, 0, false, None, Some((atk_cap, def_need)));
                    }
                    return (INF, 0, true, None, None);
                } else {
                    let ri = settled_idx.expect("AND dn==0 must have refuting child");
                    let (c_hd, c_dh, c_mv, c_cap_piece) = {
                        let c = &self.child_arena[child_start + ri];
                        (c.hd, c.dh, c.mv, c.captured)
                    };
                    if !c_hd {
                        if let Some((c_cap, c_need)) = c_dh {
                            let def_need = adjust_def_hand_back_and(c_mv, c_cap_piece, c_need);
                            let amount = self
                                .visits
                                .saturating_sub(visits_at_entry)
                                .clamp(1, u64::from(u32::MAX))
                                as u32;
                            if reprove_avoid.is_none() {
                                let (ha, hd) = if self.use_dominance {
                                    (pack_hand(&c_cap), pack_hand(&def_need))
                                } else {
                                    (cur_atk_bits, cur_def_bits)
                                };
                                self.tt.store(
                                    board.board_hash,
                                    board.board_hash2,
                                    false,
                                    ha,
                                    hd,
                                    INF,
                                    0,
                                    amount,
                                    Some(c_mv),
                                    self.use_dominance,
                                    false,
                                );
                            }
                            return (INF, 0, false, None, Some((c_cap, def_need)));
                        }
                    }
                    return (INF, 0, true, None, None);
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
                    let amount = self
                        .visits
                        .saturating_sub(visits_at_entry)
                        .clamp(1, u64::from(u32::MAX)) as u32;
                    self.tt.store_with_dist(
                        board.board_hash,
                        board.board_hash2,
                        is_or,
                        cur_atk_bits,
                        cur_def_bits,
                        pn_n.min(EST_CLAMP),
                        dn_n.min(EST_CLAMP),
                        amount,
                        cur_depth,
                        last_best_mv,
                        self.use_dominance,
                        loop_hd || any_child_hd,
                    );
                    return (pn_n, dn_n, loop_hd || any_child_hd, None, None);
                }
            }

            let Some(best_i) = best_i else {
                if !is_or && deferred_remaining > 0 {
                    let next_mv = moves[children_len];
                    let cs = self.init_child(
                        board,
                        next_mv,
                        !is_or,
                        cur_atk_bits,
                        cur_def_bits,
                        reprove_avoid,
                    );
                    self.child_arena.push(cs);
                    continue;
                }
                return (pn_n, dn_n, true, None, None);
            };

            let second_val = if min1_idx == Some(best_i) {
                min2_val
            } else {
                min1_val
            };

            let best_slot = child_start + best_i;
            let (bpn, bdn, mv) = {
                let b = &self.child_arena[best_slot];
                (b.pn, b.dn, b.mv)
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
                        thdn.saturating_sub(mc_k.saturating_sub(1))
                    }
                } else {
                    sat_add(thdn.saturating_sub(dn_n), bdn)
                };
                (thpn.min(sat_add(second_val, 1)), thdn_child)
            } else {
                let thpn_child = if self.agg_maxcount {
                    if thpn >= INF {
                        INF
                    } else {
                        thpn.saturating_sub(mc_defer_pen)
                            .saturating_sub(mc_k.saturating_sub(1))
                    }
                } else {
                    sat_add(thpn.saturating_sub(pn_n), bpn)
                };
                (thpn_child, thdn.min(sat_add(second_val, 1)))
            };

            if self.agg_maxcount {
                debug_assert!(if is_or { bdn < thdn_c } else { bpn < thpn_c });
            }

            if bpn >= thpn_c || bdn >= thdn_c {
                if !is_or && deferred_remaining > 0 {
                    let next_mv = moves[children_len];
                    let cs = self.init_child(
                        board,
                        next_mv,
                        !is_or,
                        cur_atk_bits,
                        cur_def_bits,
                        reprove_avoid,
                    );
                    self.child_arena.push(cs);
                    continue;
                }
                return (pn_n, dn_n, loop_hd || any_child_hd, None, None);
            }

            expanded_any = true;
            last_best_mv = Some(mv);
            let prev = (bpn, bdn);
            let undo = board.make_move(mv);
            let (cpn, cdn, chd, cph, cdh) =
                self.search_node(board, !is_or, thpn_c, thdn_c, reprove_avoid, ext_stop);
            board.unmake_move(mv, undo);

            if self.aborted {
                return (1, 1, false, None, None);
            }

            {
                let b = &mut self.child_arena[best_slot];
                b.pn = cpn;
                b.dn = cdn;
                b.hd = chd;
                b.ph = cph;
                b.dh = cdh;
                if cpn == prev.0 && cdn == prev.1 {
                    b.reprove_blocked = true;
                    loop_hd = true;
                }
            }

            if self.use_dominance && !is_or && cpn == 0 {
                let end = self.child_arena.len();
                for idx in child_start..end {
                    if idx == best_slot {
                        continue;
                    }
                    let (pn, dn, bh1, bh2, atk_bits, def_bits) = {
                        let sib = &self.child_arena[idx];
                        (
                            sib.pn,
                            sib.dn,
                            sib.board_hash,
                            sib.board_hash2,
                            sib.atk_bits,
                            sib.def_bits,
                        )
                    };
                    if pn == 0 || dn == 0 {
                        continue;
                    }
                    if let LookupHit::Proven {
                        proof_hand,
                        via_dom,
                        ..
                    } = self
                        .tt
                        .lookup_keys(bh1, bh2, atk_bits, def_bits, true, true)
                    {
                        if via_dom {
                            self.dom_proof_hits += 1;
                        }
                        let sib = &mut self.child_arena[idx];
                        sib.pn = 0;
                        sib.dn = INF;
                        sib.hd = false;
                        sib.ph = Some(proof_hand);
                        sib.dh = None;
                    }
                }
            } else if self.use_dominance && is_or && cdn == 0 && !chd {
                let end = self.child_arena.len();
                for idx in child_start..end {
                    if idx == best_slot {
                        continue;
                    }
                    let (pn, dn, bh1, bh2, atk_bits, def_bits) = {
                        let sib = &self.child_arena[idx];
                        (
                            sib.pn,
                            sib.dn,
                            sib.board_hash,
                            sib.board_hash2,
                            sib.atk_bits,
                            sib.def_bits,
                        )
                    };
                    if pn == 0 || dn == 0 {
                        continue;
                    }
                    if let LookupHit::Disproven {
                        atk_cap,
                        def_need,
                        via_dom,
                    } = self
                        .tt
                        .lookup_keys(bh1, bh2, atk_bits, def_bits, false, true)
                    {
                        if via_dom {
                            self.dom_disproof_hits += 1;
                        }
                        let sib = &mut self.child_arena[idx];
                        sib.pn = INF;
                        sib.dn = 0;
                        sib.hd = false;
                        sib.ph = None;
                        sib.dh = Some((atk_cap, def_need));
                    }
                }
            }
        }
    }

    fn ordered_or_proof_candidates(&self, board: &mut Board) -> Vec<Move> {
        let checks = checking_moves(board);
        let hint_mv = match self
            .tt
            .lookup(board, self.attacker_color, true, self.use_dominance)
        {
            LookupHit::Proven { best_mv, .. } | LookupHit::Exact { best_mv, .. } => best_mv,
            _ => None,
        };

        let mut tt_proven_cands = Vec::new();
        for mv in checks {
            let undo = board.make_move(mv);
            let mated = !any_evasion(board);
            debug_assert_eq!(mated, is_mated(board));
            if mated {
                board.unmake_move(mv, undo);
                return vec![mv];
            }
            let proven = matches!(
                self.tt
                    .lookup(board, self.attacker_color, false, self.use_dominance),
                LookupHit::Proven { .. }
            );
            board.unmake_move(mv, undo);
            if proven {
                tt_proven_cands.push(mv);
            }
        }

        // TT hint first, then remaining proven checks.
        let mut out = Vec::with_capacity(tt_proven_cands.len());
        if let Some(hmv) = hint_mv {
            if tt_proven_cands.contains(&hmv) {
                out.push(hmv);
            }
        }
        for mv in tt_proven_cands {
            if !out.contains(&mv) {
                out.push(mv);
            }
        }
        out
    }

    /// Re-extract a strictly acyclic `ProofDag` rooted at `root` from the TT,
    /// sharing isomorphic sub-DAGs via sound `StrictHandEnvelope` dominance
    /// (transferred from `sh-rust`) and re-proving any evicted or cyclic
    /// subtrees inside the same TT on demand.
    pub fn extract_proof_dag(
        &mut self,
        root: &Board,
        ctl: &mut Control,
    ) -> Result<Option<(ProofDag, ProofId)>, StopReason> {
        self.attacker_color = root.turn;
        self.reprove_depth_limited = false;
        let mut dag = ProofDag::new();
        let mut memo: HashMap<BoardCoreKey, Vec<(ProofId, StrictHandEnvelope)>> = HashMap::new();
        let mut exact_memo: HashMap<ExactBoardKey, (ProofId, StrictHandEnvelope)> = HashMap::new();
        let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
        let mut work = root.clone();
        let Some((root_id, _)) = self.extract_rec(
            &mut work,
            true,
            &mut dag,
            &mut memo,
            &mut exact_memo,
            &mut on_stack,
            ctl,
            0,
        )?
        else {
            return Ok(None);
        };
        dag.set_root(root_id);
        Ok(Some((dag, root_id)))
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_rec(
        &mut self,
        board: &mut Board,
        is_or: bool,
        dag: &mut ProofDag,
        memo: &mut HashMap<BoardCoreKey, Vec<(ProofId, StrictHandEnvelope)>>,
        exact_memo: &mut HashMap<ExactBoardKey, (ProofId, StrictHandEnvelope)>,
        on_stack: &mut HashSet<ExactBoardKey>,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<Option<(ProofId, StrictHandEnvelope)>, StopReason> {
        if depth > MAX_EXTRACT_DEPTH {
            // Depth-capped failure (finding F1): extraction failure
            // degrades the verdict to Unknown; it can never certify
            // anything by itself.
            return Ok(None);
        }
        ctl.step()?;
        let dag_bytes = dag
            .nodes
            .len()
            .saturating_mul(std::mem::size_of::<crate::proof::ProofDagNode>())
            .saturating_add(memo.len().saturating_mul(
                std::mem::size_of::<BoardCoreKey>()
                    + std::mem::size_of::<Vec<(ProofId, StrictHandEnvelope)>>(),
            ))
            .saturating_add(exact_memo.len().saturating_mul(
                std::mem::size_of::<ExactBoardKey>()
                    + std::mem::size_of::<(ProofId, StrictHandEnvelope)>(),
            ))
            .saturating_add(
                on_stack
                    .len()
                    .saturating_mul(std::mem::size_of::<ExactBoardKey>()),
            );
        ctl.check_memory(dag_bytes)?;
        let use_env =
            hands_within_standard_bounds(board) && board.king_sq(self.attacker_color).is_none();
        let core_key = BoardCoreKey::from_board(board);
        let key = ExactBoardKey::from_board(board);
        if use_env {
            let cur_atk = pack_hand(board.hand(self.attacker_color));
            let cur_def = pack_hand(board.hand(self.attacker_color.opp()));
            if let Some(entries) = memo.get(&core_key) {
                for &(pid, env) in entries {
                    if env.covers(cur_atk, cur_def) {
                        return Ok(Some((pid, env)));
                    }
                }
            }
        }
        if let Some(&hit) = exact_memo.get(&key) {
            return Ok(Some(hit));
        }
        if !on_stack.insert(key) {
            return Ok(None);
        }

        let out = if !is_or {
            if is_mated(board) {
                Ok(Some((
                    ProofDag::MATED_ID,
                    StrictHandEnvelope::for_mated(board, self.attacker_color),
                )))
            } else {
                let (mut evs, inter) = evasion_moves(board);
                evs.extend(inter);
                if evs.is_empty() {
                    Ok(Some((
                        ProofDag::MATED_ID,
                        StrictHandEnvelope::for_mated(board, self.attacker_color),
                    )))
                } else {
                    let mut replies = Vec::with_capacity(evs.len());
                    let mut envs_buf: Vec<(Move, Option<Piece>, StrictHandEnvelope)> =
                        Vec::with_capacity(evs.len());
                    let mut all_ok = true;
                    for mv in evs {
                        let captured = if mv.from.is_some() {
                            board.squares[mv.to as usize]
                        } else {
                            None
                        };
                        let undo = board.make_move(mv);
                        let sub = self.extract_rec(
                            board,
                            true,
                            dag,
                            memo,
                            exact_memo,
                            on_stack,
                            ctl,
                            depth + 1,
                        );
                        board.unmake_move(mv, undo);
                        match sub? {
                            Some((cid, cenv)) => {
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
                        Ok(Some((dag.add_defend(replies), env)))
                    } else {
                        Ok(None)
                    }
                }
            }
        } else {
            let mut found = None;
            let candidates = self.ordered_or_proof_candidates(board);
            for mv in candidates {
                let undo = board.make_move(mv);
                let sub = self.extract_rec(
                    board,
                    false,
                    dag,
                    memo,
                    exact_memo,
                    on_stack,
                    ctl,
                    depth + 1,
                );
                board.unmake_move(mv, undo);
                if let Some((cid, cenv)) = sub? {
                    let env = StrictHandEnvelope::for_attack(board, self.attacker_color, mv, cenv);
                    found = Some((dag.add_attack(mv, cid), env));
                    break;
                }
            }
            if found.is_none() {
                let saved_budget = self.visit_budget;
                let saved_stop = self.stop.clone();
                let saved_deadline = self.deadline;
                let saved_aborted = self.aborted;
                let saved_depth_base = self.depth_base;
                let saved_depth_limited = self.depth_limited;
                let saved_visits = self.visits;
                let saved_path = std::mem::take(&mut self.path);
                let saved_path_counts = std::mem::replace(&mut self.path_counts, [0u16; 256]);

                let rem_budget = ctl.remaining_budget().unwrap_or(2_000_000).min(2_000_000);
                self.visit_budget = rem_budget;
                self.deadline = match (saved_deadline, ctl.deadline()) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                self.visits = 0;
                self.aborted = false;
                self.depth_base = depth;
                self.depth_limited = false;
                let (pn, _, _, _, _) =
                    self.search_node(board, true, INF, INF, Some(on_stack), ctl.stop_flag());
                let reprove_visits = self.visits;
                let reprove_aborted = self.aborted;
                if self.depth_limited {
                    self.reprove_depth_limited = true;
                }

                self.path = saved_path;
                self.path_counts = saved_path_counts;
                self.visit_budget = saved_budget;
                self.stop = saved_stop;
                self.deadline = saved_deadline;
                self.aborted = saved_aborted;
                self.depth_base = saved_depth_base;
                self.depth_limited = saved_depth_limited;
                self.visits = saved_visits;
                ctl.charge_nodes(reprove_visits);

                if reprove_aborted || ctl.stop_reason().is_some() {
                    if let Err(r) = ctl.check_now() {
                        on_stack.remove(&key);
                        return Err(r);
                    }
                }
                if !reprove_aborted && pn == 0 {
                    for mv in self.ordered_or_proof_candidates(board) {
                        let undo = board.make_move(mv);
                        let sub = self.extract_rec(
                            board,
                            false,
                            dag,
                            memo,
                            exact_memo,
                            on_stack,
                            ctl,
                            depth + 1,
                        );
                        board.unmake_move(mv, undo);
                        if let Some((cid, cenv)) = sub? {
                            let env = StrictHandEnvelope::for_attack(
                                board,
                                self.attacker_color,
                                mv,
                                cenv,
                            );
                            found = Some((dag.add_attack(mv, cid), env));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_unpack_hand_and_geq_match_componentwise_across_bounds() {
        let samples = [
            [0, 0, 0, 0, 0, 0, 0],
            [18, 4, 4, 4, 4, 2, 2],
            [18, 0, 4, 0, 4, 0, 2],
            [0, 4, 0, 4, 0, 2, 0],
            [1, 0, 0, 0, 0, 0, 0],
            [17, 3, 4, 2, 1, 2, 1],
            [9, 2, 2, 2, 2, 1, 1],
            [10, 4, 1, 3, 0, 1, 2],
        ];
        for a in samples {
            let pa = pack_hand(&a);
            assert_eq!(unpack_hand(pa), a);
            assert_eq!(pa & HAND_BORROW_MASK, 0);
            for b in samples {
                let pb = pack_hand(&b);
                let expected = a.iter().zip(b.iter()).all(|(x, y)| x >= y);
                assert_eq!(hand_geq(pa, pb), expected, "a={a:?}, b={b:?}");
            }
        }
    }

    #[test]
    fn exact_entry_records_and_returns_hd_taint() {
        let atk = pack_hand(&[1, 0, 0, 0, 0, 0, 0]);
        let def = pack_hand(&[0; 7]);

        let mut tt = TtTable::with_clusters_for_test(4);
        tt.store(111, 222, true, atk, def, 5, 7, 3, None, true, true);
        match tt.lookup_keys(111, 222, atk, def, true, true) {
            LookupHit::Exact { pn, dn, hd, .. } => {
                assert_eq!((pn, dn), (5, 7));
                assert!(hd, "tainted aggregate must come back tainted");
            }
            _ => panic!("expected Exact hit"),
        }

        let mut tt2 = TtTable::with_clusters_for_test(4);
        tt2.store(111, 222, true, atk, def, 5, 7, 3, None, true, false);
        match tt2.lookup_keys(111, 222, atk, def, true, true) {
            LookupHit::Exact { hd, .. } => assert!(!hd),
            _ => panic!("expected Exact hit"),
        }

        // Terminal stores mask the taint bit even if the caller passes it.
        let mut tt3 = TtTable::with_clusters_for_test(4);
        tt3.store(111, 222, true, atk, def, INF, 0, 3, None, true, true);
        let e = tt3
            .clusters
            .iter()
            .flatten()
            .find(|e| e.valid())
            .expect("stored entry must exist");
        assert!(!e.hd(), "terminal entries are always hd-free");
    }

    #[test]
    fn pack_unpack_move_round_trip() {
        assert_eq!(unpack_move(pack_move(None)), None);
        for &hk in &HandKind::ALL {
            for to in [0u8, 40, 80] {
                let mv = Move {
                    from: None,
                    to,
                    promote: false,
                    drop_kind: Some(hk.to_piece_kind()),
                };
                assert_eq!(unpack_move(pack_move(Some(mv))), Some(mv));
            }
        }
        for from in [0u8, 12, 40, 80] {
            for to in [0u8, 13, 44, 80] {
                for promote in [false, true] {
                    let mv = Move {
                        from: Some(from),
                        to,
                        promote,
                        drop_kind: None,
                    };
                    assert_eq!(unpack_move(pack_move(Some(mv))), Some(mv));
                }
            }
        }
    }

    // -----------------------------------------------------------------
    // Independent adversarial review (2026-12-02): forged
    // DisproofCertificate attacks against verify_disproof_certificate.
    // The certificate fields are module-private, so forgeries can only
    // be constructed here, inside the crate. Every mutation of a valid
    // certificate must be rejected; the unmutated original is the
    // positive control.
    // -----------------------------------------------------------------

    /// Replay `cert` from `root` exactly as the verifier does and
    /// collect the board for every certificate key.
    fn cert_boards(root: &Board, cert: &DisproofCertificate) -> HashMap<ExactBoardKey, Board> {
        let mut boards: HashMap<ExactBoardKey, Board> = HashMap::new();
        let root_key = ExactBoardKey::from_board(root);
        boards.insert(root_key, root.clone());
        let mut stack: Vec<(ExactBoardKey, bool)> = vec![(root_key, true)];
        let mut seen: HashSet<ExactBoardKey> = HashSet::new();
        while let Some((key, is_or)) = stack.pop() {
            if !seen.insert(key) {
                continue;
            }
            let board = boards.get(&key).unwrap().clone();
            if is_or {
                for mv in checking_moves(&board) {
                    let child = board.apply(mv);
                    let ck = ExactBoardKey::from_board(&child);
                    boards.entry(ck).or_insert(child);
                    stack.push((ck, false));
                }
            } else if let Some(&mv) = cert.choices.get(&key) {
                let child = board.apply(mv);
                let ck = ExactBoardKey::from_board(&child);
                boards.entry(ck).or_insert(child);
                stack.push((ck, true));
            }
        }
        boards
    }

    /// Extract a structurally rich valid certificate (>= 2 AND nodes)
    /// from the first candidate position that yields one. Follows the
    /// production gating (raw search first; extraction only after a
    /// raw NoMate, under a bounded control): ungated extraction on a
    /// position without a strategy does not terminate usefully.
    fn rich_valid_cert() -> (Board, DisproofCertificate) {
        for sfen in [
            "9/9/9/9/4k4/9/9/9/4R4 b p 1",
            "9/9/9/9/4k4/9/9/9/4R4 b - 1",
            "4k4/9/9/9/9/9/9/9/9 b P 1",
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let mut engine = TtSolver::with_clusters_for_test(64);
            engine.configure(true, true, 500_000, None, None);
            if engine.solve_raw(&board).verdict != TtRawVerdict::NoMate {
                continue;
            }
            let mut ctl = Control::new(None, None, Some(1_000_000));
            if let Ok(Some(cert)) = engine.extract_disproof_certificate(&board, &mut ctl) {
                if cert.and_nodes.len() >= 2
                    && verify_disproof_certificate(&board, &cert, &mut Control::unlimited())
                        == Ok(true)
                {
                    return (board, cert);
                }
            }
        }
        panic!("no candidate position yielded a rich valid certificate");
    }

    fn verify(root: &Board, cert: &DisproofCertificate) -> bool {
        verify_disproof_certificate(root, cert, &mut Control::unlimited())
            .expect("verification under unlimited control must not abort")
    }

    #[test]
    fn forged_disproof_certificates_are_rejected() {
        let (root, cert) = rich_valid_cert();
        let root_key = ExactBoardKey::from_board(&root);
        assert!(verify(&root, &cert), "positive control: valid certificate");

        // (1) Root removed from the OR set.
        let mut c = cert.clone();
        c.or_nodes.remove(&root_key);
        assert!(!verify(&root, &c), "rootless certificate accepted");

        // (2) Attacker field flipped.
        let mut c = cert.clone();
        c.attacker = cert.attacker.opp();
        assert!(!verify(&root, &c), "attacker-flipped certificate accepted");

        // (3) One AND node (and its choice) removed: some checking move
        // of its parent OR node now lands outside the certificate.
        let mut c = cert.clone();
        let victim = *c.and_nodes.iter().next().unwrap();
        c.and_nodes.remove(&victim);
        c.choices.remove(&victim);
        assert!(
            !verify(&root, &c),
            "certificate with a missing AND node accepted"
        );

        // (4) One non-root OR node removed: the AND choice that leads
        // to it now points outside the certificate.
        let boards = cert_boards(&root, &cert);
        let mut removed_or = false;
        for (&and_key, &mv) in &cert.choices {
            let target = ExactBoardKey::from_board(&boards[&and_key].apply(mv));
            if target != root_key {
                let mut c = cert.clone();
                c.or_nodes.remove(&target);
                assert!(
                    !verify(&root, &c),
                    "certificate with a missing OR target accepted"
                );
                removed_or = true;
                break;
            }
        }
        assert!(
            removed_or,
            "test needs an AND choice leading to a non-root OR node"
        );

        // (5) Unreachable extra OR node (reachability count mismatch).
        let mut c = cert.clone();
        let alien = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
        c.or_nodes.insert(ExactBoardKey::from_board(&alien));
        assert!(
            !verify(&root, &c),
            "certificate with unreachable OR node accepted"
        );

        // (6) Unreachable extra AND node with a choice recorded.
        let mut c = cert.clone();
        let alien_key = ExactBoardKey::from_board(&alien);
        c.and_nodes.insert(alien_key);
        c.choices.insert(
            alien_key,
            Move {
                from: None,
                to: 40,
                promote: false,
                drop_kind: None,
            },
        );
        assert!(
            !verify(&root, &c),
            "certificate with unreachable AND node accepted"
        );

        // (7) Empty certificate.
        let c = DisproofCertificate {
            attacker: root.turn,
            choices: HashMap::new(),
            or_nodes: HashSet::new(),
            and_nodes: HashSet::new(),
        };
        assert!(!verify(&root, &c), "empty certificate accepted");
    }

    #[test]
    fn forged_certificate_choices_are_rejected() {
        let (root, cert) = rich_valid_cert();
        let boards = cert_boards(&root, &cert);
        let mut swapped = 0usize;
        let mut bogused = 0usize;
        for (&and_key, &chosen) in &cert.choices {
            let board = &boards[&and_key];
            let (real, inter) = evasion_moves(board);
            // (a) Choice replaced by a different legal evasion whose
            // target position is outside the certificate.
            for cand in real.iter().chain(inter.iter()) {
                if *cand == chosen {
                    continue;
                }
                let target = ExactBoardKey::from_board(&board.apply(*cand));
                if !cert.or_nodes.contains(&target) {
                    let mut c = cert.clone();
                    c.choices.insert(and_key, *cand);
                    assert!(
                        !verify(&root, &c),
                        "choice swapped to an evasion leaving the certificate accepted"
                    );
                    swapped += 1;
                    break;
                }
            }
            // (b) Choice replaced by a move that is never generated:
            // the defender king "staying in place".
            if bogused == 0 {
                if let Some(ksq) = board.king_sq(board.turn) {
                    let bogus = Move {
                        from: Some(ksq),
                        to: ksq,
                        promote: false,
                        drop_kind: None,
                    };
                    let mut c = cert.clone();
                    c.choices.insert(and_key, bogus);
                    assert!(!verify(&root, &c), "bogus non-evasion choice accepted");
                    bogused += 1;
                }
            }
            if swapped > 0 && bogused > 0 {
                break;
            }
        }
        assert!(bogused > 0, "bogus-choice mutation was not exercised");
        assert!(
            swapped > 0,
            "no AND node had an alternative evasion leaving the certificate"
        );
    }

    #[test]
    fn forged_certificate_for_a_mate_root_is_rejected() {
        // Mate in 1: every checking move's child is either mated (no
        // legal evasion exists to record) or escapable only into
        // positions the forgery does not cover. Any hand-built
        // certificate must fail.
        let root = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
        let root_key = ExactBoardKey::from_board(&root);
        let mut cert = DisproofCertificate {
            attacker: root.turn,
            choices: HashMap::new(),
            or_nodes: HashSet::new(),
            and_nodes: HashSet::new(),
        };
        cert.or_nodes.insert(root_key);
        for mv in checking_moves(&root) {
            let child = root.apply(mv);
            let ck = ExactBoardKey::from_board(&child);
            cert.and_nodes.insert(ck);
            cert.choices.insert(
                ck,
                Move {
                    from: None,
                    to: 0,
                    promote: false,
                    drop_kind: None,
                },
            );
        }
        assert!(
            !verify(&root, &cert),
            "forged certificate for a mate root accepted"
        );

        // Variant: children not covered at all.
        let mut cert2 = DisproofCertificate {
            attacker: root.turn,
            choices: HashMap::new(),
            or_nodes: HashSet::new(),
            and_nodes: HashSet::new(),
        };
        cert2.or_nodes.insert(root_key);
        assert!(
            !verify(&root, &cert2),
            "root-only certificate for a mate root accepted"
        );
    }

    #[test]
    fn tainted_exact_entry_cannot_leak_through_dominance_lookup() {
        // A non-terminal aggregate recorded with the hd taint must only
        // ever come back as an Exact hit at exactly the same hands.
        // Under different hands (the dominance directions) it must be
        // a Miss: the taint must not leak into a generalised hit, and
        // the values must not be generalised either.
        let atk = pack_hand(&[1, 0, 0, 0, 0, 0, 0]);
        let def = pack_hand(&[0; 7]);
        let atk_more = pack_hand(&[2, 0, 0, 0, 0, 0, 0]);
        let def_more = pack_hand(&[1, 0, 0, 0, 0, 0, 0]);
        let mut tt = TtTable::with_clusters_for_test(4);
        tt.store(111, 222, true, atk, def, 5, 7, 3, None, true, true);
        for (a, d) in [(atk_more, def), (atk, def_more), (atk_more, def_more)] {
            match tt.lookup_keys(111, 222, a, d, true, true) {
                LookupHit::Miss => {}
                LookupHit::Proven { .. } => {
                    panic!("tainted Exact entry leaked as Proven to different hands")
                }
                LookupHit::Disproven { .. } => {
                    panic!("tainted Exact entry leaked as Disproven to different hands")
                }
                LookupHit::Exact { .. } => {
                    panic!("tainted Exact entry leaked as Exact to different hands")
                }
            }
        }
        // Overwriting the same key with a terminal value clears the
        // entry's taint bit (terminal entries are hd-free by masking).
        tt.store(111, 222, true, atk, def, 0, INF, 3, None, true, true);
        let e = tt
            .clusters
            .iter()
            .flatten()
            .find(|e| e.valid() && e.pn == 0)
            .expect("terminal entry must exist after overwrite");
        assert!(!e.hd(), "terminal overwrite must clear the taint bit");
    }

    #[test]
    fn memory_budget_never_yields_a_definite_tt_verdict() {
        // Shared memory budget (issue #32 / finding F4): a tiny budget
        // must turn TT certification into an abort or an Unknown, never
        // a definite verdict.
        let (root, _cert) = rich_valid_cert();
        let mut engine = TtSolver::with_clusters_for_test(64);
        engine.configure(true, true, 500_000, None, None);

        // Positive control: with an ordinary budget the same position
        // certifies as a definite NoMate.
        let mut full = Control::new(None, None, Some(1_000_000));
        let full_stats = engine
            .solve_verified(&root, &mut full)
            .expect("full-budget certification must not abort");
        assert!(
            matches!(full_stats.verdict, TtVerifiedVerdict::NoMate(_)),
            "positive control must certify NoMate"
        );

        // Tiny shared memory budget: certification must abort or
        // downgrade, never return a definite verdict.
        let mut tiny = Control::unlimited().with_memory_budget(1);
        match engine.solve_verified(&root, &mut tiny) {
            Ok(stats) => assert!(
                matches!(stats.verdict, TtVerifiedVerdict::Unknown),
                "tiny memory budget must not yield a definite verdict"
            ),
            Err(StopReason::MemoryBudget) => {}
            Err(other) => panic!("unexpected stop reason: {other:?}"),
        }
    }

    #[test]
    fn export_disproof_facts_never_exports_history_dependent_entries() {
        // Regression (Method A independent review, condition 2b): the
        // proof -> refine transfer relies on the proof TT's store
        // discipline — a `dn == 0` entry is stored only from a clear
        // aggregation (every child `!hd` with `dh` present) or from a
        // true leaf, and terminal stores mask the hd bit. This
        // repetition-prone position (rook vs bare king) makes the
        // search store history-dependent aggregates, so the export is
        // exercised exactly where repetition-derived contamination
        // could enter. Every exported fact must come from an hd-free
        // terminal entry, and the export must cover all of them.
        let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
        let mut solver = TtSolver::new(4);
        solver.configure(true, true, 2_000_000, None, None);
        let _ = solver.solve_verified(&board, &mut Control::unlimited());

        let mut hd_entries = 0usize;
        let mut terminal: Vec<(u64, u64, bool, u32, u32, u32)> = Vec::new();
        for cluster in &solver.tt.clusters {
            for e in cluster {
                if !e.valid() {
                    continue;
                }
                if e.hd() {
                    hd_entries += 1;
                }
                if e.dn == 0 && e.pn != 0 {
                    assert!(
                        !e.hd(),
                        "terminal disproof entry must be history-independent"
                    );
                    terminal.push((
                        e.key_lo,
                        e.key_hi,
                        e.is_or(),
                        e.hand_atk,
                        e.hand_def,
                        e.amount_val(),
                    ));
                }
            }
        }
        assert!(
            hd_entries > 0,
            "precondition: the search must store history-dependent entries"
        );
        assert!(
            !terminal.is_empty(),
            "precondition: the search must store terminal disproof entries"
        );

        let mut exported: Vec<(u64, u64, bool, u32, u32, u32)> = solver
            .export_disproof_facts()
            .iter()
            .map(|f| {
                (
                    f.key_lo, f.key_hi, f.is_or, f.hand_atk, f.hand_def, f.amount,
                )
            })
            .collect();
        terminal.sort();
        exported.sort();
        assert_eq!(exported, terminal);
    }

    #[test]
    fn extract_proof_dag_honors_control_stop_flag_and_budget() {
        let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
        let mut solver = TtSolver::with_clusters_for_test(16);
        let stop = AtomicBool::new(true);
        let mut ctl = Control::new(Some(&stop), None, None);
        assert_eq!(
            solver.extract_proof_dag(&board, &mut ctl).err(),
            Some(StopReason::Cancelled)
        );
        let mut ctl_budget = Control::new(None, None, Some(10));
        let res = solver.extract_proof_dag(&board, &mut ctl_budget);
        assert!(
            matches!(res, Err(StopReason::NodeBudget)) || matches!(res, Ok(None)),
            "small node budget must bound on-demand reprove"
        );
    }

    #[test]
    fn child_arena_always_truncates_to_empty_on_mate_nomate_and_abort() {
        for (sfen, budget, expect_verdict) in [
            ("4k4/9/4P4/9/9/9/9/9/9 b G 1", 100_000, TtRawVerdict::Mate),
            ("4k4/9/9/9/9/9/9/9/9 b P 1", 200_000, TtRawVerdict::NoMate),
            (
                "9/9/9/9/4k4/9/9/9/4R4 b - 1",
                200_000,
                TtRawVerdict::Unknown,
            ),
            (
                "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1",
                500,
                TtRawVerdict::Unknown,
            ),
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let mut solver = TtSolver::with_clusters_for_test(64);
            solver.configure(true, true, budget, None, None);
            let stats = solver.solve_raw(&board);
            assert_eq!(stats.verdict, expect_verdict, "sfen={sfen}");
            assert!(
                solver.child_arena.is_empty(),
                "child_arena leaked {} entries after solve on {sfen}",
                solver.child_arena.len()
            );
        }
    }

    #[test]
    fn fused_single_pass_second_val_matches_multipass_with_blocked_and_path_cycles() {
        // Synthetic verification that tracking `(min1_val, min1_idx, min2_val)`
        // over all children while selecting `best_i` over eligible children
        // reproduces the exact `second_val` of the multi-pass loop even when
        // the global minimum child is `reprove_blocked`, on `path`, or tied.
        let cases: &[&[(u32, bool)]] = &[
            &[(2, false)],
            &[(2, false), (2, false)],
            &[(2, true), (5, false), (7, false)],
            &[(5, false), (2, true), (7, false)],
            &[(2, true), (2, false), (9, false)],
            &[(INF, false), (INF, false)],
            &[(3, true), (3, true), (4, false), (4, false)],
        ];
        for &case in cases {
            let mut best_i: Option<usize> = None;
            let mut best_key = INF;
            let mut min1_val = INF;
            let mut min1_idx: Option<usize> = None;
            let mut min2_val = INF;
            for (i, &(k, blocked)) in case.iter().enumerate() {
                if k < min1_val {
                    min2_val = min1_val;
                    min1_val = k;
                    min1_idx = Some(i);
                } else if k < min2_val {
                    min2_val = k;
                }
                if !blocked && k < best_key {
                    best_key = k;
                    best_i = Some(i);
                }
            }
            let Some(bi) = best_i else { continue };
            let fused_second = if min1_idx == Some(bi) {
                min2_val
            } else {
                min1_val
            };
            let mut ref_second = INF;
            for (j, &(k, _)) in case.iter().enumerate() {
                if j != bi && k < ref_second {
                    ref_second = k;
                }
            }
            assert_eq!(fused_second, ref_second, "case={case:?}, bi={bi}");
        }
    }

    #[test]
    fn small_tree_gc_sweeps_small_non_terminals_and_never_evicts_terminals() {
        let mut tt = TtTable::with_clusters_for_test(4);
        tt.use_small_tree_gc = true;
        let atk = pack_hand(&[1, 0, 0, 0, 0, 0, 0]);
        let def = pack_hand(&[0; 7]);
        // Store 4 terminal entries (2 proven, 2 disproven) with tiny amount=1.
        for k in 0..2u64 {
            tt.store_with_dist(k, 100 + k, true, atk, def, 0, INF, 1, 7, None, true, false);
            tt.store_with_dist(
                10 + k,
                200 + k,
                false,
                atk,
                def,
                INF,
                0,
                1,
                9,
                None,
                true,
                false,
            );
        }
        // Store 24 small non-terminal entries (amount=1) to exceed 75% of 32 slots.
        for k in 100..124u64 {
            tt.store_with_dist(k, 300 + k, true, atk, def, 5, 7, 1, 1525, None, true, false);
        }
        assert!(tt.gc_count >= 1, "Small-Tree GC must trigger at >=75% load");
        // Verify all 4 terminal entries survived GC intact.
        for k in 0..2u64 {
            assert!(matches!(
                tt.lookup_keys(k, 100 + k, atk, def, true, true),
                LookupHit::Proven { .. }
            ));
            assert!(matches!(
                tt.lookup_keys(10 + k, 200 + k, atk, def, false, true),
                LookupHit::Disproven { .. }
            ));
        }
        // Verify stored_entries matches exact live slot count and min_dist round-trips.
        let actual_valid = tt.clusters.iter().flatten().filter(|e| e.valid()).count();
        assert_eq!(tt.stored_entries(), actual_valid);
        let packed = TtEntry::pack_amount_dist(123_456, 1525);
        let e = TtEntry {
            amount: packed,
            ..TtEntry::default()
        };
        assert_eq!(e.amount_val(), 123_456);
        assert_eq!(e.min_dist(), 1525);
    }

    #[test]
    fn tca_preserves_soundness_and_termination_on_cyclic_and_mate_positions() {
        for sfen in [
            "4k4/9/4P4/9/9/9/9/9/9 b G 1",
            "4k4/9/9/9/9/9/9/9/9 b P 1",
            "9/9/9/9/4k4/9/9/9/4R4 b - 1",
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let mut s_off = TtSolver::with_clusters_for_test(64);
            s_off.use_tca = false;
            s_off.configure(true, true, 100_000, None, None);
            let r_off = s_off
                .solve_verified(&board, &mut Control::unlimited())
                .unwrap();

            let mut s_on = TtSolver::with_clusters_for_test(64);
            s_on.use_tca = true;
            s_on.configure(true, true, 100_000, None, None);
            let r_on = s_on
                .solve_verified(&board, &mut Control::unlimited())
                .unwrap();

            assert_eq!(
                std::mem::discriminant(&r_off.verdict),
                std::mem::discriminant(&r_on.verdict),
                "verified verdict mismatch on {sfen}"
            );
        }
    }

    #[test]
    fn search_depth_limit_degrades_to_unknown_without_tt_or_arena_corruption() {
        let cases = [
            // Mate in 3 (z076)
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            // Mate in 19 (z010)
            "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
            // NoMate (uchifuzume forbidden)
            "4k4/9/9/9/9/9/9/9/9 b P 1",
            // NoMate (rook vs king with pawn)
            "9/9/9/9/4k4/9/9/9/4R4 b p 1",
        ];

        let verdict_kind = |v: &TtVerifiedVerdict| match v {
            TtVerifiedVerdict::Mate(_) => "Mate",
            TtVerifiedVerdict::NoMate(_) => "NoMate",
            TtVerifiedVerdict::Unknown => "Unknown",
        };
        let raw_kind = |pn: u32, dn: u32, aborted: bool| {
            if aborted {
                "Unknown"
            } else if pn == 0 {
                "Mate"
            } else if dn == 0 {
                "NoMate"
            } else {
                "Unknown"
            }
        };

        let mut saw_pos_child_truncation_mate = false;
        let mut saw_pos_child_truncation_nomate = false;

        for sfen in cases {
            let board = Board::from_sfen(sfen).unwrap();
            let mut base_solver = TtSolver::with_clusters_for_test(64);
            base_solver.configure(true, true, 500_000, None, None);
            let base = base_solver
                .solve_verified(&board, &mut Control::unlimited())
                .unwrap();

            for limit in [0usize, 1, 2, 4, 8] {
                let mut solver = TtSolver::with_clusters_for_test(64);
                solver.configure(true, true, 500_000, None, None);
                solver.set_max_search_depth(limit);
                let stats = solver
                    .solve_verified(&board, &mut Control::unlimited())
                    .unwrap();

                assert!(
                    stats.raw.max_depth <= limit,
                    "max_depth {} exceeded limit {} on {sfen}",
                    stats.raw.max_depth,
                    limit
                );
                assert!(
                    solver.child_arena.is_empty(),
                    "child_arena leaked {} entries at limit={limit} on {sfen}",
                    solver.child_arena.len()
                );
                assert!(
                    solver.path.is_empty(),
                    "path leaked {} entries at limit={limit} on {sfen}",
                    solver.path.len()
                );
                assert_eq!(solver.depth_base, 0);

                if stats.raw.depth_limited {
                    assert_eq!(
                        stats.raw.verdict,
                        TtRawVerdict::Unknown,
                        "depth-limited search must return raw Unknown (limit={limit}, sfen={sfen})"
                    );
                    assert!(
                        matches!(stats.verdict, TtVerifiedVerdict::Unknown),
                        "depth-limited search must return verified Unknown (limit={limit}, sfen={sfen})"
                    );
                    // Root is on the active path when truncated; its TT entry must not be written.
                    assert!(
                        matches!(
                            solver.tt.lookup(&board, board.turn, true, false),
                            LookupHit::Miss
                        ),
                        "truncated root must not write incomplete TT entry (limit={limit}, sfen={sfen})"
                    );
                    if limit >= 1 && stats.raw.max_depth >= 1 {
                        match base.verdict {
                            TtVerifiedVerdict::Mate(_) => saw_pos_child_truncation_mate = true,
                            TtVerifiedVerdict::NoMate(_) => saw_pos_child_truncation_nomate = true,
                            TtVerifiedVerdict::Unknown => {}
                        }
                    }

                    // Reuse the exact same TT WITHOUT clearing it (`solve()` clears TT, so call
                    // `search_node` directly after restoring `DEFAULT_MAX_SEARCH_DEPTH`) and
                    // verify the resumed verdict matches the fresh-TT baseline.
                    solver.set_max_search_depth(DEFAULT_MAX_SEARCH_DEPTH);
                    solver.attacker_color = board.turn;
                    solver.visits = 0;
                    solver.max_depth = 0;
                    solver.depth_base = 0;
                    solver.aborted = false;
                    solver.depth_limited = false;
                    let mut work = board.clone();
                    let (pn, dn, _, _, _) =
                        solver.search_node(&mut work, true, INF, INF, None, None);
                    assert_eq!(
                        raw_kind(pn, dn, solver.aborted),
                        verdict_kind(&base.verdict),
                        "reused-TT search diverged from fresh-TT baseline after limit={limit} on {sfen}"
                    );
                    match base.verdict {
                        TtVerifiedVerdict::Mate(_) => {
                            let (dag, _) = solver
                                .extract_proof_dag(&board, &mut Control::unlimited())
                                .unwrap()
                                .expect("reused TT must extract a complete proof DAG");
                            assert!(
                                crate::proof::verify_proof_dag_strict(
                                    &board,
                                    &dag,
                                    board.turn,
                                    &mut Control::unlimited(),
                                )
                                .unwrap()
                                .is_some(),
                                "reused-TT proof DAG must pass strict verification"
                            );
                        }
                        TtVerifiedVerdict::NoMate(_) => {
                            let cert = solver
                                .extract_disproof_certificate(&board, &mut Control::unlimited())
                                .unwrap()
                                .expect("reused TT must extract a complete disproof certificate");
                            assert!(
                                verify_disproof_certificate(
                                    &board,
                                    &cert,
                                    &mut Control::unlimited(),
                                )
                                .unwrap(),
                                "reused-TT disproof certificate must pass verification"
                            );
                        }
                        TtVerifiedVerdict::Unknown => {}
                    }
                } else {
                    assert_eq!(
                        verdict_kind(&stats.verdict),
                        verdict_kind(&base.verdict),
                        "non-depth-limited verdict diverged at limit={limit} on {sfen}"
                    );
                }
            }
        }
        assert!(
            saw_pos_child_truncation_mate,
            "expected at least one Mate case to trigger child-node truncation at positive limit"
        );
        assert!(
            saw_pos_child_truncation_nomate,
            "expected at least one NoMate case to trigger child-node truncation at positive limit"
        );

        // Pre-seeded non-terminal TT entries on both root and EVERY checking-move child must
        // remain completely untouched when a positive-limit child truncation occurs (tested
        // directly via `search_node` without clearing TT), and reusing that exact TT after
        // restoring the limit must match the fresh-TT Mate verdict.
        // Seeding candidate 0 with the strictly smallest pn (`pn=2`) while seeding every other
        // candidate `i >= 1` with larger unique `(pn=10+i, dn=20+i)` guarantees both that
        // candidate 0 is the child actually selected and truncated at depth 1 and that no other
        // candidate's TT entry is modified either.
        let z010 =
            Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1")
                .unwrap();
        let checks = checking_moves(&z010);
        assert!(!checks.is_empty(), "z010 must have checking moves");

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        struct EntryBits {
            key_lo: u64,
            key_hi: u64,
            hand_atk: u32,
            hand_def: u32,
            pn: u32,
            dn: u32,
            amount: u32,
            meta: u32,
        }
        struct SeededChild {
            mv: Move,
            board: Board,
            pn: u32,
            dn: u32,
            best_mv: Option<Move>,
            hd: bool,
            min_dist: u16,
            snapshot: EntryBits,
        }
        let entry_bits = |e: TtEntry| -> EntryBits {
            EntryBits {
                key_lo: e.key_lo,
                key_hi: e.key_hi,
                hand_atk: e.hand_atk,
                hand_def: e.hand_def,
                pn: e.pn,
                dn: e.dn,
                amount: e.amount,
                meta: e.meta,
            }
        };
        let find_exact_entry = |tt: &TtTable, board: &Board, attacker: Color, is_or: bool| {
            let ha = pack_hand(board.hand(attacker));
            let hd = pack_hand(board.hand(attacker.opp()));
            let cluster = &tt.clusters[tt.cluster_idx(board.board_hash)];
            cluster
                .iter()
                .copied()
                .find(|e| {
                    e.valid()
                        && e.key_lo == board.board_hash
                        && e.key_hi == board.board_hash2
                        && e.is_or() == is_or
                        && e.hand_atk == ha
                        && e.hand_def == hd
                })
                .map(entry_bits)
        };

        let mut solver = TtSolver::with_clusters_for_test(256);
        solver.configure(true, true, 500_000, None, None);
        let root_ha = pack_hand(z010.hand(z010.turn));
        let root_hd = pack_hand(z010.hand(z010.turn.opp()));
        let root_best_mv = Some(checks[0]);
        let root_min_dist = 42u16;
        let root_hd_flag = true;
        solver.tt.store_with_dist(
            z010.board_hash,
            z010.board_hash2,
            true,
            root_ha,
            root_hd,
            7,
            11,
            3,
            root_min_dist,
            root_best_mv,
            false,
            root_hd_flag,
        );
        let root_snapshot = find_exact_entry(&solver.tt, &z010, z010.turn, true)
            .expect("precondition: seeded root entry must exist in TT");

        let mut seeded_children: Vec<SeededChild> = Vec::with_capacity(checks.len());
        for (i, mv) in checks.into_iter().enumerate() {
            let mut child_board = z010.clone();
            child_board.make_move(mv);
            let (seed_pn, seed_dn) = if i == 0 {
                (2u32, 100u32)
            } else {
                (10u32 + i as u32, 20u32 + i as u32)
            };
            let seed_best_mv = Some(mv);
            let seed_hd = i % 2 == 0;
            let seed_min_dist = 100u16 + i as u16;
            let seed_amount = 5u32 + i as u32;
            let child_ha = pack_hand(child_board.hand(z010.turn));
            let child_hd = pack_hand(child_board.hand(z010.turn.opp()));
            solver.tt.store_with_dist(
                child_board.board_hash,
                child_board.board_hash2,
                false,
                child_ha,
                child_hd,
                seed_pn,
                seed_dn,
                seed_amount,
                seed_min_dist,
                seed_best_mv,
                false,
                seed_hd,
            );
            let snapshot = find_exact_entry(&solver.tt, &child_board, z010.turn, false)
                .expect("precondition: seeded child entry must exist in TT");
            seeded_children.push(SeededChild {
                mv,
                board: child_board,
                pn: seed_pn,
                dn: seed_dn,
                best_mv: seed_best_mv,
                hd: seed_hd,
                min_dist: seed_min_dist,
                snapshot,
            });
        }
        assert!(
            matches!(
                solver.tt.lookup(&z010, z010.turn, true, false),
                LookupHit::Exact {
                    pn: 7,
                    dn: 11,
                    best_mv,
                    hd,
                    min_dist,
                } if best_mv == root_best_mv && hd == root_hd_flag && min_dist == root_min_dist
            ),
            "precondition: seeded root entry metadata must match before depth-limited search"
        );
        for c in &seeded_children {
            assert!(
                matches!(
                    solver.tt.lookup(&c.board, z010.turn, false, false),
                    LookupHit::Exact {
                        pn,
                        dn,
                        best_mv,
                        hd,
                        min_dist,
                    } if pn == c.pn
                        && dn == c.dn
                        && best_mv == c.best_mv
                        && hd == c.hd
                        && min_dist == c.min_dist
                ),
                "precondition: seeded child {:?} must be retrievable with exact metadata before depth-limited search",
                c.mv
            );
        }

        solver.set_max_search_depth(1);
        solver.attacker_color = z010.turn;
        solver.visits = 0;
        solver.max_depth = 0;
        solver.depth_base = 0;
        solver.aborted = false;
        solver.depth_limited = false;
        let mut work = z010.clone();
        let _ = solver.search_node(&mut work, true, INF, INF, None, None);
        assert!(
            solver.aborted && solver.depth_limited && solver.max_depth == 1,
            "limit=1 on z010 must trigger child-node truncation at depth 1"
        );
        assert!(solver.child_arena.is_empty());
        assert!(solver.path.is_empty());
        assert!(
            matches!(
                solver.tt.lookup(&z010, z010.turn, true, false),
                LookupHit::Exact {
                    pn: 7,
                    dn: 11,
                    best_mv,
                    hd,
                    min_dist,
                } if best_mv == root_best_mv && hd == root_hd_flag && min_dist == root_min_dist
            ),
            "pre-seeded root TT entry (pn/dn/best_mv/hd/min_dist) was modified during depth-limited unwind"
        );
        assert_eq!(
            find_exact_entry(&solver.tt, &z010, z010.turn, true),
            Some(root_snapshot),
            "pre-seeded root TtEntry raw fields were modified during depth-limited unwind"
        );
        for c in &seeded_children {
            assert!(
                matches!(
                    solver.tt.lookup(&c.board, z010.turn, false, false),
                    LookupHit::Exact {
                        pn,
                        dn,
                        best_mv,
                        hd,
                        min_dist,
                    } if pn == c.pn
                        && dn == c.dn
                        && best_mv == c.best_mv
                        && hd == c.hd
                        && min_dist == c.min_dist
                ),
                "pre-seeded child TT entry metadata for {:?} was modified during depth-limited truncation",
                c.mv
            );
            assert_eq!(
                find_exact_entry(&solver.tt, &c.board, z010.turn, false),
                Some(c.snapshot),
                "pre-seeded child TtEntry raw fields for {:?} were modified during depth-limited truncation",
                c.mv
            );
        }

        // Resume with the exact same TT (no clear) after restoring the default depth limit.
        solver.set_max_search_depth(DEFAULT_MAX_SEARCH_DEPTH);
        solver.visits = 0;
        solver.max_depth = 0;
        solver.depth_base = 0;
        solver.aborted = false;
        solver.depth_limited = false;
        let mut work2 = z010.clone();
        let (pn, _dn, _, _, _) = solver.search_node(&mut work2, true, INF, INF, None, None);
        assert!(
            !solver.aborted && pn == 0,
            "reused TT must solve z010 as Mate"
        );
        let (dag, _) = solver
            .extract_proof_dag(&z010, &mut Control::unlimited())
            .unwrap()
            .expect("reused TT must extract proof DAG for z010");
        assert!(
            crate::proof::verify_proof_dag_strict(
                &z010,
                &dag,
                z010.turn,
                &mut Control::unlimited(),
            )
            .unwrap()
            .is_some(),
            "reused-TT proof DAG for z010 must pass strict verification"
        );
    }

    #[test]
    fn extract_rec_on_demand_reprove_enforces_combined_depth_limit() {
        let z010 =
            Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1")
                .unwrap();
        // Tiny TT forces evictions during solve so extract_proof_dag invokes on-demand re-prove.
        let mut solver = TtSolver::with_clusters_for_test(16);
        solver.configure(true, true, 1_000_000, None, None);
        let raw = solver.solve_raw(&z010);
        assert_eq!(raw.verdict, TtRawVerdict::Mate);

        // Lower search depth limit so combined `depth_base + path.len()` aborts re-proving.
        solver.set_max_search_depth(2);
        let mut ctl = Control::new(None, None, Some(2_000_000));
        let extracted = solver
            .extract_proof_dag(&z010, &mut ctl)
            .expect("depth-limited re-prove must not raise Control StopReason");
        assert!(
            extracted.is_none(),
            "depth-limited on-demand re-prove must safely degrade to None (Unknown)"
        );
        assert!(
            solver.reprove_depth_limited,
            "narrow depth limit must actually trigger depth_limited during on-demand re-proving"
        );
        assert_eq!(solver.depth_base, 0);
        assert!(solver.child_arena.is_empty());
        assert!(solver.path.is_empty());

        // `certify_raw` must surface `reprove_depth_limited` on `TtVerifiedStats` while
        // downgrading to `Unknown` even though the raw search itself was not depth-limited.
        let mut ctl_cert = Control::new(None, None, Some(2_000_000));
        let cert_limited = solver
            .certify_raw(&z010, raw.clone(), &mut ctl_cert)
            .expect("depth-limited certify_raw must not raise StopReason");
        assert!(matches!(cert_limited.verdict, TtVerifiedVerdict::Unknown));
        assert!(!cert_limited.raw.depth_limited);
        assert!(
            cert_limited.reprove_depth_limited,
            "TtVerifiedStats must surface reprove_depth_limited when extraction hits depth limit"
        );

        // The exact same position and solver must succeed in proof extraction once the depth
        // limit is restored to a sufficient bound, resetting `reprove_depth_limited` to false.
        solver.set_max_search_depth(DEFAULT_MAX_SEARCH_DEPTH);
        let mut ctl_ok = Control::new(None, None, Some(2_000_000));
        let cert_ok = solver
            .certify_raw(&z010, raw, &mut ctl_ok)
            .expect("certification under default depth limit must not raise StopReason");
        let dag = match cert_ok.verdict {
            TtVerifiedVerdict::Mate(dag) => dag,
            TtVerifiedVerdict::NoMate(_) => {
                panic!("expected verified Mate under default depth limit, got NoMate")
            }
            TtVerifiedVerdict::Unknown => {
                panic!("expected verified Mate under default depth limit, got Unknown")
            }
        };
        assert!(
            !cert_ok.reprove_depth_limited && !solver.reprove_depth_limited,
            "re-proving under default depth limit must not hit depth limit"
        );
        let verified = crate::proof::verify_proof_dag_strict(
            &z010,
            &dag,
            z010.turn,
            &mut Control::unlimited(),
        )
        .expect("verification under unlimited Control must not stop");
        assert!(
            verified.is_some(),
            "extracted proof DAG under default depth limit must pass strict verification"
        );
    }

    #[test]
    fn default_max_search_depth_prevents_stack_overflow_on_2mib_thread() {
        // Release builds verify strict 2 MiB worker-thread stack safety at
        // DEFAULT_MAX_SEARCH_DEPTH (2048). Unoptimized debug builds have much
        // larger per-frame stack usage in `search_node`, so use 16 MiB there
        // while keeping the exact same depth limit and assertions.
        const THREAD_STACK_BYTES: usize = if cfg!(debug_assertions) {
            16 * 1024 * 1024
        } else {
            2 * 1024 * 1024
        };
        let handle = std::thread::Builder::new()
            .name("tt_depth_2mib".into())
            .stack_size(THREAD_STACK_BYTES)
            .spawn(|| {
                let mut saw_depth_limited_unknown = false;
                for sfen in [
                    "9/9/9/9/4k4/9/9/9/4R4 b - 1",
                    "4k4/9/9/9/9/9/9/9/4R3B b - 1",
                    "4k4/9/9/9/9/9/9/9/3+R+B4 b - 1",
                ] {
                    let board = Board::from_sfen(sfen).unwrap();
                    let mut solver = TtSolver::new(4);
                    assert_eq!(solver.max_search_depth(), DEFAULT_MAX_SEARCH_DEPTH);
                    solver.configure(true, true, 500_000, None, None);
                    let stats = solver
                        .solve_verified(&board, &mut Control::unlimited())
                        .expect("must not abort under unlimited Control");
                    assert!(stats.raw.max_depth <= DEFAULT_MAX_SEARCH_DEPTH);
                    if stats.raw.depth_limited {
                        assert!(matches!(stats.verdict, TtVerifiedVerdict::Unknown));
                        saw_depth_limited_unknown = true;
                    }
                }
                assert!(
                    saw_depth_limited_unknown,
                    "expected at least one position on 2 MiB thread to hit DEFAULT_MAX_SEARCH_DEPTH and degrade to Unknown"
                );
            })
            .expect("spawn 2 MiB stack thread");
        handle.join().expect("2 MiB stack thread must not overflow");
    }

    #[test]
    fn set_max_search_depth_clamps_excessive_limit_and_preserves_stack_protection() {
        let mut s = TtSolver::with_clusters_for_test(16);
        s.set_max_search_depth(128);
        assert_eq!(s.max_search_depth(), 128);
        s.set_max_search_depth(MAX_SEARCH_DEPTH_CAP + 1);
        assert_eq!(s.max_search_depth(), MAX_SEARCH_DEPTH_CAP);
        s.set_max_search_depth(usize::MAX);
        assert_eq!(s.max_search_depth(), MAX_SEARCH_DEPTH_CAP);

        // Release builds verify strict 2 MiB worker-thread stack safety at
        // MAX_SEARCH_DEPTH_CAP (2048); unoptimized debug builds use 16 MiB
        // due to larger unoptimized `search_node` stack frames.
        const THREAD_STACK_BYTES: usize = if cfg!(debug_assertions) {
            16 * 1024 * 1024
        } else {
            2 * 1024 * 1024
        };
        let handle = std::thread::Builder::new()
            .name("tt_depth_clamp_2mib".into())
            .stack_size(THREAD_STACK_BYTES)
            .spawn(|| {
                let board = Board::from_sfen("4k4/9/9/9/9/9/9/9/3+R+B4 b - 1").unwrap();
                let mut solver = TtSolver::new(4);
                solver.configure(true, true, 500_000, None, None);
                solver.set_max_search_depth(usize::MAX);
                assert_eq!(solver.max_search_depth(), MAX_SEARCH_DEPTH_CAP);
                let stats = solver
                    .solve_verified(&board, &mut Control::unlimited())
                    .expect("must not abort under unlimited Control");
                assert!(stats.raw.max_depth <= MAX_SEARCH_DEPTH_CAP);
                assert!(
                    stats.raw.depth_limited,
                    "excessive limit must remain clamped and still trigger depth_limited on deep dive"
                );
                assert!(matches!(stats.verdict, TtVerifiedVerdict::Unknown));
            })
            .expect("spawn 2 MiB stack thread");
        handle.join().expect(
            "2 MiB stack thread must not overflow even after set_max_search_depth(usize::MAX)",
        );
    }
}
