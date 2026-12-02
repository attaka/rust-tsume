//! Stack-based df-pn+ engine backed by a fixed-memory 8-way associative
//! transposition table (`TtTable`) with 128-bit board keys, bit-packed
//! bi-directional hand dominance (proof & disproof hands), horizontal mirror
//! symmetry pruning, O(1) static df-pn+ + 1-ply mate detection, and delayed
//! interposition chains (Phase T-3 + T-4).

use crate::board::{Board, Move, Square};
use crate::control::{Control, StopReason};
use crate::dfpn::{
    build_delayed_evasions, gen_moves, order_checking_moves, sat_add, static_eval_and,
    static_eval_or, INF,
};
use crate::movegen::{checking_moves, evasion_moves, is_mated};
use crate::piece::{Color, HandKind};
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
        proof_hand: [u8; 7],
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
type Cluster = [TtEntry; CLUSTER_WAYS];

pub struct TtTable {
    clusters: Vec<Cluster>,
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
            clusters: vec![[TtEntry::default(); CLUSTER_WAYS]; num_clusters],
            mask: num_clusters - 1,
            generation: 0,
            stored_entries: 0,
        }
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for c in &mut self.clusters {
            for e in c.iter_mut() {
                *e = TtEntry::default();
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

    fn lookup(
        &self,
        board: &Board,
        attacker_color: Color,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        let key_lo = board.board_hash;
        let key_hi = board.board_hash2;
        let cur_atk = pack_hand(board.hand(attacker_color));
        let cur_def = pack_hand(board.hand(attacker_color.opp()));
        let cluster = &self.clusters[self.cluster_idx(key_lo)];

        let mut exact_slot: Option<TtEntry> = None;
        for &e in cluster {
            if !e.valid() || e.key_lo != key_lo || e.key_hi != key_hi || e.is_or() != is_or {
                continue;
            }
            if use_dominance {
                if e.pn == 0 && hand_geq(cur_atk, e.hand_atk) && hand_geq(e.hand_def, cur_def) {
                    return LookupHit::Proven {
                        proof_hand: unpack_hand(e.hand_atk),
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
                    proof_hand: unpack_hand(e.hand_atk),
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
                    // Preserve settled terminal bounds against non-terminal overwrites.
                    if (e.pn == 0 && pn > 0) || (e.dn == 0 && dn > 0) {
                        return;
                    }
                    // Keep an already-stored proven `best_mv` stable to avoid cyclic hints.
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
                        // Existing entry already covers/equals this proof: keep existing.
                        if hand_geq(hand_atk, e.hand_atk) && hand_geq(e.hand_def, hand_def) {
                            return;
                        }
                        // New proof strictly subsumes existing proof: replace in-place.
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
            let l = board.squares[base + file];
            let r = board.squares[base + (8 - file)];
            if l != r {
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

#[inline]
fn adjust_proof_hand_or(parent: &Board, mv: Move, child_ph: [u8; 7]) -> [u8; 7] {
    let mut ph = child_ph;
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hand_kind_index(hk);
            ph[idx] = ph[idx].saturating_add(1).min(MAX_HAND[idx]);
        }
    } else if let Some(cap) = parent.squares[mv.to as usize] {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let idx = hand_kind_index(hk);
            ph[idx] = ph[idx].saturating_sub(1);
        }
    }
    ph
}

#[inline]
fn adjust_disproof_hand_and(parent: &Board, mv: Move, child_def_need: [u8; 7]) -> [u8; 7] {
    let mut need = child_def_need;
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hand_kind_index(hk);
            need[idx] = need[idx].saturating_add(1).min(MAX_HAND[idx]);
        }
    } else if let Some(cap) = parent.squares[mv.to as usize] {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let idx = hand_kind_index(hk);
            need[idx] = need[idx].saturating_sub(1);
        }
    }
    need
}

#[inline]
fn adjust_atk_cap_back_or(parent: &Board, mv: Move, child_atk_cap: [u8; 7]) -> [u8; 7] {
    let mut cap = child_atk_cap;
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hand_kind_index(hk);
            cap[idx] = cap[idx].saturating_add(1).min(MAX_HAND[idx]);
        }
    } else if let Some(captured) = parent.squares[mv.to as usize] {
        if let Some(hk) = captured.kind.as_hand_kind() {
            let idx = hand_kind_index(hk);
            cap[idx] = cap[idx].saturating_sub(1);
        }
    }
    cap
}

#[derive(Clone)]
struct ChildState {
    mv: Move,
    board: Board,
    pn: u32,
    dn: u32,
    hd: bool,
    ph: Option<[u8; 7]>,
    dh: Option<([u8; 7], [u8; 7])>,
    reprove_blocked: bool,
}

type SearchNodeOut = (u32, u32, bool, Option<[u8; 7]>, Option<([u8; 7], [u8; 7])>);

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
    pub proof_ms: u128,
    pub proof_us: u64,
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

    pub fn solve(&mut self, board: &Board) -> TtSearchStats {
        self.tt.clear();
        self.attacker_color = board.turn;
        self.visits = 0;
        self.max_depth = 0;
        self.dom_proof_hits = 0;
        self.dom_disproof_hits = 0;
        self.aborted = false;
        self.path.clear();

        let t0 = Instant::now();
        let (pn, dn, hd, _, _) = self.search_node(board, true, INF, INF, None);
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
            max_depth: self.max_depth,
            dom_proof_hits: self.dom_proof_hits,
            dom_disproof_hits: self.dom_disproof_hits,
            proof_ms: elapsed.as_millis(),
            proof_us: elapsed.as_micros() as u64,
        }
    }

    fn init_child(
        &mut self,
        parent: &Board,
        mv: Move,
        child_is_or: bool,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> ChildState {
        let child_board = parent.apply(mv);
        let reprove_blocked = reprove_avoid
            .is_some_and(|avoid| avoid.contains(&ExactBoardKey::from_board(&child_board)));
        if self.path.contains(&child_board.hash) {
            return ChildState {
                mv,
                board: child_board,
                pn: INF,
                dn: 0,
                hd: true,
                ph: None,
                dh: None,
                reprove_blocked: false,
            };
        }
        if !child_is_or && is_mated(&child_board) {
            let ph = [0u8; 7];
            let hand_atk = if self.use_dominance {
                pack_hand(&ph)
            } else {
                pack_hand(child_board.hand(self.attacker_color))
            };
            let hand_def = pack_hand(child_board.hand(self.attacker_color.opp()));
            self.tt.store(
                child_board.board_hash,
                child_board.board_hash2,
                false,
                hand_atk,
                hand_def,
                0,
                INF,
                1,
                None,
                self.use_dominance,
            );
            return ChildState {
                mv,
                board: child_board,
                pn: 0,
                dn: INF,
                hd: false,
                ph: Some(ph),
                dh: None,
                reprove_blocked,
            };
        }
        match self.tt.lookup(
            &child_board,
            self.attacker_color,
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
                return ChildState {
                    mv,
                    board: child_board,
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
                return ChildState {
                    mv,
                    board: child_board,
                    pn: INF,
                    dn: 0,
                    hd: false,
                    ph: None,
                    dh: Some((atk_cap, def_need)),
                    reprove_blocked,
                };
            }
            LookupHit::Exact { pn, dn, .. } => {
                return ChildState {
                    mv,
                    board: child_board,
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

        let def_color = self.attacker_color.opp();
        let (pn, dn) = if child_is_or {
            static_eval_or(parent, mv, &child_board, def_color)
        } else {
            static_eval_and(parent, mv, &child_board, def_color)
        };
        ChildState {
            mv,
            board: child_board,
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
        board: &Board,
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
        let res = self.search_inner(board, is_or, thpn, thdn, reprove_avoid);
        self.path.pop();
        res
    }

    fn search_inner(
        &mut self,
        board: &Board,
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

        if !is_or && is_mated(board) {
            let ph = [0u8; 7];
            let hand_atk = if self.use_dominance {
                pack_hand(&ph)
            } else {
                cur_atk_bits
            };
            self.tt.store(
                board.board_hash,
                board.board_hash2,
                false,
                hand_atk,
                cur_def_bits,
                0,
                INF,
                1,
                None,
                self.use_dominance,
            );
            return (0, INF, false, Some(ph), None);
        }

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

        let (mut moves, defer_start) = if is_or {
            let mut mvs = checking_moves(board);
            if mvs.is_empty() {
                let mut atk_cap = [0u8; 7];
                for k in 0..7 {
                    atk_cap[k] = if cur_atk[k] > 0 { MAX_HAND[k] } else { 0 };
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
                let ph = [0u8; 7];
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    false,
                    pack_hand(&ph),
                    cur_def_bits,
                    0,
                    INF,
                    1,
                    None,
                    self.use_dominance,
                );
                return (0, INF, false, Some(ph), None);
            }
            build_delayed_evasions(board, real, inter)
        } else {
            let mvs = gen_moves(board, false);
            if mvs.is_empty() {
                let ph = [0u8; 7];
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    false,
                    pack_hand(&ph),
                    cur_def_bits,
                    0,
                    INF,
                    1,
                    None,
                    self.use_dominance,
                );
                return (0, INF, false, Some(ph), None);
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
                let (ph, win_mv) = if is_or {
                    let wi = settled_idx.expect("OR pn==0 must have winning child");
                    let c = &children[wi];
                    (
                        adjust_proof_hand_or(board, c.mv, c.ph.unwrap_or([0; 7])),
                        Some(c.mv),
                    )
                } else {
                    debug_assert_eq!(children.len(), moves.len());
                    let mut max_ph = [0u8; 7];
                    for c in &children {
                        if let Some(cph) = c.ph {
                            for (dst, src) in max_ph.iter_mut().zip(cph.iter()) {
                                if *src > *dst {
                                    *dst = *src;
                                }
                            }
                        }
                    }
                    (max_ph, None)
                };
                let amount = self.visits.saturating_sub(visits_at_entry).max(1) as u32;
                let ha = if self.use_dominance {
                    pack_hand(&ph)
                } else {
                    cur_atk_bits
                };
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    is_or,
                    ha,
                    cur_def_bits,
                    0,
                    INF,
                    amount,
                    win_mv,
                    self.use_dominance,
                );
                return (0, INF, false, Some(ph), None);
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
                            let adj = adjust_atk_cap_back_or(board, c.mv, c_cap);
                            for (dst, src) in atk_cap.iter_mut().zip(adj.iter()) {
                                if *src < *dst {
                                    *dst = *src;
                                }
                            }
                        }
                        for k in 0..7 {
                            if cur_atk[k] == 0 {
                                atk_cap[k] = 0;
                            } else {
                                atk_cap[k] = atk_cap[k].max(cur_atk[k]);
                            }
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
                            let def_need = adjust_disproof_hand_and(board, c.mv, c_need);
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
                if c.pn == 0 || c.dn == 0 || c.reprove_blocked || self.path.contains(&c.board.hash)
                {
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

            let child_board = children[best_i].board.clone();
            last_best_mv = Some(children[best_i].mv);
            let prev = (bpn, bdn);
            let (cpn, cdn, chd, cph, cdh) =
                self.search_node(&child_board, !is_or, thpn_c, thdn_c, reprove_avoid);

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
                    } = self.tt.lookup(&sib.board, self.attacker_color, true, true)
                    {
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
                    } = self.tt.lookup(&sib.board, self.attacker_color, false, true)
                    {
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

    fn ordered_or_proof_candidates(&self, board: &Board) -> Vec<Move> {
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
            let child = board.apply(mv);
            if is_mated(&child) {
                mated_cands.push(mv);
                continue;
            }
            if matches!(
                self.tt
                    .lookup(&child, self.attacker_color, false, self.use_dominance),
                LookupHit::Proven { .. }
            ) {
                tt_proven_cands.push(mv);
            }
        }

        let mut out = Vec::with_capacity(1 + mated_cands.len() + tt_proven_cands.len());
        if let Some(hmv) = hint_mv {
            if mated_cands.contains(&hmv) || tt_proven_cands.contains(&hmv) {
                out.push(hmv);
            }
        }
        for mv in mated_cands.into_iter().chain(tt_proven_cands) {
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
        let Some(root_id) =
            self.extract_rec(root, true, &mut dag, &mut memo, &mut on_stack, ctl)?
        else {
            return Ok(None);
        };
        dag.set_root(root_id);
        Ok(Some((dag, root_id)))
    }

    fn extract_rec(
        &mut self,
        board: &Board,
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
                        let child = board.apply(mv);
                        match self.extract_rec(&child, true, dag, memo, on_stack, ctl)? {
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
            for mv in &candidates {
                let child = board.apply(*mv);
                if let Some(cid) = self.extract_rec(&child, false, dag, memo, on_stack, ctl)? {
                    found = Some(dag.add_attack(*mv, cid));
                    break;
                }
            }
            if found.is_none() {
                // Evicted or cyclic TT proof subtree: re-prove avoiding `on_stack`.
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
                        let child = board.apply(mv);
                        if let Some(cid) =
                            self.extract_rec(&child, false, dag, memo, on_stack, ctl)?
                        {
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
