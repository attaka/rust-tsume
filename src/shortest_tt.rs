use super::*;

use crate::dfpn::order_checking_moves;
use crate::movegen::{
    any_evasion, can_drop_check_of_kind, can_drop_interposition_of_kind, evasion_moves,
};
use crate::piece::HandKind;
use crate::tt_dfpn::{
    adjust_atk_hand_back_or, adjust_def_hand_back_and, adjust_packed_hand_forward, hand_geq,
    pack_hand, pack_move, proof_def_cap_at_mated, static_eval_and_post, static_eval_or_post,
    unpack_hand, unpack_move, MAX_HAND,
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
    out.clear();
    out.v.extend(checking_moves(board));
}

fn evasion_moves_into(board: &Board, real: &mut MoveList, inter: &mut MoveList) {
    let (r, i) = evasion_moves(board);
    real.clear();
    real.v.extend(r);
    inter.clear();
    inter.v.extend(i);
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
    fn generation(self) -> u8 {
        ((self.meta & BMETA_GEN_MASK) >> BMETA_GEN_SHIFT) as u8
    }

    #[inline(always)]
    fn best_mv(self) -> Option<Move> {
        unpack_move(self.best_mv)
    }

    #[inline(always)]
    fn pack_meta(is_or: bool, generation: u8) -> u32 {
        BMETA_VALID | (u32::from(is_or) << 1) | (u32::from(generation) << BMETA_GEN_SHIFT)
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
// R-A probe instrumentation (experimental branch `research/z144-probe-trace`).
//
// Everything in this section is inert unless `RT_PROBE_TRACE=1` is set in the
// environment: no counters are kept, no trace lines are printed, and the
// search takes exactly the same decisions as the uninstrumented build. The
// optional `RT_PROBE_VISIT_CAP` (per-`BoundedTtDfpn`-instance visit cap,
// i.e. per minimization iteration) is likewise opt-in and defaults to off;
// it exists so capacity A/B runs can stop every probe at the same visit
// count. Neither knob is read anywhere else, and neither can change a
// verdict when unset.
// ---------------------------------------------------------------------------

struct ProbeTraceConfig {
    enabled: bool,
    every: u64,
    visit_cap: u64,
}

fn probe_trace_config() -> &'static ProbeTraceConfig {
    use std::sync::OnceLock;
    static CFG: OnceLock<ProbeTraceConfig> = OnceLock::new();
    CFG.get_or_init(|| ProbeTraceConfig {
        enabled: std::env::var("RT_PROBE_TRACE").map(|v| v == "1").unwrap_or(false),
        every: std::env::var("RT_PROBE_TRACE_EVERY")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(1_000_000),
        visit_cap: std::env::var("RT_PROBE_VISIT_CAP")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0),
    })
}

/// splitmix64-style mix of the TT identity of a node (board hashes, node
/// kind, packed hands) into a single set key.
fn probe_key(board_hash: u64, board_hash2: u64, is_or: bool, atk_bits: u32, def_bits: u32) -> u64 {
    let mut x = board_hash
        ^ board_hash2.rotate_left(23)
        ^ ((atk_bits as u64) << 32)
        ^ u64::from(def_bits)
        ^ u64::from(is_or);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    let k = x ^ (x >> 31);
    if k == 0 {
        1
    } else {
        k
    }
}

/// Open-addressing set of u64 keys used to count distinct expanded nodes.
/// Grows to at most `PROBE_SET_MAX_SLOTS` slots; beyond that it saturates
/// (stops inserting) and reports the saturation instead of exhausting RAM.
struct ProbeSet {
    slots: Vec<u64>,
    mask: usize,
    len: usize,
    saturated: bool,
}

const PROBE_SET_MAX_SLOTS: usize = 1 << 28;

impl ProbeSet {
    fn new() -> Self {
        let n = 1usize << 16;
        Self {
            slots: vec![0; n],
            mask: n - 1,
            len: 0,
            saturated: false,
        }
    }

    fn insert_raw(&mut self, key: u64) {
        let mut i = (key as usize) & self.mask;
        loop {
            let cur = self.slots[i];
            if cur == 0 {
                self.slots[i] = key;
                self.len += 1;
                return;
            }
            if cur == key {
                return;
            }
            i = (i + 1) & self.mask;
        }
    }

    fn grow(&mut self) {
        let old = std::mem::replace(self, ProbeSet::new());
        self.slots = vec![0; old.slots.len() * 2];
        self.mask = self.slots.len() - 1;
        for &k in old.slots.iter() {
            if k != 0 {
                self.insert_raw(k);
            }
        }
    }

    fn insert(&mut self, key: u64) {
        if self.saturated {
            return;
        }
        if (self.len + 1) * 10 > self.slots.len() * 7 {
            if self.slots.len() >= PROBE_SET_MAX_SLOTS {
                self.saturated = true;
                return;
            }
            self.grow();
        }
        self.insert_raw(key);
    }
}

struct ProbeTrace {
    every: u64,
    next_at: u64,
    started: std::time::Instant,
    distinct: ProbeSet,
    last_root_pn: u32,
    last_root_dn: u32,
    samples: u64,
    evict_base: u64,
    samekey_base: u64,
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
    },
    Exact {
        pn: u32,
        dn: u32,
        best_mv: Option<Move>,
    },
    Hint {
        best_mv: Option<Move>,
    },
    Miss,
}

pub(super) struct BoundedTt {
    clusters: Vec<BCluster>,
    mask: usize,
    generation: u8,
    stored_entries: usize,
    /// R-A instrumentation: stores that overwrote a valid entry belonging
    /// to a different position (true evictions).
    evictions: u64,
    /// R-A instrumentation: stores that replaced a valid entry for the
    /// same position key but a different hand signature.
    same_key_replacements: u64,
}

impl BoundedTt {
    pub(super) fn with_clusters(num_clusters: usize) -> Self {
        let n = num_clusters.next_power_of_two().max(64);
        Self {
            clusters: vec![BCluster::default(); n],
            mask: n - 1,
            generation: 0,
            stored_entries: 0,
            evictions: 0,
            same_key_replacements: 0,
        }
    }

    #[inline]
    pub(super) fn stored_entries(&self) -> usize {
        self.stored_entries
    }

    #[inline]
    pub(super) fn num_clusters(&self) -> usize {
        self.clusters.len()
    }

    #[inline]
    pub(super) fn evictions(&self) -> u64 {
        self.evictions
    }

    #[inline]
    pub(super) fn same_key_replacements(&self) -> u64 {
        self.same_key_replacements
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
        for i in 0..B_CLUSTER_WAYS {
            if cluster.tags[i] != key_lo {
                continue;
            }
            let e = cluster.slots[i];
            if !e.valid() || e.key_hi != key_hi || e.is_or() != is_or {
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
                };
            }
            if e.hand_atk == cur_atk && e.hand_def == cur_def {
                exact_slot = Some(e);
                if !use_dominance {
                    break;
                }
            }
        }

        if let Some(e) = exact_slot {
            if e.est_rem == rem.0 && e.pn > 0 && e.dn > 0 {
                return BLookupHit::Exact {
                    pn: e.pn,
                    dn: e.dn,
                    best_mv: e.best_mv(),
                };
            }
            if e.best_mv != 0 {
                return BLookupHit::Hint {
                    best_mv: e.best_mv(),
                };
            }
        }
        BLookupHit::Miss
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
        let idx = self.cluster_idx(key_lo);
        let gen = self.generation;
        let cluster = &mut self.clusters[idx];
        let mut empty_slot: Option<usize> = None;
        let mut worst_slot: usize = 0;
        let mut worst_prio: u64 = u64::MAX;

        for i in 0..B_CLUSTER_WAYS {
            let e = &mut cluster.slots[i];
            if !e.valid() {
                if empty_slot.is_none() {
                    empty_slot = Some(i);
                }
                continue;
            }
            if cluster.tags[i] == key_lo && e.key_hi == key_hi && e.is_or() == is_or {
                if e.hand_atk == hand_atk && e.hand_def == hand_def {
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
                    e.meta = BTtSlot::pack_meta(is_or, gen);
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

        let target = if let Some(slot) = empty_slot {
            self.stored_entries += 1;
            slot
        } else {
            // No empty way in the cluster: this store overwrites the valid
            // entry in `worst_slot`. Classify it for the R-A counters
            // (counting only; the replacement choice itself is unchanged).
            let old = cluster.slots[worst_slot];
            if cluster.tags[worst_slot] == key_lo && old.key_hi == key_hi && old.is_or() == is_or
            {
                self.same_key_replacements += 1;
            } else {
                self.evictions += 1;
            }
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
            meta: BTtSlot::pack_meta(is_or, gen),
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
    pub(super) aborted: bool,
    pub(super) stop_reason: Option<StopReason>,
    /// R-A instrumentation state; `None` unless `RT_PROBE_TRACE=1`.
    trace: Option<ProbeTrace>,
    path: Vec<u64>,
    path_counts: [u16; 256],
    move_arena: Vec<Move>,
    child_arena: Vec<BChildState>,
    scratch_moves: MoveList,
    scratch_real: MoveList,
    scratch_inter: MoveList,
    scratch_deferred: MoveList,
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
            aborted: false,
            stop_reason: None,
            trace: if probe_trace_config().enabled {
                Some(ProbeTrace {
                    every: probe_trace_config().every,
                    next_at: 0,
                    started: std::time::Instant::now(),
                    distinct: ProbeSet::new(),
                    last_root_pn: 1,
                    last_root_dn: 1,
                    samples: 0,
                    evict_base: 0,
                    samekey_base: 0,
                })
            } else {
                None
            },
            path: Vec::with_capacity(256),
            path_counts: [0u16; 256],
            move_arena: Vec::with_capacity(4096),
            child_arena: Vec::with_capacity(4096),
            scratch_moves: MoveList::new(),
            scratch_real: MoveList::new(),
            scratch_inter: MoveList::new(),
            scratch_deferred: MoveList::new(),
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
        if let Some(tr) = &mut self.trace {
            // Snapshot the overwrite counters after bounds seeding (which
            // happens before this solver is constructed) so the reported
            // deltas cover only this search.
            tr.evict_base = self.tt.evictions();
            tr.samekey_base = self.tt.same_key_replacements();
            tr.started = std::time::Instant::now();
            eprintln!(
                "PROBE_BEGIN target_plies={} clusters={} visit_cap={}",
                rem.plies().unwrap_or(usize::MAX),
                self.tt.num_clusters(),
                probe_trace_config().visit_cap,
            );
        }
        let mut work = board.clone();
        let out = self.search_node(&mut work, root_is_attacker, rem, INF, INF, None);
        if let Some(tr) = &self.trace {
            eprintln!(
                "PROBE_END target_plies={} visits={} result_pn={} result_dn={} root_pn={} root_dn={} distinct={} distinct_saturated={} tt_stored={} tt_evictions={} tt_same_key_replacements={} proof_hits={} disproof_hits={} samples={} elapsed_ms={}",
                rem.plies().unwrap_or(usize::MAX),
                self.visits,
                out.pn,
                out.dn,
                tr.last_root_pn,
                tr.last_root_dn,
                tr.distinct.len,
                u8::from(tr.distinct.saturated),
                self.tt.stored_entries(),
                self.tt.evictions().saturating_sub(tr.evict_base),
                self.tt
                    .same_key_replacements()
                    .saturating_sub(tr.samekey_base),
                self.proof_reuse_hits,
                self.disproof_reuse_hits,
                tr.samples,
                tr.started.elapsed().as_millis(),
            );
        }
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
        // Opt-in A/B visit cap (`RT_PROBE_VISIT_CAP`, unset by default):
        // stops this probe instance at an exact visit count with the same
        // outward signal as a node-budget stop.
        let cap = probe_trace_config().visit_cap;
        if cap > 0 && self.visits >= cap {
            self.aborted = true;
            self.stop_reason = Some(StopReason::NodeBudget);
            return false;
        }
        if let Err(reason) = self.ctl.step() {
            self.aborted = true;
            self.stop_reason = Some(reason);
            return false;
        }
        true
    }

    #[inline]
    fn check_one_ply_mate(&mut self, board: &mut Board, moves: &MoveList) -> Option<Move> {
        for &mv in moves.as_slice() {
            let undo = board.make_move(mv);
            let mated = !any_evasion(board);
            board.unmake_move(mv, undo);
            if mated {
                return Some(mv);
            }
        }
        None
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
                    reprove_blocked,
                };
            }
            BLookupHit::Exact { pn, dn, .. } => {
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
                reprove_blocked,
            };
        }

        if rem_c <= MateLen::ZERO {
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
                bound_atk: atk_bits,
                bound_def: def_bits,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: MateLen::ZERO,
                captured: parent_captured,
                hd: false,
                has_bound: true,
                reprove_blocked,
            };
        }

        if !child_is_or && rem_c <= MateLen::from_plies(1) {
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
                bound_atk: atk_bits,
                bound_def: def_bits,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: MateLen::from_plies(1),
                captured: parent_captured,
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
            return NodeOut {
                pn: INF,
                dn: 0,
                hd: false,
                bound: Some((cur_atk_bits, cur_def_bits)),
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
            return NodeOut {
                pn: INF,
                dn: 0,
                hd: false,
                bound: Some((cur_atk_bits, cur_def_bits)),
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
                let found_mate = self.check_one_ply_mate(board, &mvs);
                mvs.clear();
                self.scratch_moves = mvs;
                if let Some(mv) = found_mate {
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
                } else {
                    self.tt.store(
                        board.board_hash,
                        board.board_hash2,
                        true,
                        cur_atk_bits,
                        cur_def_bits,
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
                        bound: Some((cur_atk_bits, cur_def_bits)),
                        proven_len: MateLen::UNBOUNDED_PLUS_1,
                        disproven_len: MateLen::from_plies(1),
                    };
                }
            }
            order_checking_moves(board, self.scratch_moves.as_mut_slice());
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

        if let Some(tr) = &mut self.trace {
            // This node reached the expansion stage: record its TT
            // identity for the distinct-expanded-positions count.
            let key = probe_key(
                board.board_hash,
                board.board_hash2,
                is_or,
                cur_atk_bits,
                cur_def_bits,
            );
            tr.distinct.insert(key);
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
    ) -> NodeOut {
        let mut loop_hd = false;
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

            let (pn_n, dn_n, settled_idx) = if is_or {
                let mut pn_min = INF;
                let mut dn_sum = 0u32;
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
                    let k = c.pn;
                    if k < m1 {
                        m2 = m1;
                        m1 = k;
                        m1_idx = i;
                    } else if k < m2 {
                        m2 = k;
                    }
                    if c.pn != 0 && c.dn != 0 && !c.reprove_blocked && k < best_k {
                        debug_assert!(!self.path.contains(&c.hash));
                        best_k = k;
                        best_i = Some(i);
                    }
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
                    let k = c.dn;
                    if k < m1 {
                        m2 = m1;
                        m1 = k;
                        m1_idx = i;
                    } else if k < m2 {
                        m2 = k;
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
                (pn_sum, dn_min, clear_refute.or(any_refute))
            };

            if is_root {
                if let Some(tr) = &mut self.trace {
                    // The root's pn/dn only change here, when a child
                    // descent has returned and the values are recomputed;
                    // sampling at this point captures every change.
                    tr.last_root_pn = pn_n;
                    tr.last_root_dn = dn_n;
                    if self.visits >= tr.next_at {
                        tr.next_at = self.visits.saturating_add(tr.every);
                        tr.samples += 1;
                        eprintln!(
                            "PROBE_TRACE t_ms={} visits={} root_pn={} root_dn={} distinct={} tt_stored={} tt_evictions={} tt_same_key_replacements={} proof_hits={} disproof_hits={}",
                            tr.started.elapsed().as_millis(),
                            self.visits,
                            pn_n,
                            dn_n,
                            tr.distinct.len,
                            self.tt.stored_entries(),
                            self.tt.evictions().saturating_sub(tr.evict_base),
                            self.tt
                                .same_key_replacements()
                                .saturating_sub(tr.samekey_base),
                            self.proof_reuse_hits,
                            self.disproof_reuse_hits,
                        );
                    }
                }
            }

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
                            if is_root || dlen.is_unbounded() || amount >= 32 {
                                self.bounds.record_disproof(board, dlen);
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
                                if is_root || dlen.is_unbounded() || amount >= 32 {
                                    self.bounds.record_disproof(board, dlen);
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
                let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                if reprove_avoid.is_none() {
                    self.tt.store(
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
        let mut memo: HashMap<ExactBoardKey, (ProofId, usize)> = HashMap::new();
        let mut subdag_maps: HashMap<usize, HashMap<ProofId, ProofId>> = HashMap::new();
        let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
        let mut work = board.clone();
        let root_opt = self.extract_rec(
            &mut work,
            true,
            rem,
            &mut dag,
            &mut memo,
            &mut subdag_maps,
            &mut on_stack,
        )?;
        match root_opt {
            Some((root_pid, _)) => {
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
        memo: &mut HashMap<ExactBoardKey, (ProofId, usize)>,
        subdag_maps: &mut HashMap<usize, HashMap<ProofId, ProofId>>,
        on_stack: &mut HashSet<ExactBoardKey>,
    ) -> Result<Option<(ProofId, usize)>, StopReason> {
        self.ctl.step()?;
        let key = ExactBoardKey::from_board(board);
        if let Some(&(pid, plies)) = memo.get(&key) {
            if MateLen::from_plies(plies) <= rem {
                return Ok(Some((pid, plies)));
            }
        }
        if !on_stack.insert(key) {
            return Ok(None);
        }

        let rem_c = rem.sub_plies(1);
        let out: Result<Option<(ProofId, usize)>, StopReason> = if !is_or {
            if is_mated(board) {
                Ok(Some((ProofDag::MATED_ID, 0)))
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
                    Ok(Some((ProofDag::MATED_ID, 0)))
                } else {
                    let mut replies = Vec::with_capacity(evs.len());
                    let mut max_sub = 0usize;
                    let mut all_ok = true;
                    for &mv in evs.as_slice() {
                        let undo = board.make_move(mv);
                        let sub =
                            self.extract_rec(board, true, rem_c, dag, memo, subdag_maps, on_stack);
                        board.unmake_move(mv, undo);
                        match sub? {
                            Some((cid, cp)) => {
                                if cp > max_sub {
                                    max_sub = cp;
                                }
                                replies.push((mv, cid));
                            }
                            None => {
                                all_ok = false;
                                break;
                            }
                        }
                    }
                    if all_ok {
                        Ok(Some((dag.add_defend(replies), 1 + max_sub)))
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
                            found = Some((pid, exact_plies));
                        }
                    }
                }
            }
            if found.is_none() {
                for mv in self.ordered_or_proof_candidates(board, rem) {
                    let undo = board.make_move(mv);
                    let sub =
                        self.extract_rec(board, false, rem_c, dag, memo, subdag_maps, on_stack);
                    board.unmake_move(mv, undo);
                    if let Some((cid, cp)) = sub? {
                        found = Some((dag.add_attack(mv, cid), 1 + cp));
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
                        let sub =
                            self.extract_rec(board, false, rem_c, dag, memo, subdag_maps, on_stack);
                        board.unmake_move(mv, undo);
                        if let Some((cid, cp)) = sub? {
                            found = Some((dag.add_attack(mv, cid), 1 + cp));
                            break;
                        }
                    }
                }
            }
            Ok(found)
        };

        on_stack.remove(&key);
        if let Ok(Some((pid, plies))) = out {
            memo.entry(key)
                .and_modify(|cur| {
                    if plies < cur.1 {
                        *cur = (pid, plies);
                    }
                })
                .or_insert((pid, plies));
        }
        out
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
    for (k, e) in &bounds.entries {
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
    if use_guidance {
        for (k, ip) in &bounds.proofs {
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
