//! Stack-based df-pn+ engine backed by a fixed-memory 8-way associative
//! transposition table (`TtTable`) with 128-bit board keys, bit-packed
//! bi-directional hand dominance (proof & disproof hands with `def_cap` /
//! `atk_cap` upward generalization), horizontal mirror symmetry pruning,
//! zero-clone `make_move`/`unmake_move` search, O(1) static df-pn+ + 1-ply
//! mate detection, and delayed interposition chains (Phase T-3 + T-4).

use crate::board::{file_of, rank_of, Board, Move, Square};
use crate::control::{Control, StopReason};
use crate::dfpn::{
    build_delayed_evasions_into, count_attackers_on, gen_moves_into, order_checking_moves, sat_add,
    INF,
};
use crate::footprint::{
    adjust_max_and_hand_before_and_move, and_node_closure_mask, backprop_or_footprint, between_bb,
    compute_checkmate_leaf_footprint, intersect_max_and_hand, merge_proof_hand,
    record_interposition_constraints, sq_bit, Footprint, LemmaTable, MAX_HAND as FP_MAX_HAND,
    MAX_LEMMA_PIECES, MAX_MASK_POPCOUNT,
};
use crate::movegen::{
    any_evasion, can_drop_check_of_kind, can_drop_interposition_of_kind, checking_moves,
    checking_moves_into, evasion_moves, evasion_moves_into, is_mated, king_att_bb, legal_moves,
    piece_att_bb, MoveList,
};
use crate::piece::{Color, HandKind, Piece, PieceKind};
use crate::proof::{ExactBoardKey, ProofDag, ProofId};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const EST_CLAMP: u32 = 1_000_000;
pub(crate) const MAX_HAND: [u8; 7] = [18, 4, 4, 4, 4, 2, 2];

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

/// Adjust a packed hand `u32` forward across a move `mv` made by that hand's owner
/// (with pre-move `captured` piece at `mv.to`), matching `pack_hand` in O(1).
#[inline(always)]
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
struct TtSlot {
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
const META_MV_SHIFT: u32 = 16;

impl TtSlot {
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
    fn pack_meta(is_or: bool, generation: u8, best_mv: Option<Move>) -> u32 {
        META_VALID
            | (u32::from(is_or) << 1)
            | (u32::from(generation) << META_GEN_SHIFT)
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
    },
    Miss,
}

const CLUSTER_WAYS: usize = 8;

/// Cache-line-split 8-way cluster: 64-byte `tags` holds `key_lo` for all 8 ways
/// so lookups scan a single cache line on misses before touching `slots`.
#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct Cluster {
    tags: [u64; CLUSTER_WAYS],
    slots: [TtSlot; CLUSTER_WAYS],
}

impl Default for Cluster {
    fn default() -> Self {
        Self {
            tags: [0u64; CLUSTER_WAYS],
            slots: [TtSlot::default(); CLUSTER_WAYS],
        }
    }
}

#[derive(Clone, Copy)]
struct DceAux {
    parent_lo: u64,
    parent_ha: u32,
    parent_hd: u32,
    sum_mask: u64,
}

impl Default for DceAux {
    fn default() -> Self {
        Self {
            parent_lo: 0,
            parent_ha: 0,
            parent_hd: 0,
            sum_mask: u64::MAX,
        }
    }
}

#[derive(Clone, Copy)]
struct DceFrame {
    key_lo: u64,
    ha: u32,
    hd: u32,
    is_or: bool,
    sum_mask: u64,
    best_idx: Option<usize>,
    delta_minus_best: u32,
    loop_iters: u16,
    child_start: usize,
    child_len: usize,
}

#[derive(Clone, Copy)]
struct BranchRootEdge {
    root_lo: u64,
    root_ha: u32,
    root_hd: u32,
    root_is_or: bool,
    child_lo: u64,
    child_ha: u32,
    child_hd: u32,
}

const ANCESTOR_SEARCH_THRESHOLD: u32 = 3;

pub struct TtTable {
    clusters: Vec<Cluster>,
    dce_aux: Vec<[DceAux; CLUSTER_WAYS]>,
    mask: usize,
    generation: u8,
    stored_entries: usize,
}

impl TtTable {
    pub fn with_mb(mb: usize) -> Self {
        let cluster_bytes = std::mem::size_of::<Cluster>();
        let target_bytes = mb.max(1).saturating_mul(1024 * 1024);
        let max_clusters = (target_bytes / cluster_bytes).max(1024);
        let mut num_clusters = 1024usize;
        while num_clusters.saturating_mul(2) <= max_clusters {
            num_clusters *= 2;
        }
        Self::with_cluster_pow2(num_clusters)
    }

    pub fn with_clusters_for_test(clusters_pow2: usize) -> Self {
        let n = clusters_pow2.next_power_of_two().max(1);
        Self::with_cluster_pow2(n)
    }

    fn with_cluster_pow2(num_clusters: usize) -> Self {
        Self {
            clusters: vec![Cluster::default(); num_clusters],
            dce_aux: Vec::new(),
            mask: num_clusters - 1,
            generation: 0,
            stored_entries: 0,
        }
    }

    pub fn enable_dce(&mut self) {
        if self.dce_aux.len() != self.clusters.len() {
            self.dce_aux = vec![[DceAux::default(); CLUSTER_WAYS]; self.clusters.len()];
        }
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for c in &mut self.clusters {
            *c = Cluster::default();
        }
        for c in &mut self.dce_aux {
            for a in c.iter_mut() {
                *a = DceAux::default();
            }
        }
        self.stored_entries = 0;
    }

    pub fn stored_entries(&self) -> usize {
        self.stored_entries
    }

    pub fn capacity_entries(&self) -> usize {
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
    fn lookup_keys(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        cluster_lookup_keys(
            &self.clusters[self.cluster_idx(key_lo)],
            key_lo,
            key_hi,
            cur_atk,
            cur_def,
            is_or,
            use_dominance,
        )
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
    ) {
        let gen = self.generation;
        let idx = self.cluster_idx(key_lo);
        let (reset_dce_slot, added) = cluster_store(
            &mut self.clusters[idx],
            gen,
            key_lo,
            key_hi,
            is_or,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount,
            best_mv,
            use_dominance,
        );
        if added {
            self.stored_entries += 1;
        }
        if let Some(target) = reset_dce_slot {
            if !self.dce_aux.is_empty() {
                self.dce_aux[idx][target] = DceAux::default();
            }
        }
    }

    #[inline]
    fn lookup_dce_sum_mask(
        &self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
    ) -> u64 {
        if self.dce_aux.is_empty() {
            return u64::MAX;
        }
        let idx = self.cluster_idx(key_lo);
        let cluster = &self.clusters[idx];
        for i in 0..CLUSTER_WAYS {
            if cluster.tags[i] != key_lo {
                continue;
            }
            let e = cluster.slots[i];
            if e.valid()
                && e.key_hi == key_hi
                && e.is_or() == is_or
                && e.hand_atk == hand_atk
                && e.hand_def == hand_def
            {
                return self.dce_aux[idx][i].sum_mask;
            }
        }
        u64::MAX
    }

    #[inline]
    fn lookup_dce_node(
        &self,
        key_lo: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
    ) -> Option<(u32, u32, u64, u32, u32)> {
        if self.dce_aux.is_empty() {
            return None;
        }
        let idx = self.cluster_idx(key_lo);
        let cluster = &self.clusters[idx];
        for i in 0..CLUSTER_WAYS {
            if cluster.tags[i] != key_lo {
                continue;
            }
            let e = cluster.slots[i];
            if e.valid() && e.is_or() == is_or && e.hand_atk == hand_atk && e.hand_def == hand_def {
                let aux = self.dce_aux[idx][i];
                if aux.parent_lo != 0 {
                    return Some((e.pn, e.dn, aux.parent_lo, aux.parent_ha, aux.parent_hd));
                }
                return None;
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn store_dce_meta(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        parent: Option<(u64, u32, u32)>,
        sum_mask: u64,
    ) {
        if self.dce_aux.is_empty() {
            return;
        }
        let idx = self.cluster_idx(key_lo);
        let cluster = &self.clusters[idx];
        for i in 0..CLUSTER_WAYS {
            if cluster.tags[i] != key_lo {
                continue;
            }
            let e = cluster.slots[i];
            if e.valid()
                && e.key_hi == key_hi
                && e.is_or() == is_or
                && e.hand_atk == hand_atk
                && e.hand_def == hand_def
            {
                let aux = &mut self.dce_aux[idx][i];
                aux.sum_mask = sum_mask;
                if let Some((plo, pha, phd)) = parent {
                    aux.parent_lo = plo;
                    aux.parent_ha = pha;
                    aux.parent_hd = phd;
                }
                return;
            }
        }
    }
}

#[inline]
fn cluster_lookup_keys(
    cluster: &Cluster,
    key_lo: u64,
    key_hi: u64,
    cur_atk: u32,
    cur_def: u32,
    is_or: bool,
    use_dominance: bool,
) -> LookupHit {
    let mut exact_slot: Option<TtSlot> = None;
    for i in 0..CLUSTER_WAYS {
        if cluster.tags[i] != key_lo {
            continue;
        }
        let e = cluster.slots[i];
        if !e.valid() || e.key_hi != key_hi || e.is_or() != is_or {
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
            if !use_dominance {
                break;
            }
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
        };
    }

    LookupHit::Miss
}

#[allow(clippy::too_many_arguments)]
fn cluster_store(
    cluster: &mut Cluster,
    gen: u8,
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
) -> (Option<usize>, bool) {
    let mut empty_slot: Option<usize> = None;
    let mut worst_slot: usize = 0;
    let mut worst_prio: u64 = u64::MAX;

    for i in 0..CLUSTER_WAYS {
        let e = &mut cluster.slots[i];
        if !e.valid() {
            if empty_slot.is_none() {
                empty_slot = Some(i);
            }
            continue;
        }
        if cluster.tags[i] == key_lo && e.key_hi == key_hi && e.is_or() == is_or {
            if e.hand_atk == hand_atk && e.hand_def == hand_def {
                if (e.pn == 0 && pn > 0) || (e.dn == 0 && dn > 0) {
                    return (None, false);
                }
                if e.pn == 0 && pn == 0 && e.best_mv().is_some() {
                    e.amount = e.amount.max(amount);
                    return (None, false);
                }
                let kept_mv = best_mv.or_else(|| e.best_mv());
                e.pn = pn;
                e.dn = dn;
                e.amount = if e.generation() == gen {
                    e.amount.max(amount)
                } else {
                    amount
                };
                e.meta = TtSlot::pack_meta(is_or, gen, kept_mv);
                return (None, false);
            }
            if use_dominance {
                if pn == 0 && e.pn == 0 {
                    if hand_geq(hand_atk, e.hand_atk) && hand_geq(e.hand_def, hand_def) {
                        return (None, false);
                    }
                    if hand_geq(e.hand_atk, hand_atk) && hand_geq(hand_def, e.hand_def) {
                        let kept_mv = best_mv.or_else(|| e.best_mv());
                        *e = TtSlot {
                            key_hi,
                            hand_atk,
                            hand_def,
                            pn: 0,
                            dn: INF,
                            amount: e.amount.max(amount),
                            meta: TtSlot::pack_meta(is_or, gen, kept_mv),
                        };
                        return (None, false);
                    }
                }
                if dn == 0 && e.dn == 0 {
                    if hand_geq(e.hand_atk, hand_atk) && hand_geq(hand_def, e.hand_def) {
                        return (None, false);
                    }
                    if hand_geq(hand_atk, e.hand_atk) && hand_geq(e.hand_def, hand_def) {
                        *e = TtSlot {
                            key_hi,
                            hand_atk,
                            hand_def,
                            pn: INF,
                            dn: 0,
                            amount: e.amount.max(amount),
                            meta: TtSlot::pack_meta(is_or, gen, best_mv),
                        };
                        return (None, false);
                    }
                }
            }
        }
        let is_term = u64::from(e.pn == 0 || e.dn == 0);
        let same_gen = u64::from(e.generation() == gen);
        let prio = (is_term << 40) | (same_gen << 39) | u64::from(e.amount);
        if prio < worst_prio {
            worst_prio = prio;
            worst_slot = i;
        }
    }

    let (target, added) = if let Some(slot) = empty_slot {
        (slot, true)
    } else {
        (worst_slot, false)
    };
    cluster.tags[target] = key_lo;
    cluster.slots[target] = TtSlot {
        key_hi,
        hand_atk,
        hand_def,
        pn,
        dn,
        amount,
        meta: TtSlot::pack_meta(is_or, gen, best_mv),
    };
    (Some(target), added)
}

/// Sharded mutex-protected shared transposition table for parallel df-pn+.
struct SharedTt {
    shards: Vec<Mutex<Vec<Cluster>>>,
    shard_mask: usize,
    shard_shift: u32,
    cluster_mask: usize,
    generation: AtomicU8,
    stored_entries: AtomicUsize,
}

impl SharedTt {
    fn with_cluster_pow2(num_clusters: usize) -> Self {
        let num_clusters = num_clusters.next_power_of_two().max(1);
        let num_shards = num_clusters.min(4096);
        let shard_len = num_clusters / num_shards;
        let shards = (0..num_shards)
            .map(|_| Mutex::new(vec![Cluster::default(); shard_len]))
            .collect();
        Self {
            shards,
            shard_mask: num_shards - 1,
            shard_shift: num_shards.trailing_zeros(),
            cluster_mask: num_clusters - 1,
            generation: AtomicU8::new(0),
            stored_entries: AtomicUsize::new(0),
        }
    }

    fn clear(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        for shard in &self.shards {
            let mut g = shard.lock().unwrap();
            for c in g.iter_mut() {
                *c = Cluster::default();
            }
        }
        self.stored_entries.store(0, Ordering::Relaxed);
    }

    fn stored_entries(&self) -> usize {
        self.stored_entries.load(Ordering::Relaxed)
    }

    #[inline]
    fn shard_loc(&self, key_lo: u64) -> (usize, usize) {
        let cidx = (key_lo as usize) & self.cluster_mask;
        (cidx & self.shard_mask, cidx >> self.shard_shift)
    }
}

trait TtBackend {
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

    #[inline]
    fn prefetch(&self, _key_lo: u64) {}

    fn lookup_keys(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit;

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
    );

    fn lookup_dce_sum_mask(
        &self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
    ) -> u64;

    fn lookup_dce_node(
        &self,
        key_lo: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
    ) -> Option<(u32, u32, u64, u32, u32)>;

    #[allow(clippy::too_many_arguments)]
    fn store_dce_meta(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        parent: Option<(u64, u32, u32)>,
        sum_mask: u64,
    );
}

impl TtBackend for TtTable {
    #[inline(always)]
    fn prefetch(&self, key_lo: u64) {
        TtTable::prefetch(self, key_lo);
    }

    #[inline]
    fn lookup_keys(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        TtTable::lookup_keys(self, key_lo, key_hi, cur_atk, cur_def, is_or, use_dominance)
    }

    #[inline]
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
    ) {
        TtTable::store(
            self,
            key_lo,
            key_hi,
            is_or,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount,
            best_mv,
            use_dominance,
        );
    }

    #[inline]
    fn lookup_dce_sum_mask(
        &self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
    ) -> u64 {
        TtTable::lookup_dce_sum_mask(self, key_lo, key_hi, is_or, hand_atk, hand_def)
    }

    #[inline]
    fn lookup_dce_node(
        &self,
        key_lo: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
    ) -> Option<(u32, u32, u64, u32, u32)> {
        TtTable::lookup_dce_node(self, key_lo, is_or, hand_atk, hand_def)
    }

    #[inline]
    fn store_dce_meta(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        parent: Option<(u64, u32, u32)>,
        sum_mask: u64,
    ) {
        TtTable::store_dce_meta(
            self, key_lo, key_hi, is_or, hand_atk, hand_def, parent, sum_mask,
        );
    }
}

impl TtBackend for &SharedTt {
    #[inline]
    fn lookup_keys(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        let (sidx, lidx) = self.shard_loc(key_lo);
        let g = self.shards[sidx].lock().unwrap();
        cluster_lookup_keys(
            &g[lidx],
            key_lo,
            key_hi,
            cur_atk,
            cur_def,
            is_or,
            use_dominance,
        )
    }

    #[inline]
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
    ) {
        let (sidx, lidx) = self.shard_loc(key_lo);
        let gen = self.generation.load(Ordering::Relaxed);
        let (_, added) = {
            let mut g = self.shards[sidx].lock().unwrap();
            cluster_store(
                &mut g[lidx],
                gen,
                key_lo,
                key_hi,
                is_or,
                hand_atk,
                hand_def,
                pn,
                dn,
                amount,
                best_mv,
                use_dominance,
            )
        };
        if added {
            self.stored_entries.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[inline]
    fn lookup_dce_sum_mask(
        &self,
        _key_lo: u64,
        _key_hi: u64,
        _is_or: bool,
        _hand_atk: u32,
        _hand_def: u32,
    ) -> u64 {
        u64::MAX
    }

    #[inline]
    fn lookup_dce_node(
        &self,
        _key_lo: u64,
        _is_or: bool,
        _hand_atk: u32,
        _hand_def: u32,
    ) -> Option<(u32, u32, u64, u32, u32)> {
        None
    }

    #[inline]
    fn store_dce_meta(
        &mut self,
        _key_lo: u64,
        _key_hi: u64,
        _is_or: bool,
        _hand_atk: u32,
        _hand_def: u32,
        _parent: Option<(u64, u32, u32)>,
        _sum_mask: u64,
    ) {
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

fn filter_mirror_duplicate_checks_in_place(moves: &mut MoveList) {
    let len = moves.len();
    let mut write = 0usize;
    let slice = moves.as_mut_slice();
    for i in 0..len {
        let mv = slice[i];
        let mm = mirror_move(mv);
        if mv == mm || !slice[..write].contains(&mm) {
            slice[write] = mv;
            write += 1;
        }
    }
    moves.truncate(write);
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
        let moved_att = moved_pc.map_or(0u128, |mp| piece_att_bb(to, mp, child.occ_all()));
        let escapes = (king_att_bb(ksq) & !child.occ(def_color) & !moved_att).count_ones();
        if escapes <= 1 {
            dn += UNIT;
        } else if escapes >= 4 {
            pn += UNIT;
        }
        let tf = file_of(to);
        let tr = rank_of(to);
        if ((tf - kf).abs() > 1 || (tr - kr).abs() > 1)
            && (mv.from.is_none() || (moved_att & (1u128 << ksq)) != 0)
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
        let escapes = (king_att_bb(mv.to) & !child.occ(def_color)).count_ones();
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

#[derive(Clone, Copy)]
struct ChildState {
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
    captured: Option<Piece>,
    min_cyc_depth: u16,
    hd: bool,
    has_bound: bool,
    reprove_blocked: bool,
}

impl ChildState {
    #[inline(always)]
    fn bound_pair(self) -> Option<([u8; 7], [u8; 7])> {
        if self.has_bound {
            Some((unpack_hand(self.bound_atk), unpack_hand(self.bound_def)))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
struct SearchNodeOut {
    pn: u32,
    dn: u32,
    hd: bool,
    min_cyc_depth: u16,
    proof_hand: Option<([u8; 7], [u8; 7])>,
    disproof_hand: Option<([u8; 7], [u8; 7])>,
}

impl SearchNodeOut {
    #[inline(always)]
    const fn unknown() -> Self {
        Self {
            pn: 1,
            dn: 1,
            hd: false,
            min_cyc_depth: u16::MAX,
            proof_hand: None,
            disproof_hand: None,
        }
    }

    #[inline(always)]
    const fn proven(proof_hand: ([u8; 7], [u8; 7])) -> Self {
        Self {
            pn: 0,
            dn: INF,
            hd: false,
            min_cyc_depth: u16::MAX,
            proof_hand: Some(proof_hand),
            disproof_hand: None,
        }
    }

    #[inline(always)]
    const fn disproven(disproof_hand: ([u8; 7], [u8; 7])) -> Self {
        Self {
            pn: INF,
            dn: 0,
            hd: false,
            min_cyc_depth: u16::MAX,
            proof_hand: None,
            disproof_hand: Some(disproof_hand),
        }
    }

    #[inline(always)]
    const fn hd_disproven(min_cyc_depth: u16) -> Self {
        Self {
            pn: INF,
            dn: 0,
            hd: true,
            min_cyc_depth,
            proof_hand: None,
            disproof_hand: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtVerdict {
    Mate,
    NoMate,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct TtSearchStats {
    pub verdict: TtVerdict,
    pub visits: u64,
    pub tt_entries: usize,
    pub max_depth: usize,
    pub dom_proof_hits: u64,
    pub dom_disproof_hits: u64,
    pub dce_triggers: u64,
    pub lemma_stores: u64,
    pub lemma_hits: u64,
    pub proof_ms: u128,
    pub proof_us: u64,
}

pub struct TtSolver {
    tt: TtTable,
    shared_tt: Option<SharedTt>,
    tt_clusters: usize,
    threads: usize,
    attacker_color: Color,
    use_dominance: bool,
    delayed_interpositions: bool,
    double_count_elim: bool,
    dce_adaptive: bool,
    use_lemmas: bool,
    lemmas_adaptive: bool,
    cycle_resolve: bool,
    visit_budget: u64,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
}

impl TtSolver {
    pub fn new(tt_mb: usize) -> Self {
        let tt = TtTable::with_mb(tt_mb);
        let tt_clusters = tt.clusters.len();
        Self {
            tt,
            shared_tt: None,
            tt_clusters,
            threads: 1,
            attacker_color: Color::Black,
            use_dominance: true,
            delayed_interpositions: true,
            double_count_elim: false,
            dce_adaptive: false,
            use_lemmas: false,
            lemmas_adaptive: false,
            cycle_resolve: false,
            visit_budget: 100_000_000,
            stop: None,
            deadline: None,
        }
    }

    pub fn with_clusters_for_test(clusters_pow2: usize) -> Self {
        let tt = TtTable::with_clusters_for_test(clusters_pow2);
        let tt_clusters = tt.clusters.len();
        Self {
            tt,
            shared_tt: None,
            tt_clusters,
            threads: 1,
            attacker_color: Color::Black,
            use_dominance: true,
            delayed_interpositions: true,
            double_count_elim: false,
            dce_adaptive: false,
            use_lemmas: false,
            lemmas_adaptive: false,
            cycle_resolve: false,
            visit_budget: 100_000_000,
            stop: None,
            deadline: None,
        }
    }

    pub fn set_double_count_elim(&mut self, on: bool) {
        self.double_count_elim = on;
        if on {
            self.tt.enable_dce();
        }
    }

    pub fn set_dce_adaptive(&mut self, on: bool) {
        self.dce_adaptive = on;
        if on {
            self.tt.enable_dce();
        }
    }

    pub fn set_use_lemmas(&mut self, on: bool) {
        self.use_lemmas = on;
    }

    pub fn set_lemmas_adaptive(&mut self, on: bool) {
        self.lemmas_adaptive = on;
    }

    pub fn set_cycle_resolve(&mut self, on: bool) {
        self.cycle_resolve = on;
    }

    pub fn set_threads(&mut self, threads: usize) {
        self.threads = threads.max(1);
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

    fn cancelled(&self) -> bool {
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

    pub fn solve(&mut self, board: &Board) -> TtSearchStats {
        self.attacker_color = board.turn;
        if self.threads <= 1 {
            self.shared_tt = None;
            if self.tt.clusters.len() != self.tt_clusters {
                self.tt = TtTable::with_cluster_pow2(self.tt_clusters);
                if self.double_count_elim || self.dce_adaptive {
                    self.tt.enable_dce();
                }
            }
            self.tt.clear();
            let t0 = Instant::now();
            let mut worker = Worker::new(
                &mut self.tt,
                self.attacker_color,
                self.use_dominance,
                self.delayed_interpositions,
                self.double_count_elim,
                self.dce_adaptive,
                self.use_lemmas,
                self.lemmas_adaptive,
                self.cycle_resolve,
                self.visit_budget,
                self.stop.as_ref(),
                self.deadline,
                None,
                0,
            );
            let mut work = board.clone();
            let res = worker.search_node(&mut work, true, INF, INF, None);
            let elapsed = t0.elapsed();

            let verdict = if worker.aborted {
                TtVerdict::Unknown
            } else if res.pn == 0 {
                TtVerdict::Mate
            } else if res.dn == 0 && !res.hd {
                TtVerdict::NoMate
            } else {
                TtVerdict::Unknown
            };
            let visits = worker.visits;
            let max_depth = worker.max_depth;
            let dom_proof_hits = worker.dom_proof_hits;
            let dom_disproof_hits = worker.dom_disproof_hits;
            let dce_triggers = worker.dce_triggers;
            let lemma_stores = worker.lemmas.stores;
            let lemma_hits = worker.lemmas.hits;

            TtSearchStats {
                verdict,
                visits,
                tt_entries: self.tt.stored_entries(),
                max_depth,
                dom_proof_hits,
                dom_disproof_hits,
                dce_triggers,
                lemma_stores,
                lemma_hits,
                proof_ms: elapsed.as_millis(),
                proof_us: elapsed.as_micros() as u64,
            }
        } else {
            if self.shared_tt.is_none() {
                self.tt = TtTable::with_clusters_for_test(1);
                self.shared_tt = Some(SharedTt::with_cluster_pow2(self.tt_clusters));
            }
            let shared = self.shared_tt.as_ref().unwrap();
            shared.clear();

            let t0 = Instant::now();
            if self.cancelled() {
                let elapsed = t0.elapsed();
                return TtSearchStats {
                    verdict: TtVerdict::Unknown,
                    visits: 0,
                    tt_entries: 0,
                    max_depth: 0,
                    dom_proof_hits: 0,
                    dom_disproof_hits: 0,
                    dce_triggers: 0,
                    lemma_stores: 0,
                    lemma_hits: 0,
                    proof_ms: elapsed.as_millis(),
                    proof_us: elapsed.as_micros() as u64,
                };
            }

            let num_workers = self.threads.min(self.visit_budget.max(1) as usize).max(1);
            let ctrl = SharedSearchCtrl {
                found_stop: AtomicBool::new(false),
                global_visits: AtomicU64::new(0),
                visit_budget: self.visit_budget,
                ext_stop: self.stop.clone(),
                deadline: self.deadline,
            };
            let use_dominance = self.use_dominance;
            let delayed_inter = self.delayed_interpositions;
            let use_lemmas = self.use_lemmas;
            let lemmas_adaptive = self.lemmas_adaptive;
            let cycle_resolve = self.cycle_resolve;
            let visit_budget = self.visit_budget;
            let stop_ref = self.stop.as_ref();
            let deadline = self.deadline;
            let attacker_color = self.attacker_color;

            let results: Vec<(TtVerdict, u64, usize, u64, u64, u64, u64)> =
                std::thread::scope(|s| {
                    let mut handles = Vec::with_capacity(num_workers);
                    for tid in 0..num_workers {
                        let ctrl_ref = &ctrl;
                        handles.push(s.spawn(move || {
                            let mut backend = shared;
                            let mut worker = Worker::new(
                                &mut backend,
                                attacker_color,
                                use_dominance,
                                delayed_inter,
                                false,
                                false,
                                use_lemmas,
                                lemmas_adaptive,
                                cycle_resolve,
                                visit_budget,
                                stop_ref,
                                deadline,
                                Some(ctrl_ref),
                                tid,
                            );
                            let mut work = board.clone();
                            let res = worker.search_node(&mut work, true, INF, INF, None);
                            let v = if worker.aborted {
                                TtVerdict::Unknown
                            } else if res.pn == 0 {
                                ctrl_ref.found_stop.store(true, Ordering::Release);
                                TtVerdict::Mate
                            } else if res.dn == 0 && !res.hd {
                                ctrl_ref.found_stop.store(true, Ordering::Release);
                                TtVerdict::NoMate
                            } else {
                                TtVerdict::Unknown
                            };
                            (
                                v,
                                worker.visits,
                                worker.max_depth,
                                worker.dom_proof_hits,
                                worker.dom_disproof_hits,
                                worker.lemmas.stores,
                                worker.lemmas.hits,
                            )
                        }));
                    }
                    handles.into_iter().map(|h| h.join().unwrap()).collect()
                });

            let elapsed = t0.elapsed();
            let mut verdict = TtVerdict::Unknown;
            let mut total_visits = 0u64;
            let mut max_depth = 0usize;
            let mut dom_proof_hits = 0u64;
            let mut dom_disproof_hits = 0u64;
            let mut lemma_stores = 0u64;
            let mut lemma_hits = 0u64;

            for (v, vis, md, dp, dd, ls, lh) in results {
                if v == TtVerdict::Mate {
                    verdict = TtVerdict::Mate;
                } else if v == TtVerdict::NoMate && verdict != TtVerdict::Mate {
                    verdict = TtVerdict::NoMate;
                }
                total_visits += vis;
                max_depth = max_depth.max(md);
                dom_proof_hits += dp;
                dom_disproof_hits += dd;
                lemma_stores += ls;
                lemma_hits += lh;
            }

            TtSearchStats {
                verdict,
                visits: total_visits,
                tt_entries: shared.stored_entries(),
                max_depth,
                dom_proof_hits,
                dom_disproof_hits,
                dce_triggers: 0,
                lemma_stores,
                lemma_hits,
                proof_ms: elapsed.as_millis(),
                proof_us: elapsed.as_micros() as u64,
            }
        }
    }

    /// Re-extract a strictly acyclic `ProofDag` rooted at `root` from the TT,
    /// re-proving any evicted or cyclic subtrees inside the same TT on demand.
    pub fn extract_proof_dag(
        &mut self,
        root: &Board,
        ctl: &mut Control,
    ) -> Result<Option<(ProofDag, ProofId)>, StopReason> {
        let mut dag = ProofDag::new();
        let mut memo: HashMap<ExactBoardKey, ProofId> = HashMap::new();
        let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
        let mut work = root.clone();
        let root_id = if self.threads > 1 {
            let Some(shared) = self.shared_tt.as_ref() else {
                return Ok(None);
            };
            let mut backend = shared;
            let mut worker = Worker::new(
                &mut backend,
                self.attacker_color,
                self.use_dominance,
                self.delayed_interpositions,
                false,
                false,
                self.use_lemmas,
                self.lemmas_adaptive,
                self.cycle_resolve,
                u64::MAX,
                self.stop.as_ref(),
                self.deadline,
                None,
                0,
            );
            worker.extract_rec(&mut work, true, &mut dag, &mut memo, &mut on_stack, ctl)?
        } else {
            let mut worker = Worker::new(
                &mut self.tt,
                self.attacker_color,
                self.use_dominance,
                self.delayed_interpositions,
                self.double_count_elim,
                self.dce_adaptive,
                self.use_lemmas,
                self.lemmas_adaptive,
                self.cycle_resolve,
                u64::MAX,
                self.stop.as_ref(),
                self.deadline,
                None,
                0,
            );
            worker.extract_rec(&mut work, true, &mut dag, &mut memo, &mut on_stack, ctl)?
        };
        let Some(root_id) = root_id else {
            return Ok(None);
        };
        dag.set_root(root_id);
        Ok(Some((dag, root_id)))
    }
}

struct SharedSearchCtrl {
    found_stop: AtomicBool,
    global_visits: AtomicU64,
    visit_budget: u64,
    ext_stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
}

struct Worker<'a, T: TtBackend> {
    tt: &'a mut T,
    attacker_color: Color,
    use_dominance: bool,
    delayed_interpositions: bool,
    double_count_elim: bool,
    dce_adaptive: bool,
    use_lemmas: bool,
    lemmas_adaptive: bool,
    cycle_resolve: bool,
    visit_budget: u64,
    stop: Option<&'a Arc<AtomicBool>>,
    deadline: Option<Instant>,
    shared_ctrl: Option<&'a SharedSearchCtrl>,
    tid: usize,
    rng: u64,
    visits: u64,
    last_flushed_visits: u64,
    max_depth: usize,
    dom_proof_hits: u64,
    dom_disproof_hits: u64,
    dce_triggers: u64,
    aborted: bool,
    path: Vec<u64>,
    path_counts: [u16; 256],
    dce_stack: Vec<DceFrame>,
    dce_child_pool: Vec<(u64, u32, u32)>,
    move_arena: Vec<Move>,
    child_arena: Vec<ChildState>,
    scratch_moves: MoveList,
    scratch_real: MoveList,
    scratch_inter: MoveList,
    scratch_deferred: MoveList,
    lemmas: LemmaTable,
}

impl<'a, T: TtBackend> Worker<'a, T> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        tt: &'a mut T,
        attacker_color: Color,
        use_dominance: bool,
        delayed_interpositions: bool,
        double_count_elim: bool,
        dce_adaptive: bool,
        use_lemmas: bool,
        lemmas_adaptive: bool,
        cycle_resolve: bool,
        visit_budget: u64,
        stop: Option<&'a Arc<AtomicBool>>,
        deadline: Option<Instant>,
        shared_ctrl: Option<&'a SharedSearchCtrl>,
        tid: usize,
    ) -> Self {
        Self {
            tt,
            attacker_color,
            use_dominance,
            delayed_interpositions,
            double_count_elim,
            dce_adaptive,
            use_lemmas,
            lemmas_adaptive,
            cycle_resolve,
            visit_budget,
            stop,
            deadline,
            shared_ctrl,
            tid,
            rng: (tid as u64)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(0x517C_C1B7_2722_0A95),
            visits: 0,
            last_flushed_visits: 0,
            max_depth: 0,
            dom_proof_hits: 0,
            dom_disproof_hits: 0,
            dce_triggers: 0,
            aborted: false,
            path: Vec::with_capacity(256),
            path_counts: [0u16; 256],
            dce_stack: Vec::with_capacity(256),
            dce_child_pool: Vec::with_capacity(if double_count_elim || dce_adaptive {
                2048
            } else {
                0
            }),
            move_arena: Vec::with_capacity(4096),
            child_arena: Vec::with_capacity(4096),
            scratch_moves: MoveList::new(),
            scratch_real: MoveList::new(),
            scratch_inter: MoveList::new(),
            scratch_deferred: MoveList::new(),
            lemmas: LemmaTable::new(),
        }
    }

    #[inline]
    fn cancelled_external(stop: Option<&Arc<AtomicBool>>, deadline: Option<Instant>) -> bool {
        if let Some(flag) = stop {
            if flag.load(Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                return true;
            }
        }
        false
    }

    #[inline]
    fn step_and_check_cancel(&mut self) -> bool {
        self.visits += 1;
        if let Some(ctrl) = self.shared_ctrl {
            let flush_mask = if ctrl.visit_budget < 8192 { 0 } else { 255 };
            if self.visits == 1 || (self.visits & flush_mask) == 0 {
                let delta = self.visits - self.last_flushed_visits;
                self.last_flushed_visits = self.visits;
                let total = ctrl.global_visits.fetch_add(delta, Ordering::Relaxed) + delta;
                if total > ctrl.visit_budget
                    || ctrl.found_stop.load(Ordering::Relaxed)
                    || Self::cancelled_external(ctrl.ext_stop.as_ref(), ctrl.deadline)
                {
                    self.aborted = true;
                    return true;
                }
            }
            false
        } else if self.visits > self.visit_budget
            || ((self.visits == 1 || (self.visits & 511) == 0)
                && Self::cancelled_external(self.stop, self.deadline))
        {
            self.aborted = true;
            true
        } else {
            false
        }
    }

    fn extract_footprint_from_tt(
        &self,
        board: &mut Board,
        is_or: bool,
        budget: &mut usize,
        visited: &mut Vec<u64>,
    ) -> Footprint {
        if *budget == 0
            || board.king_sq(self.attacker_color).is_some()
            || visited.contains(&board.hash)
        {
            return Footprint::invalid();
        }
        *budget -= 1;
        visited.push(board.hash);

        let out = if is_or {
            if let Some(fp) = self.lemmas.lookup_fp(board, self.attacker_color) {
                fp
            } else {
                let hint_mv =
                    match self
                        .tt
                        .lookup(board, self.attacker_color, true, self.use_dominance)
                    {
                        LookupHit::Proven { best_mv, .. } | LookupHit::Exact { best_mv, .. } => {
                            best_mv
                        }
                        _ => None,
                    };
                let mut checks = checking_moves(board);
                if let Some(hmv) = hint_mv {
                    if let Some(pos) = checks.iter().position(|&m| m == hmv) {
                        checks.swap(0, pos);
                    }
                }
                let mut found = Footprint::invalid();
                for mv in checks {
                    if mv.drop_kind == Some(PieceKind::Pawn) {
                        continue;
                    }
                    let undo = board.make_move(mv);
                    let child_fp = if is_mated(board) {
                        compute_checkmate_leaf_footprint(board, self.attacker_color)
                    } else if matches!(
                        self.tt
                            .lookup(board, self.attacker_color, false, self.use_dominance),
                        LookupHit::Proven { .. }
                    ) {
                        self.extract_footprint_from_tt(board, false, budget, visited)
                    } else {
                        Footprint::invalid()
                    };
                    board.unmake_move(mv, undo);
                    if child_fp.valid {
                        found = backprop_or_footprint(board, self.attacker_color, mv, child_fp);
                        if found.valid {
                            break;
                        }
                    }
                }
                found
            }
        } else if is_mated(board) {
            compute_checkmate_leaf_footprint(board, self.attacker_color)
        } else {
            let legal = legal_moves(board);
            if legal.is_empty() {
                Footprint::invalid()
            } else {
                let mut escaped_to_bb = 0u128;
                let mut merged_mask = 0u128;
                let mut merged_no_or_pfiles = 0u16;
                let mut merged_req_and_pfiles = 0u16;
                let mut merged_hand = [0u8; 7];
                let mut merged_max_and_hand = FP_MAX_HAND;
                let mut ok = true;

                for mv in legal {
                    if let Some(from) = mv.from {
                        if board.squares[from as usize].is_some_and(|p| p.kind == PieceKind::King) {
                            escaped_to_bb |= sq_bit(mv.to);
                        }
                    }
                    let undo = board.make_move(mv);
                    let mut child_fp = self.extract_footprint_from_tt(board, true, budget, visited);
                    board.unmake_move(mv, undo);

                    if !child_fp.valid
                        || !adjust_max_and_hand_before_and_move(
                            board,
                            mv,
                            &mut child_fp.max_and_hand,
                        )
                    {
                        ok = false;
                        break;
                    }
                    if mv.drop_kind == Some(PieceKind::Pawn) {
                        child_fp.req_and_pawn_files &= !(1u16 << (file_of(mv.to) as u32));
                    }

                    merged_mask |= child_fp.mask | sq_bit(mv.to);
                    if let Some(from) = mv.from {
                        merged_mask |= sq_bit(from) | between_bb(from, mv.to);
                    }
                    merged_no_or_pfiles |= child_fp.no_or_pawn_files;
                    merged_req_and_pfiles |= child_fp.req_and_pawn_files;
                    merged_hand = merge_proof_hand(merged_hand, child_fp.proof_hand);
                    merged_max_and_hand =
                        intersect_max_and_hand(merged_max_and_hand, child_fp.max_and_hand);

                    if merged_mask.count_ones() > MAX_MASK_POPCOUNT {
                        ok = false;
                        break;
                    }
                }

                if ok {
                    record_interposition_constraints(
                        board,
                        self.attacker_color,
                        &mut merged_max_and_hand,
                        &mut merged_req_and_pfiles,
                    );
                    merged_mask |= and_node_closure_mask(board, self.attacker_color, escaped_to_bb);
                    let valid = merged_mask.count_ones() <= MAX_MASK_POPCOUNT
                        && (board.occ_all() & merged_mask).count_ones() as usize
                            <= MAX_LEMMA_PIECES;
                    Footprint {
                        mask: merged_mask,
                        no_or_pawn_files: merged_no_or_pfiles,
                        req_and_pawn_files: merged_req_and_pfiles,
                        proof_hand: merged_hand,
                        max_and_hand: merged_max_and_hand,
                        valid,
                    }
                } else {
                    Footprint::invalid()
                }
            }
        };

        visited.pop();
        out
    }

    fn eliminate_double_count(
        &mut self,
        child_key: (u64, u32, u32),
        node_key: (u64, u32, u32, bool),
    ) {
        let (child_lo, child_ha, child_hd) = child_key;
        let (n_lo, n_ha, n_hd, n_is_or) = node_key;
        let stack_len = self.dce_stack.len();
        if stack_len < 2 {
            return;
        }
        let mut cur_lo = child_lo;
        let mut cur_ha = child_ha;
        let mut cur_hd = child_hd;
        let mut cur_is_or = !n_is_or;
        let mut last_pn = INF;
        let mut last_dn = INF;
        let mut pn_flag = true;
        let mut dn_flag = true;

        for step in 0..stack_len {
            if !pn_flag && !dn_flag {
                break;
            }
            let Some((pn, dn, parent_lo, parent_ha, parent_hd)) =
                self.tt.lookup_dce_node(cur_lo, cur_is_or, cur_ha, cur_hd)
            else {
                break;
            };
            if step == 0 && parent_lo == n_lo && parent_ha == n_ha && parent_hd == n_hd {
                break;
            }
            if dn > last_dn.saturating_add(ANCESTOR_SEARCH_THRESHOLD) {
                dn_flag = false;
            }
            if pn > last_pn.saturating_add(ANCESTOR_SEARCH_THRESHOLD) {
                pn_flag = false;
            }
            let expected_parent_is_or = !cur_is_or;
            let in_ancestors = self.dce_stack[..stack_len - 1].iter().any(|f| {
                f.key_lo == parent_lo
                    && f.ha == parent_ha
                    && f.hd == parent_hd
                    && f.is_or == expected_parent_is_or
            });
            if in_ancestors {
                if (expected_parent_is_or && dn_flag) || (!expected_parent_is_or && pn_flag) {
                    let edge = BranchRootEdge {
                        root_lo: parent_lo,
                        root_ha: parent_ha,
                        root_hd: parent_hd,
                        root_is_or: expected_parent_is_or,
                        child_lo: cur_lo,
                        child_ha: cur_ha,
                        child_hd: cur_hd,
                    };
                    for idx in (0..stack_len - 1).rev() {
                        let f = &mut self.dce_stack[idx];
                        if f.key_lo == edge.root_lo
                            && f.ha == edge.root_ha
                            && f.hd == edge.root_hd
                            && f.is_or == edge.root_is_or
                        {
                            if self.dce_adaptive && (f.loop_iters < 2 || f.delta_minus_best < 4) {
                                break;
                            }
                            let mut changed = false;
                            if let Some(bi) = f.best_idx {
                                if bi < 64 && (f.sum_mask & (1u64 << bi)) != 0 {
                                    f.sum_mask &= !(1u64 << bi);
                                    changed = true;
                                }
                            }
                            let pool =
                                &self.dce_child_pool[f.child_start..f.child_start + f.child_len];
                            for (j, &(ck_lo, ck_ha, ck_hd)) in pool.iter().enumerate() {
                                if ck_lo == edge.child_lo
                                    && ck_ha == edge.child_ha
                                    && ck_hd == edge.child_hd
                                {
                                    if j < 64 && (f.sum_mask & (1u64 << j)) != 0 {
                                        f.sum_mask &= !(1u64 << j);
                                        changed = true;
                                    }
                                    break;
                                }
                            }
                            if changed {
                                self.dce_triggers += 1;
                            }
                            break;
                        }
                        if f.is_or == edge.root_is_or
                            && f.delta_minus_best > ANCESTOR_SEARCH_THRESHOLD
                        {
                            break;
                        }
                    }
                }
                break;
            }
            cur_lo = parent_lo;
            cur_ha = parent_ha;
            cur_hd = parent_hd;
            cur_is_or = expected_parent_is_or;
            last_pn = pn;
            last_dn = dn;
        }
    }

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

        let mut undo_opt = None;
        let reprove_blocked = if let Some(avoid) = reprove_avoid {
            let undo = board.make_move(mv);
            let blocked = avoid.contains(&ExactBoardKey::from_board(board));
            undo_opt = Some(undo);
            blocked
        } else {
            false
        };

        let on_path_idx = if self.path_counts[(child_hash & 255) as usize] != 0 {
            self.path.iter().position(|&h| h == child_hash)
        } else {
            None
        };
        if on_path_idx.is_some() || reprove_blocked {
            if let Some(undo) = undo_opt {
                board.unmake_move(mv, undo);
            }
            let min_cyc_depth = if reprove_blocked && on_path_idx.is_none() {
                0
            } else {
                on_path_idx.unwrap_or(0).min(u16::MAX as usize - 1) as u16
            };
            return ChildState {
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
                captured: parent_captured,
                min_cyc_depth,
                hd: true,
                has_bound: false,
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
                    hash: child_hash,
                    board_hash: bh1,
                    board_hash2: bh2,
                    mv,
                    atk_bits,
                    def_bits,
                    pn: 0,
                    dn: INF,
                    bound_atk: pack_hand(&proof_hand.0),
                    bound_def: pack_hand(&proof_hand.1),
                    captured: parent_captured,
                    min_cyc_depth: u16::MAX,
                    hd: false,
                    has_bound: true,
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
                    hash: child_hash,
                    board_hash: bh1,
                    board_hash2: bh2,
                    mv,
                    atk_bits,
                    def_bits,
                    pn: INF,
                    dn: 0,
                    bound_atk: pack_hand(&atk_cap),
                    bound_def: pack_hand(&def_need),
                    captured: parent_captured,
                    min_cyc_depth: u16::MAX,
                    hd: false,
                    has_bound: true,
                    reprove_blocked,
                };
            }
            LookupHit::Exact { pn, dn, .. } => {
                if let Some(undo) = undo_opt {
                    board.unmake_move(mv, undo);
                }
                return ChildState {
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
                    captured: parent_captured,
                    min_cyc_depth: u16::MAX,
                    hd: false,
                    has_bound: false,
                    reprove_blocked,
                };
            }
            LookupHit::Miss => {}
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
            self.tt
                .store(bh1, bh2, false, ha, hd, 0, INF, 1, None, self.use_dominance);
            board.unmake_move(mv, undo);
            return ChildState {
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
                captured: parent_captured,
                min_cyc_depth: u16::MAX,
                hd: false,
                has_bound: true,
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
        ChildState {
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
            captured: parent_captured,
            min_cyc_depth: u16::MAX,
            hd: false,
            has_bound: false,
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
    ) -> SearchNodeOut {
        if self.step_and_check_cancel() {
            return SearchNodeOut::unknown();
        }

        let bh = board.hash;
        self.path.push(bh);
        self.path_counts[(bh & 255) as usize] += 1;
        if self.path.len() > self.max_depth {
            self.max_depth = self.path.len();
        }
        let res = self.search_inner(board, is_or, thpn, thdn, reprove_avoid);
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
    ) -> SearchNodeOut {
        let visits_at_entry = self.visits;
        let cur_atk = *board.hand(self.attacker_color);
        let cur_def = *board.hand(self.attacker_color.opp());
        let cur_atk_bits = pack_hand(&cur_atk);
        let cur_def_bits = pack_hand(&cur_def);

        let hint_mv = if reprove_avoid.is_none() {
            match self.tt.lookup_keys(
                board.board_hash,
                board.board_hash2,
                cur_atk_bits,
                cur_def_bits,
                is_or,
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
                    return SearchNodeOut::proven(proof_hand);
                }
                LookupHit::Disproven {
                    atk_cap,
                    def_need,
                    via_dom,
                } => {
                    if via_dom {
                        self.dom_disproof_hits += 1;
                    }
                    return SearchNodeOut::disproven((atk_cap, def_need));
                }
                LookupHit::Exact { best_mv, .. } => best_mv,
                LookupHit::Miss => None,
            }
        } else {
            None
        };

        let lemmas_on = (self.use_lemmas || self.lemmas_adaptive)
            && is_or
            && reprove_avoid.is_none()
            && (!self.lemmas_adaptive || self.lemmas.stores > 0);
        if lemmas_on {
            if let Some(lemma) = self.lemmas.lookup(board, self.attacker_color) {
                let proof_hand = lemma.proof_hand;
                let max_and = lemma.max_and_hand;
                let best_mv = lemma.best_mv;
                let (ha, hd) = if self.use_dominance {
                    (pack_hand(&proof_hand), pack_hand(&max_and))
                } else {
                    (cur_atk_bits, cur_def_bits)
                };
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    true,
                    ha,
                    hd,
                    0,
                    INF,
                    1,
                    Some(best_mv),
                    self.use_dominance,
                );
                return SearchNodeOut::proven((proof_hand, max_and));
            }
        }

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
            );
            return SearchNodeOut::proven((atk_need, def_cap));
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
                    1,
                    None,
                    self.use_dominance,
                );
                return SearchNodeOut::disproven((atk_cap, def_need));
            }
            if reprove_avoid.is_none() && is_horizontally_symmetric(board) {
                filter_mirror_duplicate_checks_in_place(&mut self.scratch_moves);
            }
            order_checking_moves(board, self.scratch_moves.as_mut_slice());
            self.scratch_moves.len()
        } else if self.delayed_interpositions {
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
                    1,
                    None,
                    self.use_dominance,
                );
                return SearchNodeOut::proven((atk_need, def_cap));
            }
            build_delayed_evasions_into(
                board,
                &self.scratch_real,
                &mut self.scratch_inter,
                &mut self.scratch_moves,
                &mut self.scratch_deferred,
            )
        } else {
            gen_moves_into(
                board,
                false,
                &mut self.scratch_moves,
                &mut self.scratch_inter,
            );
            if self.scratch_moves.is_empty() {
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
                );
                return SearchNodeOut::proven((atk_need, def_cap));
            }
            self.scratch_moves.len()
        };

        let use_dce = (self.double_count_elim || self.dce_adaptive) && reprove_avoid.is_none();
        if !use_dce {
            if let Some(hmv) = hint_mv {
                let lim = defer_start.min(self.scratch_moves.len());
                let slice = &mut self.scratch_moves.as_mut_slice()[..lim];
                if let Some(pos) = slice.iter().position(|&m| m == hmv) {
                    slice.swap(0, pos);
                }
            }
        }

        let move_start = self.move_arena.len();
        self.move_arena
            .extend_from_slice(self.scratch_moves.as_slice());
        let total_moves = self.move_arena.len() - move_start;
        let child_start = self.child_arena.len();
        let initial_awake = defer_start.min(total_moves);
        if self.shared_ctrl.is_none() && reprove_avoid.is_none() {
            for i in 0..initial_awake.min(16) {
                let bh1 = board.peek_board_hash(self.move_arena[move_start + i]);
                self.tt.prefetch(bh1);
            }
        }
        for i in 0..initial_awake {
            let mv = self.move_arena[move_start + i];
            let child =
                self.init_child(board, mv, !is_or, cur_atk_bits, cur_def_bits, reprove_avoid);
            self.child_arena.push(child);
        }

        let dce_parent = if use_dce {
            self.dce_stack.last().map(|f| (f.key_lo, f.ha, f.hd))
        } else {
            None
        };
        let dce_pool_start = self.dce_child_pool.len();
        if use_dce {
            let init_sum_mask = self.tt.lookup_dce_sum_mask(
                board.board_hash,
                board.board_hash2,
                is_or,
                cur_atk_bits,
                cur_def_bits,
            );
            for i in 0..initial_awake {
                let c = &self.child_arena[child_start + i];
                self.dce_child_pool
                    .push((c.board_hash, c.atk_bits, c.def_bits));
            }
            self.dce_stack.push(DceFrame {
                key_lo: board.board_hash,
                ha: cur_atk_bits,
                hd: cur_def_bits,
                is_or,
                sum_mask: init_sum_mask,
                best_idx: None,
                delta_minus_best: 0,
                loop_iters: 0,
                child_start: dce_pool_start,
                child_len: initial_awake,
            });
        }

        let out = self.search_inner_loop(
            board,
            is_or,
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
            use_dce,
            dce_parent,
        );

        if use_dce {
            self.dce_stack.pop();
            self.dce_child_pool.truncate(dce_pool_start);
        }
        self.child_arena.truncate(child_start);
        self.move_arena.truncate(move_start);

        out
    }

    #[allow(clippy::too_many_arguments)]
    fn search_inner_loop(
        &mut self,
        board: &mut Board,
        is_or: bool,
        thpn: u32,
        thdn: u32,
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
        use_dce: bool,
        dce_parent: Option<(u64, u32, u32)>,
    ) -> SearchNodeOut {
        let mut loop_hd = false;
        let mut loop_min_cyc = u16::MAX;
        let my_depth = (self.path.len().saturating_sub(1)).min(u16::MAX as usize - 1) as u16;
        let mut last_best_mv: Option<Move> = hint_mv;
        let mut child_len = self.child_arena.len() - child_start;

        loop {
            if self.aborted {
                return SearchNodeOut::unknown();
            }

            let frame_sum_mask = if use_dce {
                if let Some(f) = self.dce_stack.last_mut() {
                    f.loop_iters = f.loop_iters.saturating_add(1);
                    f.sum_mask
                } else {
                    u64::MAX
                }
            } else {
                u64::MAX
            };
            let deferred_remaining = total_moves - child_len;
            let children = &self.child_arena[child_start..child_start + child_len];
            let single_pass = !use_dce && (self.tid == 0 || reprove_avoid.is_some());

            let mut any_child_hd = false;
            let mut fused_best_i: Option<usize> = None;
            let mut fused_best_k = INF;
            let mut fused_m1 = INF;
            let mut fused_m1_idx = usize::MAX;
            let mut fused_m2 = INF;

            let (pn_n, dn_n, settled_idx) = if is_or {
                let mut pn_min = INF;
                let mut dn_sum = 0u32;
                let mut dn_max = 0u32;
                let mut winner = None;
                for (i, c) in children.iter().enumerate() {
                    if c.hd {
                        any_child_hd = true;
                    }
                    if c.pn < pn_min {
                        pn_min = c.pn;
                        if c.pn == 0 {
                            winner = Some(i);
                        }
                    }
                    if use_dce {
                        if i < 64 && ((frame_sum_mask >> i) & 1) != 0 {
                            dn_sum = sat_add(dn_sum, c.dn);
                        } else if c.dn > dn_max {
                            dn_max = c.dn;
                        }
                    } else {
                        dn_sum = sat_add(dn_sum, c.dn);
                    }
                    if single_pass {
                        let k = c.pn;
                        if k < fused_m1 {
                            fused_m2 = fused_m1;
                            fused_m1 = k;
                            fused_m1_idx = i;
                        } else if k < fused_m2 {
                            fused_m2 = k;
                        }
                        if c.pn != 0 && c.dn != 0 && !c.reprove_blocked && k < fused_best_k {
                            debug_assert!(!self.path.contains(&c.hash));
                            fused_best_k = k;
                            fused_best_i = Some(i);
                        }
                    }
                }
                (
                    pn_min,
                    if use_dce {
                        sat_add(dn_sum, dn_max)
                    } else {
                        dn_sum
                    },
                    winner,
                )
            } else {
                let defer_pen = if deferred_remaining > 0 {
                    (deferred_remaining as u32).div_ceil(8)
                } else {
                    0
                };
                let mut dn_min = INF;
                let mut pn_sum = defer_pen;
                let mut pn_max = 0u32;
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
                    if use_dce {
                        if i < 64 && ((frame_sum_mask >> i) & 1) != 0 {
                            pn_sum = sat_add(pn_sum, c.pn);
                        } else if c.pn > pn_max {
                            pn_max = c.pn;
                        }
                    } else {
                        pn_sum = sat_add(pn_sum, c.pn);
                    }
                    if single_pass {
                        let k = c.dn;
                        if k < fused_m1 {
                            fused_m2 = fused_m1;
                            fused_m1 = k;
                            fused_m1_idx = i;
                        } else if k < fused_m2 {
                            fused_m2 = k;
                        }
                        if c.pn != 0 && c.dn != 0 && !c.reprove_blocked && k < fused_best_k {
                            debug_assert!(!self.path.contains(&c.hash));
                            fused_best_k = k;
                            fused_best_i = Some(i);
                        }
                    }
                }
                if deferred_remaining > 0 && dn_min == INF {
                    dn_min = 1;
                }
                let final_pn = if use_dce {
                    sat_add(pn_sum, pn_max)
                } else {
                    pn_sum
                };
                (final_pn, dn_min, clear_refute.or(any_refute))
            };

            if pn_n == 0 {
                let (atk_need, def_cap, win_mv) = if is_or {
                    let wi = settled_idx.expect("OR pn==0 must have winning child");
                    let c = &children[wi];
                    let (c_atk, c_def) = c.bound_pair().unwrap_or((cur_atk, cur_def));
                    (
                        adjust_atk_hand_back_or(c.mv, c.captured, c_atk),
                        c_def,
                        Some(c.mv),
                    )
                } else {
                    debug_assert_eq!(child_len, total_moves);
                    let mut atk_need = [0u8; 7];
                    let mut def_cap = MAX_HAND;
                    for c in children.iter() {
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
                    (atk_need, def_cap, None)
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
                    amount,
                    win_mv,
                    self.use_dominance,
                );
                let lemma_store_ok = reprove_avoid.is_none()
                    && is_or
                    && board.king_sq(self.attacker_color).is_none()
                    && ((self.use_lemmas && amount >= 4)
                        || (self.lemmas_adaptive
                            && amount
                                >= if self.lemmas.stores >= 64
                                    && self.lemmas.hits * 16 < self.lemmas.stores
                                {
                                    128
                                } else {
                                    32
                                }));
                if lemma_store_ok {
                    if let Some(bmv) = win_mv {
                        if bmv.drop_kind != Some(PieceKind::Pawn)
                            && self.lemmas.lookup_fp(board, self.attacker_color).is_none()
                        {
                            let mut budget = if self.lemmas_adaptive { 32 } else { 48 };
                            let mut visited = Vec::with_capacity(budget);
                            let fp = self.extract_footprint_from_tt(
                                board,
                                true,
                                &mut budget,
                                &mut visited,
                            );
                            if fp.valid && (!self.lemmas_adaptive || fp.mask.count_ones() <= 24) {
                                self.lemmas.store(board, self.attacker_color, fp, bmv);
                            }
                        }
                    }
                }
                return SearchNodeOut::proven((atk_need, def_cap));
            }

            if dn_n == 0 {
                if is_or {
                    let all_clear = children.iter().all(|c| !c.hd && c.has_bound);
                    if all_clear {
                        let mut def_need = [0u8; 7];
                        let mut atk_cap = MAX_HAND;
                        for c in children.iter() {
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
                        let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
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
                            );
                        }
                        return SearchNodeOut::disproven((atk_cap, def_need));
                    }
                    let min_c_cyc = children
                        .iter()
                        .filter(|c| c.hd)
                        .map(|c| c.min_cyc_depth)
                        .min()
                        .unwrap_or(loop_min_cyc);
                    if self.cycle_resolve
                        && reprove_avoid.is_none()
                        && min_c_cyc >= my_depth
                        && min_c_cyc < u16::MAX
                    {
                        let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                        self.tt.store(
                            board.board_hash,
                            board.board_hash2,
                            true,
                            cur_atk_bits,
                            cur_def_bits,
                            INF,
                            0,
                            amount,
                            None,
                            false,
                        );
                        return SearchNodeOut::disproven((cur_atk, cur_def));
                    }
                    return SearchNodeOut::hd_disproven(min_c_cyc);
                } else {
                    let ri = settled_idx.expect("AND dn==0 must have refuting child");
                    let c = &children[ri];
                    if !c.hd {
                        if let Some((c_cap, c_need)) = c.bound_pair() {
                            let def_need = adjust_def_hand_back_and(c.mv, c.captured, c_need);
                            let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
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
                                    Some(c.mv),
                                    self.use_dominance,
                                );
                            }
                            return SearchNodeOut::disproven((c_cap, def_need));
                        }
                    }
                    if self.cycle_resolve
                        && reprove_avoid.is_none()
                        && c.min_cyc_depth >= my_depth
                        && c.min_cyc_depth < u16::MAX
                    {
                        let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                        self.tt.store(
                            board.board_hash,
                            board.board_hash2,
                            false,
                            cur_atk_bits,
                            cur_def_bits,
                            INF,
                            0,
                            amount,
                            Some(c.mv),
                            false,
                        );
                        return SearchNodeOut::disproven((cur_atk, cur_def));
                    }
                    return SearchNodeOut::hd_disproven(c.min_cyc_depth);
                }
            }

            if pn_n >= thpn || dn_n >= thdn {
                let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    is_or,
                    cur_atk_bits,
                    cur_def_bits,
                    pn_n.min(EST_CLAMP),
                    dn_n.min(EST_CLAMP),
                    amount,
                    last_best_mv,
                    self.use_dominance,
                );
                if use_dce && (!self.dce_adaptive || (pn_n >= 8 && dn_n >= 8)) {
                    self.tt.store_dce_meta(
                        board.board_hash,
                        board.board_hash2,
                        is_or,
                        cur_atk_bits,
                        cur_def_bits,
                        dce_parent,
                        frame_sum_mask,
                    );
                }
                let out_min_cyc = if loop_hd || any_child_hd {
                    children
                        .iter()
                        .filter(|c| c.hd)
                        .map(|c| c.min_cyc_depth)
                        .min()
                        .unwrap_or(u16::MAX)
                        .min(loop_min_cyc)
                } else {
                    u16::MAX
                };
                return SearchNodeOut {
                    pn: pn_n,
                    dn: dn_n,
                    hd: loop_hd || any_child_hd,
                    min_cyc_depth: out_min_cyc,
                    proof_hand: None,
                    disproof_hand: None,
                };
            }

            let mut best_i: Option<usize> = if single_pass {
                fused_best_i
            } else if self.tid == 0 || reprove_avoid.is_some() {
                let mut found = None;
                let mut best_key = (INF, true);
                for (i, c) in children.iter().enumerate() {
                    if c.pn == 0 || c.dn == 0 || c.reprove_blocked {
                        continue;
                    }
                    debug_assert!(!self.path.contains(&c.hash));
                    let k = if is_or { c.pn } else { c.dn };
                    let not_hint = if use_dce {
                        Some(c.mv) != hint_mv
                    } else {
                        false
                    };
                    let cand = (k, not_hint);
                    if cand < best_key {
                        best_key = cand;
                        found = Some(i);
                    }
                }
                found
            } else {
                let thphi = if is_or { thpn } else { thdn };
                let mut min_k = INF;
                for c in children.iter() {
                    if c.pn == 0 || c.dn == 0 || c.reprove_blocked {
                        continue;
                    }
                    debug_assert!(!self.path.contains(&c.hash));
                    let k = if is_or { c.pn } else { c.dn };
                    if k < min_k {
                        min_k = k;
                    }
                }
                let mut found = None;
                if min_k < INF {
                    self.rng = self
                        .rng
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    let allow_band = if (self.rng >> 62) == 0 {
                        min_k.saturating_add(2).min(thphi.saturating_sub(1))
                    } else {
                        min_k
                    };
                    let mut best_score = (INF, u64::MAX);
                    for (i, c) in children.iter().enumerate() {
                        if c.pn == 0 || c.dn == 0 || c.reprove_blocked {
                            continue;
                        }
                        let k = if is_or { c.pn } else { c.dn };
                        if k > allow_band && k > min_k {
                            continue;
                        }
                        let h = self.rng ^ (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                        let eff_k = if k <= allow_band { min_k } else { k };
                        let score = (eff_k, h);
                        if score < best_score {
                            best_score = score;
                            found = Some(i);
                        }
                    }
                }
                found
            };
            let _ = &mut best_i;

            if best_i.is_none() {
                if !is_or && deferred_remaining > 0 {
                    let next_mv = self.move_arena[move_start + child_len];
                    let child = self.init_child(
                        board,
                        next_mv,
                        !is_or,
                        cur_atk_bits,
                        cur_def_bits,
                        reprove_avoid,
                    );
                    if use_dce {
                        self.dce_child_pool.push((
                            child.board_hash,
                            child.atk_bits,
                            child.def_bits,
                        ));
                        if let Some(f) = self.dce_stack.last_mut() {
                            f.child_len += 1;
                        }
                    }
                    self.child_arena.push(child);
                    child_len += 1;
                    continue;
                }
                let out_min_cyc = children
                    .iter()
                    .filter(|c| c.hd)
                    .map(|c| c.min_cyc_depth)
                    .min()
                    .unwrap_or(u16::MAX)
                    .min(loop_min_cyc);
                return SearchNodeOut {
                    pn: pn_n,
                    dn: dn_n,
                    hd: true,
                    min_cyc_depth: out_min_cyc,
                    proof_hand: None,
                    disproof_hand: None,
                };
            }
            let best_i = best_i.unwrap();

            let mut second_val = INF;
            let mut sum_except_best = if !is_or && deferred_remaining > 0 {
                (deferred_remaining as u32).div_ceil(8)
            } else {
                0
            };
            let mut max_except_best = 0u32;
            if single_pass {
                second_val = if best_i == fused_m1_idx {
                    fused_m2
                } else {
                    fused_m1
                };
            } else {
                for (j, c) in children.iter().enumerate() {
                    if j == best_i {
                        continue;
                    }
                    let k = if is_or { c.pn } else { c.dn };
                    if k < second_val {
                        second_val = k;
                    }
                    if use_dce {
                        let cd = if is_or { c.dn } else { c.pn };
                        if j < 64 && ((frame_sum_mask >> j) & 1) != 0 {
                            sum_except_best = sat_add(sum_except_best, cd);
                        } else if cd > max_except_best {
                            max_except_best = cd;
                        }
                    }
                }
            }

            let (bpn, bdn) = (children[best_i].pn, children[best_i].dn);
            let eff_second = if self.tid > 0 {
                second_val.max(if is_or { bpn } else { bdn })
            } else {
                second_val
            };
            let (thpn_c, thdn_c) = if use_dce {
                let best_in_sum = best_i < 64 && ((frame_sum_mask >> best_i) & 1) != 0;
                if is_or {
                    let c_thdn = if thdn >= INF {
                        INF
                    } else if best_in_sum {
                        thdn.saturating_sub(sat_add(sum_except_best, max_except_best))
                    } else {
                        thdn.saturating_sub(sum_except_best)
                    };
                    (thpn.min(sat_add(eff_second, 1)), c_thdn)
                } else {
                    let c_thpn = if thpn >= INF {
                        INF
                    } else if best_in_sum {
                        thpn.saturating_sub(sat_add(sum_except_best, max_except_best))
                    } else {
                        thpn.saturating_sub(sum_except_best)
                    };
                    (c_thpn, thdn.min(sat_add(eff_second, 1)))
                }
            } else if is_or {
                (
                    thpn.min(sat_add(eff_second, 1)),
                    sat_add(thdn.saturating_sub(dn_n), bdn),
                )
            } else {
                (
                    sat_add(thpn.saturating_sub(pn_n), bpn),
                    thdn.min(sat_add(eff_second, 1)),
                )
            };

            if bpn >= thpn_c || bdn >= thdn_c {
                if !is_or && deferred_remaining > 0 {
                    let next_mv = self.move_arena[move_start + child_len];
                    let child = self.init_child(
                        board,
                        next_mv,
                        !is_or,
                        cur_atk_bits,
                        cur_def_bits,
                        reprove_avoid,
                    );
                    if use_dce {
                        self.dce_child_pool.push((
                            child.board_hash,
                            child.atk_bits,
                            child.def_bits,
                        ));
                        if let Some(f) = self.dce_stack.last_mut() {
                            f.child_len += 1;
                        }
                    }
                    self.child_arena.push(child);
                    child_len += 1;
                    continue;
                }
                let out_min_cyc = if loop_hd || any_child_hd {
                    children
                        .iter()
                        .filter(|c| c.hd)
                        .map(|c| c.min_cyc_depth)
                        .min()
                        .unwrap_or(u16::MAX)
                        .min(loop_min_cyc)
                } else {
                    u16::MAX
                };
                return SearchNodeOut {
                    pn: pn_n,
                    dn: dn_n,
                    hd: loop_hd || any_child_hd,
                    min_cyc_depth: out_min_cyc,
                    proof_hand: None,
                    disproof_hand: None,
                };
            }

            if use_dce {
                let delta_n = if is_or { dn_n } else { pn_n };
                let bdelta = if is_or { bdn } else { bpn };
                let frame_iters = if let Some(f) = self.dce_stack.last_mut() {
                    f.best_idx = Some(best_i);
                    f.delta_minus_best = delta_n.saturating_sub(bdelta);
                    f.loop_iters
                } else {
                    0
                };
                if !self.dce_adaptive
                    || (pn_n >= 8 && dn_n >= 8 && (frame_iters >= 2 || (self.visits & 3) == 0))
                {
                    let c = &children[best_i];
                    let (c_lo, c_ha, c_hd) = (c.board_hash, c.atk_bits, c.def_bits);
                    self.eliminate_double_count(
                        (c_lo, c_ha, c_hd),
                        (board.board_hash, cur_atk_bits, cur_def_bits, is_or),
                    );
                }
            }

            let mv = self.child_arena[child_start + best_i].mv;
            last_best_mv = Some(mv);
            let prev = (bpn, bdn);
            let undo = board.make_move(mv);
            let cres = self.search_node(board, !is_or, thpn_c, thdn_c, reprove_avoid);
            board.unmake_move(mv, undo);

            if self.aborted {
                return SearchNodeOut::unknown();
            }

            let c_slot = &mut self.child_arena[child_start + best_i];
            c_slot.pn = cres.pn;
            c_slot.dn = cres.dn;
            c_slot.hd = cres.hd;
            c_slot.min_cyc_depth = cres.min_cyc_depth;
            if cres.pn == 0 {
                if let Some((a, d)) = cres.proof_hand {
                    c_slot.has_bound = true;
                    c_slot.bound_atk = pack_hand(&a);
                    c_slot.bound_def = pack_hand(&d);
                } else {
                    c_slot.has_bound = false;
                }
            } else if cres.dn == 0 {
                if let Some((a, d)) = cres.disproof_hand {
                    c_slot.has_bound = true;
                    c_slot.bound_atk = pack_hand(&a);
                    c_slot.bound_def = pack_hand(&d);
                } else {
                    c_slot.has_bound = false;
                }
            } else {
                c_slot.has_bound = false;
            }
            if cres.pn == prev.0 && cres.dn == prev.1 {
                c_slot.reprove_blocked = true;
                loop_hd = true;
                loop_min_cyc = loop_min_cyc.min(cres.min_cyc_depth);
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
                    let (bh1, bh2, ab, db) =
                        (sib.board_hash, sib.board_hash2, sib.atk_bits, sib.def_bits);
                    if let LookupHit::Proven {
                        proof_hand,
                        via_dom,
                        ..
                    } = self.tt.lookup_keys(bh1, bh2, ab, db, true, true)
                    {
                        if via_dom {
                            self.dom_proof_hits += 1;
                        }
                        let sib_mut = &mut self.child_arena[child_start + j];
                        sib_mut.pn = 0;
                        sib_mut.dn = INF;
                        sib_mut.min_cyc_depth = u16::MAX;
                        sib_mut.hd = false;
                        sib_mut.has_bound = true;
                        sib_mut.bound_atk = pack_hand(&proof_hand.0);
                        sib_mut.bound_def = pack_hand(&proof_hand.1);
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
                    let (bh1, bh2, ab, db) =
                        (sib.board_hash, sib.board_hash2, sib.atk_bits, sib.def_bits);
                    if let LookupHit::Disproven {
                        atk_cap,
                        def_need,
                        via_dom,
                    } = self.tt.lookup_keys(bh1, bh2, ab, db, false, true)
                    {
                        if via_dom {
                            self.dom_disproof_hits += 1;
                        }
                        let sib_mut = &mut self.child_arena[child_start + j];
                        sib_mut.pn = INF;
                        sib_mut.dn = 0;
                        sib_mut.min_cyc_depth = u16::MAX;
                        sib_mut.hd = false;
                        sib_mut.has_bound = true;
                        sib_mut.bound_atk = pack_hand(&atk_cap);
                        sib_mut.bound_def = pack_hand(&def_need);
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

        let mut mated_cands = Vec::new();
        let mut tt_proven_cands = Vec::new();
        for mv in checks {
            let undo = board.make_move(mv);
            let mated = is_mated(board);
            let proven = !mated
                && matches!(
                    self.tt
                        .lookup(board, self.attacker_color, false, self.use_dominance),
                    LookupHit::Proven { .. }
                );
            board.unmake_move(mv, undo);
            if mated {
                mated_cands.push(mv);
            } else if proven {
                tt_proven_cands.push(mv);
            }
        }

        // Immediate 1-ply mate checks first, then TT hint, then remaining proven checks.
        let mut out = Vec::with_capacity(1 + mated_cands.len() + tt_proven_cands.len());
        out.extend_from_slice(&mated_cands);
        if let Some(hmv) = hint_mv {
            if tt_proven_cands.contains(&hmv) && !out.contains(&hmv) {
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

    fn extract_rec(
        &mut self,
        board: &mut Board,
        is_or: bool,
        dag: &mut ProofDag,
        memo: &mut HashMap<ExactBoardKey, ProofId>,
        on_stack: &mut HashSet<ExactBoardKey>,
        ctl: &mut Control,
    ) -> Result<Option<ProofId>, StopReason> {
        ctl.step()?;
        let key = ExactBoardKey::from_board(board);
        if let Some(&pid) = memo.get(&key) {
            return Ok(Some(pid));
        }
        if !on_stack.insert(key) {
            return Ok(None);
        }

        let out = if !is_or {
            if is_mated(board) {
                Ok(Some(ProofDag::MATED_ID))
            } else {
                let (mut evs, inter) = evasion_moves(board);
                evs.extend(inter);
                if evs.is_empty() {
                    Ok(Some(ProofDag::MATED_ID))
                } else {
                    let mut replies = Vec::with_capacity(evs.len());
                    let mut all_ok = true;
                    for mv in evs {
                        let undo = board.make_move(mv);
                        let sub = self.extract_rec(board, true, dag, memo, on_stack, ctl);
                        board.unmake_move(mv, undo);
                        match sub? {
                            Some(cid) => replies.push((mv, cid)),
                            None => {
                                all_ok = false;
                                break;
                            }
                        }
                    }
                    if all_ok {
                        Ok(Some(dag.add_defend(replies)))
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
                let sub = self.extract_rec(board, false, dag, memo, on_stack, ctl);
                board.unmake_move(mv, undo);
                if let Some(cid) = sub? {
                    found = Some(dag.add_attack(mv, cid));
                    break;
                }
            }
            if found.is_none() {
                let saved_budget = self.visit_budget;
                let saved_stop = self.stop;
                let saved_deadline = self.deadline;
                let saved_aborted = self.aborted;
                let saved_visits = self.visits;
                let saved_last_flushed = self.last_flushed_visits;
                let saved_ctrl = self.shared_ctrl;
                let saved_path = std::mem::take(&mut self.path);
                let saved_path_counts = std::mem::replace(&mut self.path_counts, [0u16; 256]);

                let rem_budget = ctl.remaining_budget().unwrap_or(2_000_000).min(2_000_000);
                self.visit_budget = rem_budget;
                self.visits = 0;
                self.last_flushed_visits = 0;
                self.shared_ctrl = None;
                self.aborted = false;
                let res = self.search_node(board, true, INF, INF, Some(on_stack));
                let reprove_aborted = self.aborted;

                self.path = saved_path;
                self.path_counts = saved_path_counts;
                self.visit_budget = saved_budget;
                self.stop = saved_stop;
                self.deadline = saved_deadline;
                self.aborted = saved_aborted;
                self.visits = saved_visits;
                self.last_flushed_visits = saved_last_flushed;
                self.shared_ctrl = saved_ctrl;

                if reprove_aborted {
                    if let Err(r) = ctl.check_now() {
                        on_stack.remove(&key);
                        return Err(r);
                    }
                }
                if res.pn == 0 {
                    for mv in self.ordered_or_proof_candidates(board) {
                        let undo = board.make_move(mv);
                        let sub = self.extract_rec(board, false, dag, memo, on_stack, ctl);
                        board.unmake_move(mv, undo);
                        if let Some(cid) = sub? {
                            found = Some(dag.add_attack(mv, cid));
                            break;
                        }
                    }
                }
            }
            Ok(found)
        };

        on_stack.remove(&key);
        if let Ok(Some(pid)) = out {
            memo.insert(key, pid);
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
}
