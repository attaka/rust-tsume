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
    can_drop_check_of_kind, can_drop_interposition_of_kind, checking_moves, evasion_moves,
    is_mated, piece_attacks_square,
};
use crate::piece::{Color, HandKind, Piece, PieceKind};
use crate::proof::{ExactBoardKey, ProofDag, ProofId};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const EST_CLAMP: u32 = 1_000_000;
const MAX_HAND: [u8; 7] = [18, 4, 4, 4, 4, 2, 2];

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

/// Pack a `Move` into `u16` (`0` means `None`).
/// Bits `0..7`: `to` (0..81), `7..14`: `from` (0..81) or `81 + drop_hk`,
/// `14`: promote, `15`: valid (`1`).
#[inline]
fn pack_move(mv: Option<Move>) -> u16 {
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
fn unpack_move(raw: u16) -> Option<Move> {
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
const META_MV_SHIFT: u32 = 16;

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

/// Default associativity (ways per cluster). The L1/L2 measurements
/// were all taken at 8 ways; Issue #26 makes the way count a runtime
/// parameter (env `RT_TT_WAYS`, power of two, default 8) so capacity
/// and associativity can be factorized at a fixed total entry count.
/// At 8 ways the table geometry is identical to the historical
/// fixed-8 layout.
const DEFAULT_WAYS: usize = 8;

fn ways_from_env() -> usize {
    std::env::var("RT_TT_WAYS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|w| w.is_power_of_two() && (1..=64).contains(w))
        .unwrap_or(DEFAULT_WAYS)
}

pub struct TtTable {
    /// Flat entry storage: cluster `i` occupies
    /// `entries[i * ways .. (i + 1) * ways]`.
    entries: Vec<TtEntry>,
    num_clusters: usize,
    ways: usize,
    mask: usize,
    generation: u8,
    stored_entries: usize,
    /// L1 bottleneck measurement (research/l1-measurement). Lookup-side
    /// counters use `Cell` because lookups take `&self`. Measurement
    /// only; no search behaviour depends on these values.
    l1: bool,
    l1_lookups: std::cell::Cell<u64>,
    l1_hits: std::cell::Cell<u64>,
    l1_misses: std::cell::Cell<u64>,
    l1_miss_after_eviction: std::cell::Cell<u64>,
    l1_stores: u64,
    l1_store_new: u64,
    l1_store_replace_same_key: u64,
    l1_evictions: u64,
    /// Keys (lo, hi, is_or) evicted at least once; used to detect
    /// lookups that miss because their entry was evicted.
    l1_evicted: std::collections::HashSet<(u64, u64, bool)>,
    /// L2 re-derivation measurement (Issue #19), gated by `l1`.
    /// Set by every `lookup_keys` call: true iff that lookup missed
    /// on a previously evicted key. The solver reads it immediately
    /// after a node's own entry lookup and attributes the node's
    /// subtree visits to re-derivation (see TtSolver::search_node).
    /// (An earlier design closed episodes at the next store of the
    /// key; it was abandoned because lookups also happen outside
    /// node entry, so store-based closing misattributes visits —
    /// recorded in the L2 report as a failed measurement design.)
    l2_last_miss_evicted: std::cell::Cell<bool>,
    /// Victim-selection policy variant for A/B measurement
    /// (Issue #19): 0 = current (decided | generation | amount),
    /// 1 = no decided protection, 2 = no generation preference,
    /// 3 = amount only. Set from RT_TT_POLICY at construction;
    /// never affects verdicts, only which entry is evicted.
    l2_policy: u8,
}

impl TtTable {
    pub fn with_mb(mb: usize) -> Self {
        // Total entry count is the largest power of two that fits the
        // byte budget (entry = 40 B), with a floor of 8192 entries.
        // At the default 8 ways this reproduces the historical
        // geometry exactly (e.g. 64 MiB -> 131072 clusters x 8 =
        // 1,048,576 entries); other way counts keep the total entry
        // count (and hence the byte footprint) fixed and trade it
        // against the cluster count.
        let ways = ways_from_env();
        let target_bytes = mb.max(1).saturating_mul(1024 * 1024);
        let max_entries = (target_bytes / std::mem::size_of::<TtEntry>()).max(8192);
        let mut total_entries = 8192usize;
        while total_entries.saturating_mul(2) <= max_entries {
            total_entries *= 2;
        }
        let num_clusters = (total_entries / ways).max(1);
        Self::with_shape(num_clusters, ways)
    }

    pub fn with_clusters_for_test(clusters_pow2: usize) -> Self {
        let n = clusters_pow2.next_power_of_two().max(1);
        Self::with_shape(n, DEFAULT_WAYS)
    }

    fn with_shape(num_clusters: usize, ways: usize) -> Self {
        Self {
            entries: vec![TtEntry::default(); num_clusters * ways],
            num_clusters,
            ways,
            mask: num_clusters - 1,
            generation: 0,
            stored_entries: 0,
            l1: false,
            l1_lookups: std::cell::Cell::new(0),
            l1_hits: std::cell::Cell::new(0),
            l1_misses: std::cell::Cell::new(0),
            l1_miss_after_eviction: std::cell::Cell::new(0),
            l1_stores: 0,
            l1_store_new: 0,
            l1_store_replace_same_key: 0,
            l1_evictions: 0,
            l1_evicted: std::collections::HashSet::new(),
            l2_last_miss_evicted: std::cell::Cell::new(false),
            l2_policy: std::env::var("RT_TT_POLICY")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        }
    }

    /// Reset the L1/L2 measurement counters. With `keep_evicted`
    /// (retention boundary modes, Issue #26) the evicted-key set is
    /// preserved across solves: a key evicted in an earlier solve of
    /// the same session still counts as "missed after eviction" when
    /// it is looked up again, which is the semantics the retention
    /// measurement wants. In clear mode the set is reset together
    /// with the table.
    fn l1_reset(&mut self, keep_evicted: bool) {
        self.l1_lookups.set(0);
        self.l1_hits.set(0);
        self.l1_misses.set(0);
        self.l1_miss_after_eviction.set(0);
        self.l1_stores = 0;
        self.l1_store_new = 0;
        self.l1_store_replace_same_key = 0;
        self.l1_evictions = 0;
        if !keep_evicted {
            self.l1_evicted.clear();
        }
        self.l2_last_miss_evicted.set(false);
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for e in self.entries.iter_mut() {
            *e = TtEntry::default();
        }
        self.stored_entries = 0;
    }

    /// Issue #26 retention boundary: start a new generation without
    /// discarding any entry. Generation becomes a pure victim-policy
    /// signal (and resets `amount` accumulation on same-key stores),
    /// which is exactly what the multi-solve re-evaluation measures.
    pub fn advance_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Issue #26 retention boundary: keep only decided entries
    /// (pn == 0 or dn == 0), invalidate all undecided ones, and
    /// start a new generation.
    pub fn retain_decided_only(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        let mut kept = 0usize;
        for e in self.entries.iter_mut() {
            if e.valid() && (e.pn == 0 || e.dn == 0) {
                kept += 1;
            } else {
                *e = TtEntry::default();
            }
        }
        self.stored_entries = kept;
    }

    pub fn stored_entries(&self) -> usize {
        self.stored_entries
    }

    pub fn capacity_entries(&self) -> usize {
        self.entries.len()
    }

    /// Issue #26 geometry reporting: (ways, clusters, entry bytes).
    pub fn geometry(&self) -> (usize, usize, usize) {
        (self.ways, self.num_clusters, std::mem::size_of::<TtEntry>())
    }



    #[inline]
    fn cluster_idx(&self, key_lo: u64) -> usize {
        (key_lo as usize) & self.mask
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
        let hit = self.lookup_keys_impl(key_lo, key_hi, cur_atk, cur_def, is_or, use_dominance);
        if self.l1 {
            self.l1_lookups.set(self.l1_lookups.get() + 1);
            let miss_evicted = matches!(hit, LookupHit::Miss)
                && self.l1_evicted.contains(&(key_lo, key_hi, is_or));
            self.l2_last_miss_evicted.set(miss_evicted);
            if matches!(hit, LookupHit::Miss) {
                self.l1_misses.set(self.l1_misses.get() + 1);
                if miss_evicted {
                    self.l1_miss_after_eviction
                        .set(self.l1_miss_after_eviction.get() + 1);
                }
            } else {
                self.l1_hits.set(self.l1_hits.get() + 1);
            }
        }
        hit
    }

    fn lookup_keys_impl(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        let ways = self.ways;
        let cidx = self.cluster_idx(key_lo);
        let cluster = &self.entries[cidx * ways..(cidx + 1) * ways];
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
    ) {
        let gen = self.generation;
        let idx = self.cluster_idx(key_lo);
        let ways = self.ways;
        let cluster = &mut self.entries[idx * ways..(idx + 1) * ways];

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
                    if e.pn == 0 && pn == 0 && e.best_mv().is_some() {
                        e.amount = e.amount.max(amount);
                        return;
                    }
                    let kept_mv = best_mv.or_else(|| e.best_mv());
                    e.pn = pn;
                    e.dn = dn;
                    e.amount = if e.generation() == gen {
                        e.amount.max(amount)
                    } else {
                        amount
                    };
                    e.meta = TtEntry::pack_meta(is_or, gen, kept_mv);
                    return;
                }
                if use_dominance {
                    if pn == 0 && e.pn == 0 {
                        if hand_geq(hand_atk, e.hand_atk) && hand_geq(e.hand_def, hand_def) {
                            return;
                        }
                        if hand_geq(e.hand_atk, hand_atk) && hand_geq(hand_def, e.hand_def) {
                            let kept_mv = best_mv.or_else(|| e.best_mv());
                            *e = TtEntry {
                                key_lo,
                                key_hi,
                                hand_atk,
                                hand_def,
                                pn: 0,
                                dn: INF,
                                amount: e.amount.max(amount),
                                meta: TtEntry::pack_meta(is_or, gen, kept_mv),
                            };
                            return;
                        }
                    }
                    if dn == 0 && e.dn == 0 {
                        if hand_geq(e.hand_atk, hand_atk) && hand_geq(hand_def, e.hand_def) {
                            return;
                        }
                        if hand_geq(hand_atk, e.hand_atk) && hand_geq(e.hand_def, hand_def) {
                            *e = TtEntry {
                                key_lo,
                                key_hi,
                                hand_atk,
                                hand_def,
                                pn: INF,
                                dn: 0,
                                amount: e.amount.max(amount),
                                meta: TtEntry::pack_meta(is_or, gen, best_mv),
                            };
                            return;
                        }
                    }
                }
            }
            let is_term = u64::from(e.pn == 0 || e.dn == 0);
            let same_gen = u64::from(e.generation() == gen);
            // L2 A/B victim policies (Issue #19); policy 0 is the
            // production rule and the default.
            let prio = match self.l2_policy {
                1 => (same_gen << 39) | u64::from(e.amount),
                2 => (is_term << 40) | u64::from(e.amount),
                3 => u64::from(e.amount),
                _ => (is_term << 40) | (same_gen << 39) | u64::from(e.amount),
            };
            if prio < worst_prio {
                worst_prio = prio;
                worst_slot = i;
            }
        }

        if self.l1 {
            self.l1_stores += 1;
        }
        let target = if let Some(slot) = empty_slot {
            self.stored_entries += 1;
            if self.l1 {
                self.l1_store_new += 1;
            }
            slot
        } else {
            if self.l1 {
                let old = cluster[worst_slot];
                if old.valid() {
                    if old.key_lo == key_lo && old.key_hi == key_hi && old.is_or() == is_or {
                        self.l1_store_replace_same_key += 1;
                    } else {
                        self.l1_evictions += 1;
                        if self.l1_evicted.len() < 4_000_000 {
                            self.l1_evicted
                                .insert((old.key_lo, old.key_hi, old.is_or()));
                        }
                    }
                }
            }
            worst_slot
        };
        cluster[target] = TtEntry {
            key_lo,
            key_hi,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount,
            meta: TtEntry::pack_meta(is_or, gen, best_mv),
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
fn adjust_atk_hand_back_or(mv: Move, captured: Option<Piece>, child_atk: [u8; 7]) -> [u8; 7] {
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
fn adjust_def_hand_back_and(mv: Move, captured: Option<Piece>, child_def: [u8; 7]) -> [u8; 7] {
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
fn proof_def_cap_at_mated(board: &Board, cur_def: &[u8; 7]) -> [u8; 7] {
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
fn static_eval_and_post(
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
fn static_eval_or_post(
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
    reprove_blocked: bool,
}

type SearchNodeOut = (
    u32,
    u32,
    bool,
    Option<([u8; 7], [u8; 7])>,
    Option<([u8; 7], [u8; 7])>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtVerdict {
    Mate,
    NoMate,
    Unknown,
}

/// Issue #26: what happens to the transposition table at a solve
/// boundary in a multi-solve session. `Clear` is the historical
/// behaviour of `TtSolver::solve` (wipe everything, new generation).
/// The retention modes exist for measurement: they quantify what
/// cross-solve retention (and the generation victim signal, which
/// only becomes meaningful once entries survive a boundary) is
/// worth. Production code paths use `Clear` only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtBoundary {
    Clear,
    /// Keep all entries; only advance the generation counter.
    RetainGen,
    /// Keep all entries and the current generation.
    RetainNoGen,
    /// Keep decided entries (pn == 0 or dn == 0) only; advance the
    /// generation counter.
    RetainDecided,
}

#[derive(Debug, Clone)]
pub struct TtSearchStats {
    pub verdict: TtVerdict,
    pub visits: u64,
    /// Stored entries at the end of the solve.
    pub tt_entries: usize,
    /// Stored entries immediately after the boundary operation at
    /// the start of the solve (Issue #26; 0 under `TtBoundary::Clear`).
    pub tt_entries_start: usize,
    pub max_depth: usize,
    pub dom_proof_hits: u64,
    pub dom_disproof_hits: u64,
    pub proof_ms: u128,
    pub proof_us: u64,
    /// L1 counters (research/l1-measurement); zero unless enabled.
    pub tt_lookups: u64,
    pub tt_hits: u64,
    pub tt_misses: u64,
    pub tt_miss_after_eviction: u64,
    pub tt_stores: u64,
    pub tt_store_new: u64,
    pub tt_store_replace_same_key: u64,
    pub tt_evictions: u64,
    /// L2 re-derivation accounting (Issue #19); zero unless enabled.
    /// `episodes`/`visits`/`max`/histogram count OUTERMOST
    /// re-derivation subtrees (disjoint; visits <= total visits).
    pub tt_rederive_episodes: u64,
    pub tt_rederive_visits: u64,
    pub tt_rederive_max: u64,
    pub tt_rederive_b0: u64,
    pub tt_rederive_b10: u64,
    pub tt_rederive_b100: u64,
    pub tt_rederive_b1000: u64,
    pub tt_rederive_bbig: u64,
    /// All flagged frames (nesting included) and their gross
    /// visit sum (may exceed total visits due to nesting).
    pub tt_rederive_episodes_all: u64,
    pub tt_rederive_visits_gross: u64,
    /// Victim policy variant in effect for this solve.
    pub tt_policy: u8,
}

pub struct TtSolver {
    tt: TtTable,
    attacker_color: Color,
    use_dominance: bool,
    delayed_interpositions: bool,
    visit_budget: u64,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    visits: u64,
    max_depth: usize,
    dom_proof_hits: u64,
    dom_disproof_hits: u64,
    aborted: bool,
    path: Vec<u64>,
    /// L2 re-derivation accounting (Issue #19): one flag per active
    /// `search_node` frame, set by `search_inner` when the node's
    /// own entry lookup missed on a previously evicted key. The
    /// subtree visits of flagged frames are re-derivation cost;
    /// outermost flagged frames are disjoint, so their visit sum
    /// never exceeds total visits.
    l2_flag_stack: Vec<bool>,
    l2_flag_depth: usize,
    l2_ep_all: u64,
    l2_ep_outer: u64,
    l2_rd_visits_gross: u64,
    l2_rd_visits_outer: u64,
    l2_rd_max_outer: u64,
    /// Outermost-episode cost histogram: ==1, 2..=10, 11..=100,
    /// 101..=1000, >1000 (costs are subtree node entries, >= 1).
    l2_b0: u64,
    l2_b10: u64,
    l2_b100: u64,
    l2_b1000: u64,
    l2_bbig: u64,
}

impl TtSolver {
    pub fn new(tt_mb: usize) -> Self {
        Self {
            tt: TtTable::with_mb(tt_mb),
            attacker_color: Color::Black,
            use_dominance: true,
            delayed_interpositions: true,
            visit_budget: 100_000_000,
            stop: None,
            deadline: None,
            visits: 0,
            max_depth: 0,
            dom_proof_hits: 0,
            dom_disproof_hits: 0,
            aborted: false,
            path: Vec::with_capacity(256),
            l2_flag_stack: Vec::new(),
            l2_flag_depth: 0,
            l2_ep_all: 0,
            l2_ep_outer: 0,
            l2_rd_visits_gross: 0,
            l2_rd_visits_outer: 0,
            l2_rd_max_outer: 0,
            l2_b0: 0,
            l2_b10: 0,
            l2_b100: 0,
            l2_b1000: 0,
            l2_bbig: 0,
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

    pub fn set_l1(&mut self, on: bool) {
        self.tt.l1 = on;
    }

    /// Issue #26: TT geometry (ways, clusters, entry bytes,
    /// capacity entries) for measurement reporting.
    pub fn tt_geometry(&self) -> (usize, usize, usize, usize) {
        let (ways, clusters, entry_bytes) = self.tt.geometry();
        (ways, clusters, entry_bytes, self.tt.capacity_entries())
    }

    pub fn solve(&mut self, board: &Board) -> TtSearchStats {
        self.solve_with_boundary(board, TtBoundary::Clear)
    }

    /// Issue #26 multi-solve measurement entry point. Identical to
    /// `solve` except for the table boundary operation; `solve`
    /// itself is unchanged (`TtBoundary::Clear`).
    pub fn solve_with_boundary(&mut self, board: &Board, boundary: TtBoundary) -> TtSearchStats {
        match boundary {
            TtBoundary::Clear => self.tt.clear(),
            TtBoundary::RetainGen => self.tt.advance_generation(),
            TtBoundary::RetainNoGen => {}
            TtBoundary::RetainDecided => self.tt.retain_decided_only(),
        }
        let entries_start = self.tt.stored_entries();
        if self.tt.l1 {
            self.tt.l1_reset(boundary != TtBoundary::Clear);
        }
        self.attacker_color = board.turn;
        self.visits = 0;
        self.max_depth = 0;
        self.dom_proof_hits = 0;
        self.dom_disproof_hits = 0;
        self.aborted = false;
        self.path.clear();
        self.l2_flag_stack.clear();
        self.l2_flag_depth = 0;
        self.l2_ep_all = 0;
        self.l2_ep_outer = 0;
        self.l2_rd_visits_gross = 0;
        self.l2_rd_visits_outer = 0;
        self.l2_rd_max_outer = 0;
        self.l2_b0 = 0;
        self.l2_b10 = 0;
        self.l2_b100 = 0;
        self.l2_b1000 = 0;
        self.l2_bbig = 0;

        let mut work = board.clone();
        let t0 = Instant::now();
        let (pn, dn, hd, _, _) = self.search_node(&mut work, true, INF, INF, None);
        let elapsed = t0.elapsed();

        let verdict = if self.aborted {
            TtVerdict::Unknown
        } else if pn == 0 {
            TtVerdict::Mate
        } else if dn == 0 && !hd {
            TtVerdict::NoMate
        } else {
            TtVerdict::Unknown
        };

        TtSearchStats {
            verdict,
            visits: self.visits,
            tt_entries: self.tt.stored_entries(),
            tt_entries_start: entries_start,
            max_depth: self.max_depth,
            dom_proof_hits: self.dom_proof_hits,
            dom_disproof_hits: self.dom_disproof_hits,
            proof_ms: elapsed.as_millis(),
            proof_us: elapsed.as_micros() as u64,
            tt_lookups: self.tt.l1_lookups.get(),
            tt_hits: self.tt.l1_hits.get(),
            tt_misses: self.tt.l1_misses.get(),
            tt_miss_after_eviction: self.tt.l1_miss_after_eviction.get(),
            tt_stores: self.tt.l1_stores,
            tt_store_new: self.tt.l1_store_new,
            tt_store_replace_same_key: self.tt.l1_store_replace_same_key,
            tt_evictions: self.tt.l1_evictions,
            tt_rederive_episodes: self.l2_ep_outer,
            tt_rederive_visits: self.l2_rd_visits_outer,
            tt_rederive_max: self.l2_rd_max_outer,
            tt_rederive_b0: self.l2_b0,
            tt_rederive_b10: self.l2_b10,
            tt_rederive_b100: self.l2_b100,
            tt_rederive_b1000: self.l2_b1000,
            tt_rederive_bbig: self.l2_bbig,
            tt_rederive_episodes_all: self.l2_ep_all,
            tt_rederive_visits_gross: self.l2_rd_visits_gross,
            tt_policy: self.tt.l2_policy,
        }
    }

    fn init_child(
        &mut self,
        board: &mut Board,
        mv: Move,
        child_is_or: bool,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> ChildState {
        let was_king_move = mv.from == board.king_sq(board.turn);
        let parent_captured = if mv.from.is_some() {
            board.squares[mv.to as usize]
        } else {
            None
        };
        let undo = board.make_move(mv);
        let child_hash = board.hash;
        let bh1 = board.board_hash;
        let bh2 = board.board_hash2;
        let atk_bits = pack_hand(board.hand(self.attacker_color));
        let def_bits = pack_hand(board.hand(self.attacker_color.opp()));
        let reprove_blocked =
            reprove_avoid.is_some_and(|avoid| avoid.contains(&ExactBoardKey::from_board(board)));

        if self.path.contains(&child_hash) || reprove_blocked {
            board.unmake_move(mv, undo);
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
                    ph: Some(proof_hand),
                    dh: None,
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
                board.unmake_move(mv, undo);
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
                    reprove_blocked,
                };
            }
            LookupHit::Exact { pn, dn, .. } => {
                board.unmake_move(mv, undo);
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
                    hd: false,
                    ph: None,
                    dh: None,
                    reprove_blocked,
                };
            }
            LookupHit::Miss => {}
        }

        if !child_is_or && is_mated(board) {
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
        self.visits += 1;
        if self.visits > self.visit_budget
            || ((self.visits == 1 || self.visits.is_multiple_of(64)) && self.cancelled())
        {
            self.aborted = true;
            return (1, 1, false, None, None);
        }

        self.path.push(board.hash);
        if self.path.len() > self.max_depth {
            self.max_depth = self.path.len();
        }
        // L2 (Issue #19): per-frame re-derivation flag, set by
        // search_inner when this node's own entry lookup missed on
        // a previously evicted key.
        let l2_track = self.tt.l1;
        let v_entry = self.visits;
        if l2_track {
            self.l2_flag_stack.push(false);
        }
        let res = self.search_inner(board, is_or, thpn, thdn, reprove_avoid);
        if l2_track {
            let flag = self.l2_flag_stack.pop().unwrap_or(false);
            if flag {
                self.l2_flag_depth -= 1;
                let cost = self.visits - v_entry + 1;
                self.l2_ep_all += 1;
                self.l2_rd_visits_gross += cost;
                if self.l2_flag_depth == 0 {
                    // No flagged ancestor: disjoint outermost episode.
                    self.l2_ep_outer += 1;
                    self.l2_rd_visits_outer += cost;
                    if cost > self.l2_rd_max_outer {
                        self.l2_rd_max_outer = cost;
                    }
                    match cost {
                        1 => self.l2_b0 += 1,
                        2..=10 => self.l2_b10 += 1,
                        11..=100 => self.l2_b100 += 1,
                        101..=1000 => self.l2_b1000 += 1,
                        _ => self.l2_bbig += 1,
                    }
                }
            }
        }
        self.path.pop();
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

        // L2 (Issue #19): if this node's own entry lookup missed on
        // a previously evicted key, flag this frame so search_node
        // can attribute the subtree's visits to re-derivation.
        if reprove_avoid.is_none() && self.tt.l1 && self.tt.l2_last_miss_evicted.get() {
            if let Some(top) = self.l2_flag_stack.last_mut() {
                if !*top {
                    *top = true;
                    self.l2_flag_depth += 1;
                }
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
        let mut children = Vec::with_capacity(moves.len());
        for &mv in &moves[..initial_awake] {
            children.push(self.init_child(board, mv, !is_or, reprove_avoid));
        }

        let mut loop_hd = false;
        let mut last_best_mv: Option<Move> = hint_mv;

        loop {
            if self.aborted {
                return (1, 1, false, None, None);
            }

            let deferred_remaining = moves.len() - children.len();
            let any_child_hd = children.iter().any(|c| c.hd);

            let (pn_n, dn_n, settled_idx) = if is_or {
                let mut pn_min = INF;
                let mut dn_sum = 0u32;
                let mut winner = None;
                for (i, c) in children.iter().enumerate() {
                    if c.pn < pn_min {
                        pn_min = c.pn;
                        if c.pn == 0 {
                            winner = Some(i);
                        }
                    }
                    dn_sum = sat_add(dn_sum, c.dn);
                }
                (pn_min, dn_sum, winner)
            } else {
                let defer_pen = if deferred_remaining > 0 {
                    (deferred_remaining as u32).div_ceil(8)
                } else {
                    0
                };
                let mut dn_min = INF;
                let mut pn_sum = defer_pen;
                let mut clear_refute = None;
                let mut any_refute = None;
                for (i, c) in children.iter().enumerate() {
                    if c.dn < dn_min {
                        dn_min = c.dn;
                    }
                    if c.dn == 0 {
                        if any_refute.is_none() {
                            any_refute = Some(i);
                        }
                        if !c.hd && c.dh.is_some() && clear_refute.is_none() {
                            clear_refute = Some(i);
                        }
                    }
                    pn_sum = sat_add(pn_sum, c.pn);
                }
                if deferred_remaining > 0 && dn_min == INF {
                    dn_min = 1;
                }
                (pn_sum, dn_min, clear_refute.or(any_refute))
            };

            if pn_n == 0 {
                let (atk_need, def_cap, win_mv) = if is_or {
                    let wi = settled_idx.expect("OR pn==0 must have winning child");
                    let c = &children[wi];
                    let (c_atk, c_def) = c.ph.unwrap_or((cur_atk, cur_def));
                    (
                        adjust_atk_hand_back_or(c.mv, c.captured, c_atk),
                        c_def,
                        Some(c.mv),
                    )
                } else {
                    debug_assert_eq!(children.len(), moves.len());
                    let mut atk_need = [0u8; 7];
                    let mut def_cap = MAX_HAND;
                    for c in &children {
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
                return (0, INF, false, Some((atk_need, def_cap)), None);
            }

            if dn_n == 0 {
                if is_or {
                    let all_clear = children.iter().all(|c| !c.hd && c.dh.is_some());
                    if all_clear {
                        let mut def_need = [0u8; 7];
                        let mut atk_cap = MAX_HAND;
                        for c in &children {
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
                        return (INF, 0, false, None, Some((atk_cap, def_need)));
                    }
                    return (INF, 0, true, None, None);
                } else {
                    let ri = settled_idx.expect("AND dn==0 must have refuting child");
                    let c = &children[ri];
                    if !c.hd {
                        if let Some((c_cap, c_need)) = c.dh {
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
                            return (INF, 0, false, None, Some((c_cap, def_need)));
                        }
                    }
                    return (INF, 0, true, None, None);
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
                return (pn_n, dn_n, loop_hd || any_child_hd, None, None);
            }

            let mut best_i: Option<usize> = None;
            let mut best_key = INF;
            for (i, c) in children.iter().enumerate() {
                if c.pn == 0 || c.dn == 0 || c.reprove_blocked || self.path.contains(&c.hash) {
                    continue;
                }
                let k = if is_or { c.pn } else { c.dn };
                if k < best_key {
                    best_key = k;
                    best_i = Some(i);
                }
            }

            if best_i.is_none() {
                if !is_or && deferred_remaining > 0 {
                    let next_mv = moves[children.len()];
                    children.push(self.init_child(board, next_mv, !is_or, reprove_avoid));
                    continue;
                }
                return (pn_n, dn_n, true, None, None);
            }
            let best_i = best_i.unwrap();

            let mut second_val = INF;
            for (j, c) in children.iter().enumerate() {
                if j == best_i {
                    continue;
                }
                let k = if is_or { c.pn } else { c.dn };
                if k < second_val {
                    second_val = k;
                }
            }

            let (bpn, bdn) = (children[best_i].pn, children[best_i].dn);
            let (thpn_c, thdn_c) = if is_or {
                (
                    thpn.min(sat_add(second_val, 1)),
                    sat_add(thdn.saturating_sub(dn_n), bdn),
                )
            } else {
                (
                    sat_add(thpn.saturating_sub(pn_n), bpn),
                    thdn.min(sat_add(second_val, 1)),
                )
            };

            if bpn >= thpn_c || bdn >= thdn_c {
                if !is_or && deferred_remaining > 0 {
                    let next_mv = moves[children.len()];
                    children.push(self.init_child(board, next_mv, !is_or, reprove_avoid));
                    continue;
                }
                return (pn_n, dn_n, loop_hd || any_child_hd, None, None);
            }

            let mv = children[best_i].mv;
            last_best_mv = Some(mv);
            let prev = (bpn, bdn);
            let undo = board.make_move(mv);
            let (cpn, cdn, chd, cph, cdh) =
                self.search_node(board, !is_or, thpn_c, thdn_c, reprove_avoid);
            board.unmake_move(mv, undo);

            if self.aborted {
                return (1, 1, false, None, None);
            }

            children[best_i].pn = cpn;
            children[best_i].dn = cdn;
            children[best_i].hd = chd;
            children[best_i].ph = cph;
            children[best_i].dh = cdh;
            if cpn == prev.0 && cdn == prev.1 {
                children[best_i].reprove_blocked = true;
                loop_hd = true;
            }

            if self.use_dominance && !is_or && cpn == 0 {
                for (j, sib) in children.iter_mut().enumerate() {
                    if j == best_i || sib.pn == 0 || sib.dn == 0 {
                        continue;
                    }
                    if let LookupHit::Proven {
                        proof_hand,
                        via_dom,
                        ..
                    } = self.tt.lookup_keys(
                        sib.board_hash,
                        sib.board_hash2,
                        sib.atk_bits,
                        sib.def_bits,
                        true,
                        true,
                    ) {
                        if via_dom {
                            self.dom_proof_hits += 1;
                        }
                        sib.pn = 0;
                        sib.dn = INF;
                        sib.hd = false;
                        sib.ph = Some(proof_hand);
                        sib.dh = None;
                    }
                }
            } else if self.use_dominance && is_or && cdn == 0 && !chd {
                for (j, sib) in children.iter_mut().enumerate() {
                    if j == best_i || sib.pn == 0 || sib.dn == 0 {
                        continue;
                    }
                    if let LookupHit::Disproven {
                        atk_cap,
                        def_need,
                        via_dom,
                    } = self.tt.lookup_keys(
                        sib.board_hash,
                        sib.board_hash2,
                        sib.atk_bits,
                        sib.def_bits,
                        false,
                        true,
                    ) {
                        if via_dom {
                            self.dom_disproof_hits += 1;
                        }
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
        let Some(root_id) =
            self.extract_rec(&mut work, true, &mut dag, &mut memo, &mut on_stack, ctl)?
        else {
            return Ok(None);
        };
        dag.set_root(root_id);
        Ok(Some((dag, root_id)))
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
                let saved_stop = self.stop.clone();
                let saved_deadline = self.deadline;
                let saved_aborted = self.aborted;
                let saved_visits = self.visits;
                let saved_path = std::mem::take(&mut self.path);

                let rem_budget = ctl.remaining_budget().unwrap_or(2_000_000).min(2_000_000);
                self.visit_budget = rem_budget;
                self.visits = 0;
                self.aborted = false;
                let (pn, _, _, _, _) = self.search_node(board, true, INF, INF, Some(on_stack));
                let reprove_aborted = self.aborted;

                self.path = saved_path;
                self.visit_budget = saved_budget;
                self.stop = saved_stop;
                self.deadline = saved_deadline;
                self.aborted = saved_aborted;
                self.visits = saved_visits;

                if reprove_aborted {
                    if let Err(r) = ctl.check_now() {
                        on_stack.remove(&key);
                        return Err(r);
                    }
                }
                if pn == 0 {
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
