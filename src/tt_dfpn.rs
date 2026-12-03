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
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const EST_CLAMP: u32 = 1_000_000;
pub(crate) const MAX_HAND: [u8; 7] = [18, 4, 4, 4, 4, 2, 2];

/// Experiment (H-B guidance, candidate 3): operating mode of the
/// shallow-probe initial-estimate calibration, selected once per
/// solver by `RT_GUIDE_PROBE_MODE`. `Off` (the default) never runs a
/// probe and leaves the static-estimate path byte-for-byte identical
/// to the pre-experiment engine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProbeMode {
    Off,
    /// Run probes and collect statistics only; initial values stay
    /// exactly the static estimates (isolates the pure probe cost).
    Measure,
    /// Use probe results only as a bounded re-ranking signal among
    /// siblings whose static selection key ties; `(pn, dn)` values
    /// themselves are never modified.
    Rank,
    /// Substitute the (clamped) probe aggregate as the initial value.
    Raw,
}

impl ProbeMode {
    fn from_env() -> Self {
        match std::env::var("RT_GUIDE_PROBE_MODE").ok().as_deref() {
            Some("measure") => ProbeMode::Measure,
            Some("rank") => ProbeMode::Rank,
            Some("raw") => ProbeMode::Raw,
            _ => ProbeMode::Off,
        }
    }

    fn label(self) -> &'static str {
        match self {
            ProbeMode::Off => "off",
            ProbeMode::Measure => "measure",
            ProbeMode::Rank => "rank",
            ProbeMode::Raw => "raw",
        }
    }
}

/// Fixed probe budgets (experiment constants, deliberately not
/// env-tunable: no parameter sweep). One "expansion" is one probe node
/// whose moves are generated.
const PROBE_CHILD_EXPANSIONS: u32 = 32;
/// Plies of probe expansion below the child being initialised.
const PROBE_MAX_PLIES: usize = 4;
/// Probes only run for children at most this many plies below the root.
const PROBE_MAX_CHILD_PLY: usize = 8;
/// Total probe expansions shared by all children of one parent.
const PROBE_PARENT_EXPANSIONS: u32 = 256;
/// Total probe expansions per `solve` call; once exhausted, every
/// further initialisation falls back to the static estimate.
const PROBE_GLOBAL_EXPANSIONS: u64 = 500_000;

/// Per-parent probe budget, created by `search_inner` for one
/// children-build episode and shared by that parent's `init_child`
/// calls (initial awake set plus later delayed awakenings).
struct ProbeParentBudget {
    left: u32,
    share: u32,
}

impl ProbeParentBudget {
    fn new(awake_count: usize) -> Self {
        let share = if awake_count == 0 {
            PROBE_CHILD_EXPANSIONS
        } else {
            (PROBE_PARENT_EXPANSIONS / awake_count as u32)
                .clamp(1, PROBE_CHILD_EXPANSIONS)
        };
        Self {
            left: PROBE_PARENT_EXPANSIONS,
            share,
        }
    }
}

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
        Self {
            clusters: vec![[TtEntry::default(); CLUSTER_WAYS]; num_clusters],
            mask: num_clusters - 1,
            generation: 0,
            stored_entries: 0,
            hits: Cell::new(0),
            misses: Cell::new(0),
            stores: Cell::new(0),
            replacements: Cell::new(0),
        }
    }

    fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for c in &mut self.clusters {
            for e in c.iter_mut() {
                *e = TtEntry::default();
            }
        }
        self.stored_entries = 0;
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
                            *e = TtEntry {
                                key_lo,
                                key_hi,
                                hand_atk,
                                hand_def,
                                pn: 0,
                                dn: INF,
                                amount: e.amount.max(amount),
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
                            *e = TtEntry {
                                key_lo,
                                key_hi,
                                hand_atk,
                                hand_def,
                                pn: INF,
                                dn: 0,
                                amount: e.amount.max(amount),
                                meta: TtEntry::pack_meta(is_or, gen, best_mv, false),
                            };
                            return;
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
            amount,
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
    reprove_blocked: bool,
    /// Raw probe aggregate `(pn, dn)` when this child was initialised
    /// from the static path with the probe experiment active
    /// (`RT_GUIDE_PROBE_MODE` != off); `None` otherwise. Probe values
    /// are guidance material only: they may contain `0` / `INF` from
    /// probe-local terminals and must never be consumed as definite
    /// values by the shared search.
    probe: Option<(u32, u32)>,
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
    /// Probe experiment (`RT_GUIDE_PROBE_MODE`) statistics; all zero
    /// (and `probe_mode == "off"`) when the experiment is disabled.
    pub probe_mode: &'static str,
    pub probe_calls: u64,
    pub probe_expansions: u64,
    pub probe_moves: u64,
    pub probe_ns: u64,
    pub probe_terminals: u64,
    pub probe_fb_revisit: u64,
    pub probe_fb_cutoff: u64,
    pub probe_fb_budget: u64,
    pub probe_global_exhausted: bool,
    pub probe_groups: u64,
    pub probe_groups_disc: u64,
    pub probe_rank_changed: u64,
    /// Probe calls / probe expansions broken down by the probed
    /// child's ply below the root (index 0..=8; probes only run at
    /// ply <= `PROBE_MAX_CHILD_PLY`).
    pub probe_calls_by_ply: [u64; 9],
    pub probe_exp_by_ply: [u64; 9],
    /// Probe expansions broken down by the ply inside the probe
    /// (index 0 is the probed child itself).
    pub probe_exp_by_probe_ply: [u64; 5],
    /// Outer `visits` / elapsed ms at the moment the global probe
    /// budget (`PROBE_GLOBAL_EXPANSIONS`) first reached zero;
    /// `None` when the budget was never exhausted.
    pub probe_exhausted_at_visits: Option<u64>,
    pub probe_exhausted_at_ms: Option<u64>,
    /// Probe initialisations skipped because the per-parent budget
    /// was spent (the global budget still had room).
    pub probe_skip_parent_budget: u64,
    /// Probe initialisations skipped because the global budget was
    /// already exhausted.
    pub probe_skip_global_budget: u64,
    /// Probes that consumed their entire per-child allowance (the
    /// budget reached zero during the probe, so the cap was binding
    /// or exactly met).
    pub probe_truncated_calls: u64,
    /// Distinct child states probed / probes of an already-probed
    /// child state. Measurement only: the underlying record is never
    /// read by the search (see the solver field).
    pub probe_distinct_states: u64,
    pub probe_reprobes: u64,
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
    depth_visits: Vec<u64>,
    est_calls: u64,
    est_ns: u64,
    est_calls_by_depth: Vec<u64>,
    est_ns_by_depth: Vec<u64>,
    pn_trace: Vec<(u64, u32, u32)>,
    next_trace: u64,
    start: Instant,
    /// Experiment (H-B guidance): depth-weighted initial estimates.
    /// `RT_GUIDE_DW=K` (K >= 1) scales a fresh static estimate at ply
    /// depth `d` by `(K + d) / K`; 0 disables (default behaviour).
    depth_weight_k: u32,
    /// Experiment (H-B guidance): depth-capped iterative rounds
    /// (`RT_GUIDE_ROUNDS=1`). The root search repeats with a rising
    /// ply cap; the TT is kept across rounds.
    depth_rounds: bool,
    /// Ply cap of the current round (`None` = uncapped).
    depth_cap: Option<usize>,
    /// Experiment (H-B guidance, candidate 3): shallow-probe
    /// calibration mode (`RT_GUIDE_PROBE_MODE`); `Off` by default.
    probe_mode: ProbeMode,
    /// Remaining global probe-expansion budget for the current solve.
    probe_global_left: u64,
    probe_calls: u64,
    probe_expansions: u64,
    probe_moves: u64,
    probe_ns: u64,
    probe_terminals: u64,
    probe_fb_revisit: u64,
    probe_fb_cutoff: u64,
    probe_fb_budget: u64,
    probe_global_exhausted: bool,
    probe_groups: u64,
    probe_groups_disc: u64,
    probe_rank_changed: u64,
    probe_calls_by_ply: [u64; 9],
    probe_exp_by_ply: [u64; 9],
    probe_exp_by_probe_ply: [u64; 5],
    probe_exhausted_at_visits: Option<u64>,
    probe_exhausted_at_ms: Option<u64>,
    probe_skip_parent_budget: u64,
    probe_skip_global_budget: u64,
    probe_truncated_calls: u64,
    /// MEASUREMENT ONLY: hashes of child states a probe ran on,
    /// kept solely so re-probes of the same state can be counted
    /// for the experiment statistics. The search must NEVER read
    /// this set (no membership test may influence any estimate,
    /// threshold, ordering, or verdict); it is write-only from the
    /// search's perspective.
    probe_seen: HashSet<u64>,
    probe_reprobes: u64,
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
            depth_visits: vec![0; 256],
            est_calls: 0,
            est_ns: 0,
            est_calls_by_depth: vec![0; 256],
            est_ns_by_depth: vec![0; 256],
            pn_trace: Vec::new(),
            next_trace: 1_000_000,
            start: Instant::now(),
            depth_weight_k: std::env::var("RT_GUIDE_DW")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            depth_rounds: std::env::var("RT_GUIDE_ROUNDS").map(|v| v == "1").unwrap_or(false),
            depth_cap: None,
            probe_mode: ProbeMode::from_env(),
            probe_global_left: PROBE_GLOBAL_EXPANSIONS,
            probe_calls: 0,
            probe_expansions: 0,
            probe_moves: 0,
            probe_ns: 0,
            probe_terminals: 0,
            probe_fb_revisit: 0,
            probe_fb_cutoff: 0,
            probe_fb_budget: 0,
            probe_global_exhausted: false,
            probe_groups: 0,
            probe_groups_disc: 0,
            probe_rank_changed: 0,
            probe_calls_by_ply: [0; 9],
            probe_exp_by_ply: [0; 9],
            probe_exp_by_probe_ply: [0; 5],
            probe_exhausted_at_visits: None,
            probe_exhausted_at_ms: None,
            probe_skip_parent_budget: 0,
            probe_skip_global_budget: 0,
            probe_truncated_calls: 0,
            probe_seen: HashSet::new(),
            probe_reprobes: 0,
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

    /// Raw TT search (crate-internal). The verdict in the returned
    /// stats is **unverified** ([`TtRawVerdict`]); definite raw
    /// verdicts must not be consumed as determinations. The public
    /// boundary is [`TtSolver::solve_verified`]; research code reaches
    /// this search through `solve_unverified` (feature
    /// `research-tt-raw`).
    fn solve(&mut self, board: &Board) -> TtSearchStats {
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
        self.dom_proof_hits = 0;
        self.dom_disproof_hits = 0;
        self.aborted = false;
        self.path.clear();
        self.probe_global_left = PROBE_GLOBAL_EXPANSIONS;
        self.probe_calls = 0;
        self.probe_expansions = 0;
        self.probe_moves = 0;
        self.probe_ns = 0;
        self.probe_terminals = 0;
        self.probe_fb_revisit = 0;
        self.probe_fb_cutoff = 0;
        self.probe_fb_budget = 0;
        self.probe_global_exhausted = false;
        self.probe_groups = 0;
        self.probe_groups_disc = 0;
        self.probe_rank_changed = 0;
        self.probe_calls_by_ply = [0; 9];
        self.probe_exp_by_ply = [0; 9];
        self.probe_exp_by_probe_ply = [0; 5];
        self.probe_exhausted_at_visits = None;
        self.probe_exhausted_at_ms = None;
        self.probe_skip_parent_budget = 0;
        self.probe_skip_global_budget = 0;
        self.probe_truncated_calls = 0;
        self.probe_seen.clear();
        self.probe_reprobes = 0;

        let mut work = board.clone();
        let t0 = Instant::now();
        let (pn, dn, hd) = if self.depth_rounds {
            // Depth-capped iterative rounds (experiment, H-B): repeat the
            // root search with a rising ply cap, keeping the TT across
            // rounds. A capped round can only return a genuine proof
            // (terminals are detected at any depth) or an unresolved
            // aggregate; it never fabricates a disproof.
            let mut out = (1, 1, false);
            for cap in [9usize, 11, 13, 15, 17, 19, 21, 23, 25, 27, 29, 31] {
                self.depth_cap = Some(cap);
                let (p, d, h, _, _) = self.search_node(&mut work, true, INF, INF, None);
                out = (p, d, h);
                if self.aborted || p == 0 || (d == 0 && !h) {
                    break;
                }
            }
            if !self.aborted && out.0 != 0 && !(out.1 == 0 && !out.2) {
                self.depth_cap = None;
                let (p, d, h, _, _) = self.search_node(&mut work, true, INF, INF, None);
                out = (p, d, h);
            }
            self.depth_cap = None;
            out
        } else {
            let (p, d, h, _, _) = self.search_node(&mut work, true, INF, INF, None);
            (p, d, h)
        };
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
            probe_mode: self.probe_mode.label(),
            probe_calls: self.probe_calls,
            probe_expansions: self.probe_expansions,
            probe_moves: self.probe_moves,
            probe_ns: self.probe_ns,
            probe_terminals: self.probe_terminals,
            probe_fb_revisit: self.probe_fb_revisit,
            probe_fb_cutoff: self.probe_fb_cutoff,
            probe_fb_budget: self.probe_fb_budget,
            probe_global_exhausted: self.probe_global_exhausted,
            probe_groups: self.probe_groups,
            probe_groups_disc: self.probe_groups_disc,
            probe_rank_changed: self.probe_rank_changed,
            probe_calls_by_ply: self.probe_calls_by_ply,
            probe_exp_by_ply: self.probe_exp_by_ply,
            probe_exp_by_probe_ply: self.probe_exp_by_probe_ply,
            probe_exhausted_at_visits: self.probe_exhausted_at_visits,
            probe_exhausted_at_ms: self.probe_exhausted_at_ms,
            probe_skip_parent_budget: self.probe_skip_parent_budget,
            probe_skip_global_budget: self.probe_skip_global_budget,
            probe_truncated_calls: self.probe_truncated_calls,
            probe_distinct_states: self.probe_seen.len() as u64,
            probe_reprobes: self.probe_reprobes,
        }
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
        let raw = self.solve(board);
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
        let mut raw = self.solve(board);
        raw.verdict = injected;
        self.certify_raw(board, raw, ctl)
    }

    /// Certification half of [`TtSolver::solve_verified`]: turn a raw
    /// search outcome into a verified verdict by extracting the
    /// certificate for the claimed direction and passing it through
    /// the independent replay-based verifiers. Any certification
    /// failure downgrades to [`TtVerifiedVerdict::Unknown`]; a control
    /// abort propagates as `Err` (callers map it to `Unknown`).
    fn certify_raw(
        &mut self,
        board: &Board,
        raw: TtSearchStats,
        ctl: &mut Control,
    ) -> Result<TtVerifiedStats, StopReason> {
        let verdict = match raw.verdict {
            TtRawVerdict::Mate => match self.extract_proof_dag(board, ctl)? {
                Some((dag, _root_id)) => {
                    let checked = crate::proof::check_proof_dag_for_controlled(
                        board,
                        &dag,
                        self.attacker_color,
                        ctl,
                    )?;
                    let covering = crate::proof::verify_proof_dag_covering(
                        board,
                        &dag,
                        self.attacker_color,
                        ctl,
                    )?;
                    if checked && covering.is_some() {
                        TtVerifiedVerdict::Mate(Arc::new(dag))
                    } else {
                        TtVerifiedVerdict::Unknown
                    }
                }
                None => TtVerifiedVerdict::Unknown,
            },
            TtRawVerdict::NoMate => match self.extract_disproof_certificate(board, ctl)? {
                Some(cert) if verify_disproof_certificate(board, &cert, ctl)? => {
                    TtVerifiedVerdict::NoMate(cert)
                }
                _ => TtVerifiedVerdict::Unknown,
            },
            TtRawVerdict::Unknown => TtVerifiedVerdict::Unknown,
        };
        Ok(TtVerifiedStats { verdict, raw })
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
        self.solve(board)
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
        let mut cert = DisproofCertificate {
            attacker: root.turn,
            choices: HashMap::new(),
            or_nodes: HashSet::new(),
            and_nodes: HashSet::new(),
        };
        let mut failed: HashSet<ExactBoardKey> = HashSet::new();
        let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
        let mut work = root.clone();
        let ok = self.extract_disproof_rec(
            &mut work,
            true,
            &mut cert,
            &mut failed,
            &mut on_stack,
            ctl,
            0,
        )?;
        Ok(if ok { Some(cert) } else { None })
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_disproof_rec(
        &mut self,
        board: &mut Board,
        is_or: bool,
        cert: &mut DisproofCertificate,
        failed: &mut HashSet<ExactBoardKey>,
        on_stack: &mut HashSet<ExactBoardKey>,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<bool, StopReason> {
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
                let sub =
                    self.extract_disproof_rec(board, false, cert, failed, on_stack, ctl, depth + 1);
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
            // Guidance: evasions whose child the TT currently reports as
            // disproven first, then the rest. Ordering only; every
            // candidate is still fully explored on failure.
            let mut ordered: Vec<Move> = Vec::with_capacity(evasions.len());
            let mut rest: Vec<Move> = Vec::new();
            for mv in evasions {
                let undo = board.make_move(mv);
                let guided = matches!(
                    self.tt
                        .lookup(board, self.attacker_color, true, self.use_dominance),
                    LookupHit::Disproven { .. }
                );
                board.unmake_move(mv, undo);
                if guided {
                    ordered.push(mv);
                } else {
                    rest.push(mv);
                }
            }
            ordered.extend(rest);
            let mut chosen = None;
            for mv in ordered {
                let undo = board.make_move(mv);
                let sub =
                    self.extract_disproof_rec(board, true, cert, failed, on_stack, ctl, depth + 1);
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

    fn init_child(
        &mut self,
        board: &mut Board,
        mv: Move,
        child_is_or: bool,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
        probe_budget: &mut ProbeParentBudget,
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
                probe: None,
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
                    probe: None,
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
                    probe: None,
                };
            }
            LookupHit::Exact { pn, dn, hd, .. } => {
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
                    // Propagate the recorded history-dependence taint: an
                    // aggregate computed with repetition leaves on another
                    // path must not re-enter this path as path-independent.
                    hd,
                    ph: None,
                    dh: None,
                    reprove_blocked,
                    probe: None,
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
                reprove_blocked,
                probe: None,
            };
        }

        let def_color = self.attacker_color.opp();
        let t_est = Instant::now();
        let (mut pn, mut dn) = if child_is_or {
            static_eval_or_post(board, mv, parent_captured, was_king_move, def_color)
        } else {
            static_eval_and_post(board, mv, parent_captured, def_color)
        };
        if self.depth_weight_k > 0 {
            // Depth-weighted initial estimate (experiment, H-B): a fresh
            // frontier leaf at ply depth `d` costs `(K + d) / K` times its
            // static estimate, in both the proof and disproof direction.
            // Only fresh static estimates are scaled; stored TT aggregates
            // keep their meaning. Definite verdicts never originate from
            // estimates, so this only reallocates search effort.
            let k = u64::from(self.depth_weight_k);
            let d = self.path.len() as u64;
            pn = (u64::from(pn) * (k + d) / k) as u32;
            dn = (u64::from(dn) * (k + d) / k) as u32;
        }
        self.est_calls += 1;
        let est_elapsed = t_est.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
        self.est_ns += est_elapsed;
        let est_depth = (self.path.len() + 1).min(255);
        self.est_calls_by_depth[est_depth] += 1;
        self.est_ns_by_depth[est_depth] += est_elapsed;

        // Experiment (H-B guidance, candidate 3): shallow-probe
        // calibration. Runs only on this fresh static path, only for
        // shallow children (the child's ply from the root is
        // `self.path.len()` here), and only while the per-parent and
        // global budgets last. The probe is a purely local
        // computation: it never reads or writes the shared TT, and
        // its aggregate is guidance material only.
        let mut probe_result: Option<(u32, u32)> = None;
        if self.probe_mode != ProbeMode::Off && self.path.len() <= PROBE_MAX_CHILD_PLY {
            // The probed child's ply below the root (0..=8 here).
            let child_ply = self.path.len();
            let allowance = probe_budget
                .share
                .min(probe_budget.left)
                .min(self.probe_global_left.min(u64::from(u32::MAX)) as u32);
            if allowance > 0 {
                let t_probe = Instant::now();
                let mut budget = allowance;
                let mut local_path = vec![child_hash];
                let raw = self.probe_eval(
                    board,
                    child_is_or,
                    PROBE_MAX_PLIES,
                    &mut budget,
                    &mut local_path,
                );
                let used = allowance - budget;
                probe_budget.left -= used;
                self.probe_global_left -= u64::from(used);
                if self.probe_global_left == 0 {
                    self.probe_global_exhausted = true;
                    if self.probe_exhausted_at_visits.is_none() {
                        // First moment the global budget reached
                        // zero: snapshot the outer search progress.
                        self.probe_exhausted_at_visits = Some(self.visits);
                        self.probe_exhausted_at_ms =
                            Some(self.start.elapsed().as_millis() as u64);
                    }
                }
                self.probe_calls += 1;
                self.probe_calls_by_ply[child_ply] += 1;
                self.probe_exp_by_ply[child_ply] += u64::from(used);
                if budget == 0 {
                    // The probe consumed its entire per-child
                    // allowance, so the cap was binding (or exactly
                    // met); probes that finish inside their allowance
                    // are not counted here.
                    self.probe_truncated_calls += 1;
                }
                // Measurement only: record that this child state was
                // probed so a later probe of the same state counts as
                // a re-probe. `probe_seen` is never read back by the
                // search; the insert outcome feeds statistics only.
                if !self.probe_seen.insert(child_hash) {
                    self.probe_reprobes += 1;
                }
                self.probe_ns +=
                    t_probe.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
                probe_result = Some(raw);
                if self.probe_mode == ProbeMode::Raw {
                    // Substitute the probe aggregate, clamped to
                    // positive finite guidance values: probe-local
                    // terminals (0 / INF) must never enter the shared
                    // search as definite values.
                    pn = raw.0.clamp(1, EST_CLAMP);
                    dn = raw.1.clamp(1, EST_CLAMP);
                }
            } else if self.probe_global_left == 0 {
                self.probe_global_exhausted = true;
                self.probe_skip_global_budget += 1;
            } else {
                // Allowance is zero only because the per-parent
                // budget is spent (the share is clamped to >= 1 and
                // the global budget still has room here).
                self.probe_skip_parent_budget += 1;
            }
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
            reprove_blocked,
            probe: probe_result,
        }
    }

    /// Recursive local probe evaluation for the calibration
    /// experiment. `board` is the node position; `plies_left` bounds
    /// how many further plies may be expanded below this node;
    /// `budget` is the remaining expansion allowance for this probe.
    /// Aggregation mirrors the main search exactly (OR: pn = min,
    /// dn = sum; AND: pn = sum + deferred penalty, dn = min, with the
    /// same delayed-evasion composition). Leaves reached through
    /// budget exhaustion, the ply cap, or a path revisit fall back to
    /// the child's static estimate. The returned pair is a raw probe
    /// aggregate: it may contain `0` / `INF` from probe-local
    /// terminals and is never a definite value for the shared search.
    fn probe_eval(
        &mut self,
        board: &mut Board,
        is_or: bool,
        plies_left: usize,
        budget: &mut u32,
        local_path: &mut Vec<u64>,
    ) -> (u32, u32) {
        debug_assert!(*budget > 0);
        *budget -= 1;
        self.probe_expansions += 1;
        // Ply inside the probe: the probed child itself is ply 0
        // (`plies_left == PROBE_MAX_PLIES`); each recursion level
        // below it decrements `plies_left`.
        let probe_ply = PROBE_MAX_PLIES.saturating_sub(plies_left).min(4);
        self.probe_exp_by_probe_ply[probe_ply] += 1;
        let def_color = self.attacker_color.opp();
        if is_or {
            let mut checks = checking_moves(board);
            self.probe_moves += checks.len() as u64;
            if checks.is_empty() {
                self.probe_terminals += 1;
                return (INF, 0);
            }
            order_checking_moves(board, &mut checks);
            let mut pn = INF;
            let mut dn = 0u32;
            for mv in checks {
                let (v_pn, v_dn) =
                    self.probe_child(board, mv, false, plies_left, budget, local_path, def_color);
                pn = pn.min(v_pn);
                dn = sat_add(dn, v_dn);
            }
            (pn, dn)
        } else {
            if is_mated(board) {
                self.probe_terminals += 1;
                return (0, INF);
            }
            let (real, inter) = evasion_moves(board);
            if real.is_empty() && inter.is_empty() {
                self.probe_terminals += 1;
                return (0, INF);
            }
            let (moves, defer_start) = build_delayed_evasions(board, real, inter);
            self.probe_moves += moves.len() as u64;
            let deferred = moves.len() - defer_start;
            let mut pn = if deferred > 0 {
                (deferred as u32).div_ceil(8)
            } else {
                0
            };
            let mut dn = INF;
            for &mv in &moves[..defer_start] {
                let (v_pn, v_dn) =
                    self.probe_child(board, mv, true, plies_left, budget, local_path, def_color);
                pn = sat_add(pn, v_pn);
                dn = dn.min(v_dn);
            }
            if deferred > 0 && dn == INF {
                dn = 1;
            }
            (pn, dn)
        }
    }

    /// Evaluate one child inside a probe: recurse while plies and
    /// budget remain and the child is not a path revisit; otherwise
    /// fall back to the child's static estimate.
    #[allow(clippy::too_many_arguments)]
    fn probe_child(
        &mut self,
        board: &mut Board,
        mv: Move,
        child_is_or: bool,
        plies_left: usize,
        budget: &mut u32,
        local_path: &mut Vec<u64>,
        def_color: Color,
    ) -> (u32, u32) {
        let was_king_move = mv.from == board.king_sq(board.turn);
        let captured = if mv.from.is_some() {
            board.squares[mv.to as usize]
        } else {
            None
        };
        let undo = board.make_move(mv);
        let hash = board.hash;
        let value = if self.path.contains(&hash) || local_path.contains(&hash) {
            self.probe_fb_revisit += 1;
            Self::probe_static(board, mv, captured, was_king_move, child_is_or, def_color)
        } else if plies_left <= 1 {
            self.probe_fb_cutoff += 1;
            Self::probe_static(board, mv, captured, was_king_move, child_is_or, def_color)
        } else if *budget == 0 {
            self.probe_fb_budget += 1;
            Self::probe_static(board, mv, captured, was_king_move, child_is_or, def_color)
        } else {
            local_path.push(hash);
            let v = self.probe_eval(board, child_is_or, plies_left - 1, budget, local_path);
            local_path.pop();
            v
        };
        board.unmake_move(mv, undo);
        value
    }

    /// The static estimate used as a probe leaf value (identical to
    /// the value `init_child` would assign the child).
    fn probe_static(
        board: &Board,
        mv: Move,
        captured: Option<Piece>,
        was_king_move: bool,
        child_is_or: bool,
        def_color: Color,
    ) -> (u32, u32) {
        if child_is_or {
            static_eval_or_post(board, mv, captured, was_king_move, def_color)
        } else {
            static_eval_and_post(board, mv, captured, def_color)
        }
    }

    /// Rank adjustment for the probe experiment: within each group of
    /// siblings whose static selection key ties (OR parent: child pn;
    /// AND parent: child dn), reorder the probed children among
    /// themselves by their probe aggregate. Children without a probe
    /// result keep their positions, and no `(pn, dn)` value is ever
    /// modified, so the static scale is preserved exactly. With
    /// `apply == false` (measure mode) only the would-be change counts
    /// are recorded.
    fn probe_rank_pass(&mut self, children: &mut [ChildState], parent_is_or: bool, apply: bool) {
        let sel_key = |c: &ChildState| if parent_is_or { c.pn } else { c.dn };
        let probe_key = |c: &ChildState| {
            let (ppn, pdn) = c.probe.expect("probed child");
            if parent_is_or {
                (ppn, std::cmp::Reverse(pdn))
            } else {
                (pdn, std::cmp::Reverse(ppn))
            }
        };
        let mut grouped = vec![false; children.len()];
        for start in 0..children.len() {
            if grouped[start] {
                continue;
            }
            let k = sel_key(&children[start]);
            let mut probed: Vec<usize> = Vec::new();
            for (idx, c) in children.iter().enumerate() {
                if !grouped[idx] && sel_key(c) == k {
                    grouped[idx] = true;
                    if c.probe.is_some() {
                        probed.push(idx);
                    }
                }
            }
            if probed.len() < 2 {
                continue;
            }
            self.probe_groups += 1;
            let first_key = probe_key(&children[probed[0]]);
            if probed.iter().any(|&idx| probe_key(&children[idx]) != first_key) {
                self.probe_groups_disc += 1;
            }
            let mut sorted = probed.clone();
            sorted.sort_by_key(|&idx| probe_key(&children[idx]));
            let mut changed = 0u64;
            for (pos, &dst) in probed.iter().enumerate() {
                if sorted[pos] != dst {
                    changed += 1;
                }
            }
            self.probe_rank_changed += changed;
            if apply && changed > 0 {
                let occupants: Vec<ChildState> =
                    sorted.iter().map(|&s| children[s].clone()).collect();
                for (pos, &dst) in probed.iter().enumerate() {
                    children[dst] = occupants[pos].clone();
                }
            }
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
        let depth = self.path.len().min(255);
        self.depth_visits[depth] += 1;
        if self.path.len() > self.max_depth {
            self.max_depth = self.path.len();
        }
        let res = self.search_inner(board, is_or, thpn, thdn, reprove_avoid);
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
        let mut probe_budget = ProbeParentBudget::new(initial_awake);
        let mut children = Vec::with_capacity(moves.len());
        for &mv in &moves[..initial_awake] {
            children.push(self.init_child(board, mv, !is_or, reprove_avoid, &mut probe_budget));
        }
        if self.probe_mode == ProbeMode::Rank || self.probe_mode == ProbeMode::Measure {
            let apply = self.probe_mode == ProbeMode::Rank;
            self.probe_rank_pass(&mut children, is_or, apply);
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
                                false,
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
                                    false,
                                );
                            }
                            return (INF, 0, false, None, Some((c_cap, def_need)));
                        }
                    }
                    return (INF, 0, true, None, None);
                }
            }

            if let Some(cap) = self.depth_cap {
                if self.path.len() > cap {
                    // Depth-capped round (experiment, H-B): do not expand
                    // this node and do not store the aggregate; the
                    // children stay frontier leaves with their initial
                    // estimates. Terminal children were already detected
                    // by `init_child`, so a proof of `cap` plies can
                    // still complete through the parent aggregate above.
                    return (pn_n, dn_n, any_child_hd, None, None);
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
                    loop_hd || any_child_hd,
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
                    children.push(self.init_child(
                        board,
                        next_mv,
                        !is_or,
                        reprove_avoid,
                        &mut probe_budget,
                    ));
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
                    children.push(self.init_child(
                        board,
                        next_mv,
                        !is_or,
                        reprove_avoid,
                        &mut probe_budget,
                    ));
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
            self.extract_rec(&mut work, true, &mut dag, &mut memo, &mut on_stack, ctl, 0)?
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
        memo: &mut HashMap<ExactBoardKey, ProofId>,
        on_stack: &mut HashSet<ExactBoardKey>,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<Option<ProofId>, StopReason> {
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
                std::mem::size_of::<ExactBoardKey>() + std::mem::size_of::<crate::proof::ProofId>(),
            ))
            .saturating_add(
                on_stack
                    .len()
                    .saturating_mul(std::mem::size_of::<ExactBoardKey>()),
            );
        ctl.check_memory(dag_bytes)?;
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
                        let sub =
                            self.extract_rec(board, true, dag, memo, on_stack, ctl, depth + 1);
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
                let sub = self.extract_rec(board, false, dag, memo, on_stack, ctl, depth + 1);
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
                        let sub =
                            self.extract_rec(board, false, dag, memo, on_stack, ctl, depth + 1);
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
            if engine.solve(&board).verdict != TtRawVerdict::NoMate {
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
}
