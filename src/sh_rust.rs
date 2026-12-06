//! Phase SH-2 (Way B), SH-4, and SH-5: High-performance pure-Rust port of
//! `shtsume`'s df-pn+ architecture with complete `ProofDag` extraction and
//! independent certification.
//!
//! Core mechanisms (Phase SH-2/SH-4/SH-5):
//! 1. Fixed-memory 8-way associative flat TT (`ShFlatTt`, 32 bytes/slot, zero
//!    per-node heap allocation, zero GC pauses) with attacker hand dominance
//!    (`SUPER_TSUMI` / `INFER_FUDUMI`) and O(1) `current`/`cpn` cycle tracking.
//! 2. Reusable scratch child pool (`child_pool`) + O(k) single-pass selection
//!    (zero per-node `Vec` allocations or sorting).
//! 3. `max + count` aggregation (`proof_number` / `disproof_number`) with
//!    `th_pn - pcnt` / `th_dn - dcnt` child threshold propagation.
//! 4. First-visit shallow probe at OR nodes (`search ? next.pn + 1 : 1`) and
//!    king-distance initial `pn` prior (`max(pn, chebyshev_dist(king, dest))`).
//! 5. Sound delayed interposition collapsing in `bn_search_and` via
//!    `build_delayed_evasions`: redundant drop interpositions stay deferred
//!    with a positive `pn` penalty until all awake evasions are proven, so
//!    `pn == 0` is NEVER returned until 100% of legal evasions are proven.
//! 6. Fast `make_tree` post-pass over the proven TT to discover shorter mates
//!    in milliseconds before `ProofDag` extraction.
//! 7. Phase SH-4: Strictly acyclic `ProofDag` extraction covering 100% of legal
//!    defender evasions, gated by independent `check_proof_dag_for_controlled`
//!    + `verify_proof_dag_covering` + `verify_pv`.

use crate::board::{file_of, rank_of, Board, Move};
use crate::control::{Control, StopReason};
use crate::engine::{EngineConfig, EngineResult, EngineVerdict};
use crate::movegen::{
    checking_moves, checking_moves_into, evasion_moves, evasion_moves_into, is_mated,
};
use crate::piece::{Color, Piece, PieceKind};
use crate::proof::{
    check_proof_dag_for_controlled, verify_proof_dag_covering, BoardCoreKey, ExactBoardKey,
    ProofDag, ProofId, StrictHandEnvelope,
};
use crate::solver::{verify_pv, verify_pv_excl};
use crate::tt_dfpn::{
    adjust_atk_hand_back_or, adjust_packed_hand_forward, extract_disproof_certificate_guided,
    hand_geq, pack_hand, pack_move, unpack_hand, unpack_move, verify_disproof_certificate,
    MAX_HAND,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SH_INF: u16 = i16::MAX as u16; // 32767, matches shtsume INFINATE = SHRT_MAX
const SH_PRE_DISPROOF_MAX: u16 = 1024; // matches shtsume PRE_DISPROOF_MAX for sound GHI dn-inflation serialization
const SH_MAX_DEPTH: u16 = 2000;
const MAX_EXTRACT_DEPTH: usize = 2048;

const FLAG_VALID: u8 = 1 << 0;
const FLAG_IS_OR: u8 = 1 << 1;
const FLAG_CURRENT: u8 = 1 << 2;
const FLAG_GEN_SHIFT: u8 = 3;
const FLAG_GEN_MASK: u8 = 0x1F << FLAG_GEN_SHIFT;

const CLUSTER_WAYS: usize = 8;

static REUSABLE_SH_TT: Mutex<Option<(usize, ShFlatTt)>> = Mutex::new(None);

/// Release the cached `ShFlatTt` buffer (e.g., before allocating Phase S `BoundedTt`).
pub fn clear_reusable_sh_tt() {
    let mut pool = REUSABLE_SH_TT.lock().unwrap_or_else(|e| e.into_inner());
    *pool = None;
}

#[derive(Clone, Copy, Debug)]
struct ShTData {
    pn: u16,
    dn: u16,
    sh: u16,
}

impl ShTData {
    const INIT: Self = Self {
        pn: 1,
        dn: 1,
        sh: 0,
    };
    const TSUMI: Self = Self {
        pn: 0,
        dn: SH_INF,
        sh: 0,
    };
    const FUDUMI: Self = Self {
        pn: SH_INF,
        dn: 0,
        sh: 0,
    };
}

/// Compact 32-byte TT slot (2 slots per 64B cache line, 8 ways = 256B cluster).
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct ShSlot {
    bh1: u64,
    bh2: u64,
    mkey: u32,
    pn: u16,
    dn: u16,
    sh: u16,
    cpn: u16,
    best_mv: u16,
    dp: i8,
    flags: u8,
}

const _: () = assert!(std::mem::size_of::<ShSlot>() == 32);

impl ShSlot {
    #[inline]
    fn valid_for_gen(self, gen_bits: u8) -> bool {
        (self.flags & (FLAG_VALID | FLAG_GEN_MASK)) == (FLAG_VALID | gen_bits)
    }

    #[inline]
    fn is_or(self) -> bool {
        (self.flags & FLAG_IS_OR) != 0
    }

    #[inline]
    fn is_current(self) -> bool {
        (self.flags & FLAG_CURRENT) != 0
    }

    #[inline]
    fn tdata(self) -> ShTData {
        ShTData {
            pn: self.pn,
            dn: self.dn,
            sh: self.sh,
        }
    }
}

type ShCluster = [ShSlot; CLUSTER_WAYS];

struct ShFlatTt {
    clusters: Vec<ShCluster>,
    mask: usize,
    entries: usize,
    gen: u8,
}

impl ShFlatTt {
    fn new(tt_mb: usize) -> Self {
        let cluster_bytes = std::mem::size_of::<ShCluster>(); // 256 bytes
        let target_bytes = tt_mb.max(1).saturating_mul(1024 * 1024);
        let max_clusters = (target_bytes / cluster_bytes).max(1024);
        let mut num_clusters = 1024usize;
        while num_clusters.saturating_mul(2) <= max_clusters {
            num_clusters *= 2;
        }
        Self {
            clusters: vec![[ShSlot::default(); CLUSTER_WAYS]; num_clusters],
            mask: num_clusters - 1,
            entries: 0,
            gen: 1,
        }
    }

    fn reset(&mut self) {
        self.entries = 0;
        self.gen = (self.gen + 1) & 0x1F;
        if self.gen == 0 {
            for c in &mut self.clusters {
                *c = [ShSlot::default(); CLUSTER_WAYS];
            }
            self.gen = 1;
        }
    }

    #[inline]
    fn gen_bits(&self) -> u8 {
        self.gen << FLAG_GEN_SHIFT
    }

    #[inline]
    fn cluster_idx(&self, bh1: u64) -> usize {
        (bh1 as usize) & self.mask
    }

    #[inline]
    fn lookup(
        &self,
        bh1: u64,
        bh2: u64,
        is_or: bool,
        cur_mkey: u32,
        dp: i16,
    ) -> (ShTData, u32, bool, Option<Move>) {
        let cluster = &self.clusters[self.cluster_idx(bh1)];
        let dp_i8 = dp.min(127) as i8;
        let gen_bits = self.gen_bits();

        let mut best_tsumi: Option<ShSlot> = None;
        let mut equal_fudumi: Option<ShSlot> = None;
        let mut equal_unknown: Option<ShSlot> = None;
        let mut tmp_pn: u16 = 1;

        for &s in cluster {
            if !s.valid_for_gen(gen_bits) || s.bh1 != bh1 || s.bh2 != bh2 || s.is_or() != is_or {
                continue;
            }
            if s.mkey == cur_mkey {
                if s.pn == 0 {
                    if best_tsumi.is_none_or(|e| s.sh < e.sh) {
                        best_tsumi = Some(s);
                    }
                } else if s.dn == 0 {
                    equal_fudumi = Some(s);
                } else if equal_unknown.is_none() || s.dp == dp_i8 {
                    equal_unknown = Some(s);
                }
            } else if hand_geq(cur_mkey, s.mkey) {
                // cur_mkey >= s.mkey (SUPER): keep shortest proven `sh` across all matching slots.
                if s.pn == 0 && best_tsumi.is_none_or(|e| s.sh < e.sh) {
                    best_tsumi = Some(s);
                }
            } else if hand_geq(s.mkey, cur_mkey) {
                // cur_mkey <= s.mkey (INFER)
                if s.dn == 0 {
                    return (s.tdata(), s.mkey, true, None);
                } else {
                    tmp_pn = tmp_pn.max(s.pn);
                    if s.is_current() {
                        tmp_pn = tmp_pn.max(s.cpn);
                    }
                }
            }
        }

        if let Some(s) = best_tsumi {
            return (s.tdata(), s.mkey, true, unpack_move(s.best_mv));
        }
        if let Some(s) = equal_fudumi {
            return (s.tdata(), s.mkey, true, None);
        }
        if let Some(s) = equal_unknown {
            if s.is_current() {
                return (
                    ShTData {
                        pn: s.cpn.max(1),
                        dn: 1,
                        sh: 0,
                    },
                    cur_mkey,
                    true,
                    unpack_move(s.best_mv),
                );
            }
            return (s.tdata(), cur_mkey, s.dp == dp_i8, unpack_move(s.best_mv));
        }

        (
            ShTData {
                pn: tmp_pn,
                dn: 1,
                sh: 0,
            },
            cur_mkey,
            false,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn store(
        &mut self,
        bh1: u64,
        bh2: u64,
        is_or: bool,
        mkey: u32,
        tdata: ShTData,
        best_mv: Option<Move>,
        dp: i16,
    ) {
        let gen_bits = self.gen_bits();
        let ci = self.cluster_idx(bh1);
        let cluster = &mut self.clusters[ci];
        let packed_mv = pack_move(best_mv);
        let is_term = tdata.pn == 0 || tdata.dn == 0;
        let dp_i8 = if is_term { -1 } else { dp.min(127) as i8 };
        let base_flags = FLAG_VALID | gen_bits | if is_or { FLAG_IS_OR } else { 0 };

        let mut empty_slot: Option<usize> = None;
        let mut worst_slot: Option<usize> = None;
        let mut worst_score: u32 = u32::MAX;

        for (i, s) in cluster.iter_mut().enumerate() {
            if !s.valid_for_gen(gen_bits) {
                if empty_slot.is_none() {
                    empty_slot = Some(i);
                }
                continue;
            }
            if s.bh1 == bh1 && s.bh2 == bh2 && s.is_or() == is_or {
                if s.mkey == mkey {
                    // Never overwrite a proven/disproven terminal with non-terminal.
                    if (s.pn == 0 && tdata.pn > 0) || (s.dn == 0 && tdata.dn > 0) {
                        return;
                    }
                    // For proven mates, keep the shorter `sh` (and preserve best_mv).
                    if s.pn == 0 && tdata.pn == 0 {
                        if tdata.sh < s.sh {
                            s.sh = tdata.sh;
                            if packed_mv != 0 {
                                s.best_mv = packed_mv;
                            }
                        } else if s.best_mv == 0 && packed_mv != 0 {
                            s.best_mv = packed_mv;
                        }
                        return;
                    }
                    s.pn = tdata.pn;
                    s.dn = tdata.dn;
                    s.sh = tdata.sh;
                    s.dp = dp_i8;
                    if packed_mv != 0 {
                        s.best_mv = packed_mv;
                    }
                    return;
                }
                // Dominated proof/disproof replacement within the same position.
                if tdata.pn == 0 && !s.is_current() && hand_geq(s.mkey, mkey) {
                    s.mkey = mkey;
                    s.pn = 0;
                    s.dn = SH_INF;
                    s.sh = tdata.sh;
                    s.dp = -1;
                    if packed_mv != 0 {
                        s.best_mv = packed_mv;
                    }
                    return;
                }
                if tdata.dn == 0 && !s.is_current() && hand_geq(mkey, s.mkey) {
                    s.mkey = mkey;
                    s.pn = SH_INF;
                    s.dn = 0;
                    s.sh = tdata.sh;
                    s.dp = -1;
                    s.best_mv = 0;
                    return;
                }
            }
            if !s.is_current() {
                // Prefer evicting non-terminal entries with smallest pn+dn first.
                let term_bias: u32 = if s.pn == 0 {
                    2 << 20
                } else if s.dn == 0 {
                    1 << 20
                } else {
                    0
                };
                let score = term_bias | (u32::from(s.pn) + u32::from(s.dn));
                if score < worst_score {
                    worst_score = score;
                    worst_slot = Some(i);
                }
            }
        }

        let target = if let Some(slot) = empty_slot {
            self.entries += 1;
            slot
        } else if let Some(slot) = worst_slot {
            slot
        } else {
            return;
        };

        cluster[target] = ShSlot {
            bh1,
            bh2,
            mkey,
            pn: tdata.pn,
            dn: tdata.dn,
            sh: tdata.sh,
            cpn: 0,
            best_mv: packed_mv,
            dp: dp_i8,
            flags: base_flags,
        };
    }

    #[inline]
    fn set_current(
        &mut self,
        bh1: u64,
        bh2: u64,
        is_or: bool,
        mkey: u32,
        cpn: u16,
        dp: i16,
    ) -> Option<(usize, usize)> {
        let gen_bits = self.gen_bits();
        let ci = self.cluster_idx(bh1);
        let cluster = &mut self.clusters[ci];
        let mut empty_slot: Option<usize> = None;
        let mut worst_slot: Option<usize> = None;
        let mut worst_score: u32 = u32::MAX;

        for (i, s) in cluster.iter_mut().enumerate() {
            if !s.valid_for_gen(gen_bits) {
                if empty_slot.is_none() {
                    empty_slot = Some(i);
                }
                continue;
            }
            if s.bh1 == bh1 && s.bh2 == bh2 && s.is_or() == is_or && s.mkey == mkey {
                s.flags |= FLAG_CURRENT;
                s.cpn = cpn;
                return Some((ci, i));
            }
            if !s.is_current() && s.pn != 0 && s.dn != 0 {
                let score = u32::from(s.pn) + u32::from(s.dn);
                if score < worst_score {
                    worst_score = score;
                    worst_slot = Some(i);
                }
            }
        }

        let target = if let Some(slot) = empty_slot {
            self.entries += 1;
            slot
        } else {
            worst_slot?
        };

        cluster[target] = ShSlot {
            bh1,
            bh2,
            mkey,
            pn: 1,
            dn: 1,
            sh: 0,
            cpn,
            best_mv: 0,
            dp: dp.min(127) as i8,
            flags: FLAG_VALID | gen_bits | FLAG_CURRENT | if is_or { FLAG_IS_OR } else { 0 },
        };
        Some((ci, target))
    }

    #[inline]
    fn clear_current(&mut self, coord: Option<(usize, usize)>) {
        if let Some((ci, wi)) = coord {
            self.clusters[ci][wi].flags &= !FLAG_CURRENT;
        }
    }
}

#[derive(Clone, Copy)]
struct ShChild {
    mv: Move,
    captured: Option<crate::piece::Piece>,
    tdata: ShTData,
    mkey: u32,
    search: bool,
    dist: u16,
    hd: bool,
}

#[inline]
fn chebyshev_dist(a: u8, b: u8) -> u16 {
    let df = (file_of(a) - file_of(b)).unsigned_abs() as u16;
    let dr = (rank_of(a) - rank_of(b)).unsigned_abs() as u16;
    df.max(dr)
}

#[inline]
fn drop_piece_priority(k: PieceKind) -> u8 {
    match k {
        PieceKind::Pawn => 0,
        PieceKind::Lance => 1,
        PieceKind::Knight => 2,
        PieceKind::Silver => 3,
        PieceKind::Gold => 4,
        PieceKind::Bishop => 5,
        PieceKind::Rook => 6,
        _ => 7,
    }
}

#[inline]
fn or_child_better(a: &ShChild, b: &ShChild) -> bool {
    // shtsume OR priority: pn asc, sh asc, dn desc, dist asc
    if a.tdata.pn != b.tdata.pn {
        return a.tdata.pn < b.tdata.pn;
    }
    if a.tdata.sh != b.tdata.sh {
        return a.tdata.sh < b.tdata.sh;
    }
    if a.tdata.dn != b.tdata.dn {
        return a.tdata.dn > b.tdata.dn;
    }
    a.dist < b.dist
}

#[inline]
fn and_child_better(a: &ShChild, b: &ShChild) -> bool {
    // shtsume AND priority: dn asc, pn desc, sh desc
    if a.tdata.dn != b.tdata.dn {
        return a.tdata.dn < b.tdata.dn;
    }
    if a.tdata.pn != b.tdata.pn {
        return a.tdata.pn > b.tdata.pn;
    }
    a.tdata.sh > b.tdata.sh
}

/// Sound attacker proof-hand at a checkmated AND leaf (mirrors `shtsume::proof_koma`):
/// any piece kind the defender currently lacks (`cur_def[k] == 0`) must retain
/// `cur_atk[k]` in the proof hand so a later `SUPER_TSUMI` lookup with fewer attacker
/// pieces (and therefore a defender piece available to interpose) cannot falsely hit.
#[inline]
fn proof_hand_at_mated(board: &Board, attacker: Color) -> [u8; 7] {
    let cur_atk = board.hand(attacker);
    let cur_def = board.hand(attacker.opp());
    let mut need = [0u8; 7];
    for k in 0..7 {
        if cur_def[k] == 0 {
            need[k] = cur_atk[k];
        }
    }
    need
}

/// Sound attacker proof-hand clamping at a proven AND node (mirrors `shtsume::proof_koma_and`):
/// if the defender currently lacks piece kind `k`, require `atk_need[k] = cur_atk[k]` so
/// `SUPER_TSUMI` never matches a position where the defender gained a new interposition piece.
#[inline]
fn clamp_proof_hand_for_def_zero(board: &Board, attacker: Color, atk_need: &mut [u8; 7]) {
    let cur_atk = board.hand(attacker);
    let cur_def = board.hand(attacker.opp());
    for k in 0..7 {
        if cur_def[k] == 0 {
            atk_need[k] = cur_atk[k];
        }
    }
}

pub(crate) struct ShRustSolver {
    tt: ShFlatTt,
    attacker: Color,
    nodes: u64,
    visit_budget: u64,
    deadline: Option<Instant>,
    stop: Option<Arc<AtomicBool>>,
    aborted: bool,
    path: Vec<u64>,
    path_cnt: [u16; 256],
    child_pool: Vec<ShChild>,
    scratch_a: Vec<Move>,
    scratch_b: Vec<Move>,
    deferred_pool: Vec<Move>,
}

impl ShRustSolver {
    #[cfg(feature = "sh-native")]
    pub(crate) fn with_deadline(
        attacker: Color,
        tt_mb: usize,
        visit_budget: u64,
        deadline: Option<Instant>,
    ) -> Self {
        Self {
            tt: ShFlatTt::new(tt_mb),
            attacker,
            nodes: 0,
            visit_budget,
            deadline,
            stop: None,
            aborted: false,
            path: Vec::with_capacity(256),
            path_cnt: [0; 256],
            child_pool: Vec::with_capacity(4096),
            scratch_a: Vec::with_capacity(128),
            scratch_b: Vec::with_capacity(128),
            deferred_pool: Vec::with_capacity(1024),
        }
    }

    #[inline]
    fn path_push(&mut self, h: u64) {
        self.path.push(h);
        self.path_cnt[(h as usize) & 255] = self.path_cnt[(h as usize) & 255].saturating_add(1);
    }

    #[inline]
    fn path_pop(&mut self) {
        if let Some(h) = self.path.pop() {
            self.path_cnt[(h as usize) & 255] = self.path_cnt[(h as usize) & 255].saturating_sub(1);
        }
    }

    #[inline]
    fn path_contains(&self, h: u64) -> bool {
        self.path_cnt[(h as usize) & 255] != 0 && self.path.contains(&h)
    }

    #[inline]
    fn check_abort(&mut self) -> bool {
        if self.aborted {
            return true;
        }
        if self.nodes >= self.visit_budget {
            self.aborted = true;
            return true;
        }
        if (self.nodes & 255) == 0 {
            if let Some(ref flag) = self.stop {
                if flag.load(Ordering::Relaxed) {
                    self.aborted = true;
                    return true;
                }
            }
            if let Some(dl) = self.deadline {
                if Instant::now() >= dl {
                    self.aborted = true;
                    return true;
                }
            }
        }
        false
    }

    #[inline]
    fn init_and_child(
        &self,
        board: &mut Board,
        mv: Move,
        cur_mkey: u32,
        depth: u16,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> ShChild {
        if let Some(avoid) = reprove_avoid {
            let captured = if mv.from.is_some() {
                board.squares[mv.to as usize]
            } else {
                None
            };
            let undo = board.make_move(mv);
            let child_hash = board.hash;
            let avoid_hit = avoid.contains(&ExactBoardKey::from_board(board));
            let (tdata, mkey, search, hd) = if self.path_contains(child_hash) || avoid_hit {
                (ShTData::FUDUMI, cur_mkey, true, true)
            } else {
                let (td, mk, s, _) = self.tt.lookup(
                    board.board_hash,
                    board.board_hash2,
                    true,
                    cur_mkey,
                    (depth + 1) as i16,
                );
                (td, mk, s, false)
            };
            board.unmake_move(mv, undo);
            return ShChild {
                mv,
                captured,
                tdata,
                mkey,
                search,
                dist: 0,
                hd,
            };
        }
        // Hot path (shtsume `sdata_key_forward` equivalent): zero board mutation.
        // Defender moves never change the attacker's hand (`cur_mkey`).
        let (child_hash, child_bh1, child_bh2, captured) = board.peek_move_hashes(mv);
        let (tdata, mkey, search, hd) = if self.path_contains(child_hash) {
            (ShTData::FUDUMI, cur_mkey, true, true)
        } else {
            let (td, mk, s, _) =
                self.tt
                    .lookup(child_bh1, child_bh2, true, cur_mkey, (depth + 1) as i16);
            (td, mk, s, false)
        };
        ShChild {
            mv,
            captured,
            tdata,
            mkey,
            search,
            dist: 0,
            hd,
        }
    }

    fn bn_search_or(
        &mut self,
        board: &mut Board,
        th: ShTData,
        depth: u16,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> (ShTData, u32, bool) {
        self.nodes += 1;
        if self.check_abort() || depth >= SH_MAX_DEPTH {
            return (ShTData::INIT, pack_hand(board.hand(self.attacker)), false);
        }

        let cur_mkey = pack_hand(board.hand(self.attacker));
        checking_moves_into(board, &mut self.scratch_a);
        if self.scratch_a.is_empty() {
            let dp_mkey = pack_hand(&MAX_HAND);
            if reprove_avoid.is_none() {
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    true,
                    cur_mkey,
                    ShTData::FUDUMI,
                    None,
                    depth as i16,
                );
            }
            return (ShTData::FUDUMI, dp_mkey, false);
        }

        let enemy_king = board.king_sq(self.attacker.opp());
        let start = self.child_pool.len();
        let n_moves = self.scratch_a.len();
        for i in 0..n_moves {
            let mv = self.scratch_a[i];
            let (captured, mut tdata, mkey, search, hd) = if let Some(avoid) = reprove_avoid {
                let cap = if mv.from.is_some() {
                    board.squares[mv.to as usize]
                } else {
                    None
                };
                let undo = board.make_move(mv);
                let child_hash = board.hash;
                let child_mkey = pack_hand(board.hand(self.attacker));
                let avoid_hit = avoid.contains(&ExactBoardKey::from_board(board));
                let res = if self.path_contains(child_hash) || avoid_hit {
                    (ShTData::FUDUMI, child_mkey, true, true)
                } else {
                    let (td, mk, s, _) = self.tt.lookup(
                        board.board_hash,
                        board.board_hash2,
                        false,
                        child_mkey,
                        (depth + 1) as i16,
                    );
                    (td, mk, s, false)
                };
                board.unmake_move(mv, undo);
                (cap, res.0, res.1, res.2, res.3)
            } else {
                let (child_hash, child_bh1, child_bh2, cap) = board.peek_move_hashes(mv);
                let child_mkey = adjust_packed_hand_forward(cur_mkey, mv, cap);
                let res = if self.path_contains(child_hash) {
                    (ShTData::FUDUMI, child_mkey, true, true)
                } else {
                    let (td, mk, s, _) =
                        self.tt
                            .lookup(child_bh1, child_bh2, false, child_mkey, (depth + 1) as i16);
                    (td, mk, s, false)
                };
                (cap, res.0, res.1, res.2, res.3)
            };

            let dist = enemy_king
                .map_or(1, |ksq| chebyshev_dist(ksq, mv.to))
                .max(1);
            if !search && tdata.pn > 0 && tdata.dn > 0 {
                tdata.pn = tdata.pn.max(dist);
            }
            self.child_pool.push(ShChild {
                mv,
                captured,
                tdata,
                mkey,
                search,
                dist,
                hd,
            });
        }
        let end = self.child_pool.len();
        let count = end - start;

        let bh1 = board.board_hash;
        let bh2 = board.board_hash2;
        self.path_push(board.hash);

        let result = loop {
            // Single O(k) pass: best child, second-smallest pn, disproof_number, any_hd.
            let children = &self.child_pool[start..end];
            let mut best_i = 0usize;
            let mut wdn = 0u16;
            let mut live_dn = 0u16;
            let mut has_mate = false;
            let mut any_hd = false;

            for (i, c) in children.iter().enumerate() {
                if i > 0 && or_child_better(c, &children[best_i]) {
                    best_i = i;
                }
                if c.tdata.pn == 0 && c.tdata.dn == SH_INF {
                    has_mate = true;
                } else if c.tdata.dn > 0 {
                    live_dn += 1;
                    if c.tdata.dn > wdn {
                        wdn = c.tdata.dn;
                    }
                }
                any_hd |= c.hd;
            }

            let best = children[best_i];
            let (dn_agg, dcnt) = if depth == 0 {
                (best.tdata.dn, 0)
            } else if has_mate {
                (SH_INF, 0)
            } else if live_dn == 0 {
                (0, 0)
            } else {
                let dcnt = live_dn - 1;
                (wdn.saturating_add(dcnt).min(SH_INF - 1), dcnt)
            };

            let cur_td = ShTData {
                pn: best.tdata.pn,
                dn: dn_agg,
                sh: best.tdata.sh.saturating_add(1),
            };

            if cur_td.pn >= th.pn || cur_td.dn >= th.dn || cur_td.sh >= th.sh || self.aborted {
                if self.aborted {
                    break (cur_td, cur_mkey, any_hd);
                }
                if cur_td.pn == 0 {
                    let child_need = unpack_hand(best.mkey);
                    let need = adjust_atk_hand_back_or(best.mv, best.captured, child_need);
                    let pk = pack_hand(&need);
                    self.tt
                        .store(bh1, bh2, true, pk, cur_td, Some(best.mv), depth as i16);
                    break (cur_td, pk, false);
                } else if cur_td.dn == 0 {
                    if !any_hd && reprove_avoid.is_none() {
                        self.tt
                            .store(bh1, bh2, true, cur_mkey, cur_td, None, depth as i16);
                    }
                    break (cur_td, cur_mkey, any_hd);
                } else {
                    if reprove_avoid.is_none() {
                        self.tt.store(
                            bh1,
                            bh2,
                            true,
                            cur_mkey,
                            cur_td,
                            Some(best.mv),
                            depth as i16,
                        );
                    }
                    break (cur_td, cur_mkey, any_hd);
                }
            }

            let c_th = if count > 1 {
                let mut next_pn = SH_INF;
                for (i, c) in children.iter().enumerate() {
                    if i != best_i && c.tdata.pn < next_pn {
                        next_pn = c.tdata.pn;
                    }
                }
                let c_pn = th.pn.min(if best.search {
                    next_pn.saturating_add(1).min(SH_INF)
                } else {
                    1
                });
                let c_dn = if th.dn >= SH_INF - 1 {
                    SH_INF - 1
                } else if depth > 0 {
                    th.dn.saturating_sub(dcnt).max(1)
                } else {
                    th.dn
                };
                ShTData {
                    pn: c_pn.max(1),
                    dn: c_dn,
                    sh: th.sh.saturating_sub(1),
                }
            } else {
                ShTData {
                    pn: th.pn,
                    dn: th.dn,
                    sh: th.sh.saturating_sub(1),
                }
            };

            let abs_idx = start + best_i;
            self.child_pool[abs_idx].search = true;
            let mv = self.child_pool[abs_idx].mv;
            let cur_coord = self
                .tt
                .set_current(bh1, bh2, true, cur_mkey, c_th.pn, depth as i16);

            let undo = board.make_move(mv);
            let (res_td, res_mk, res_hd) =
                self.bn_search_and(board, c_th, depth + 1, reprove_avoid);
            board.unmake_move(mv, undo);

            self.tt.clear_current(cur_coord);

            self.child_pool[abs_idx].tdata = res_td;
            self.child_pool[abs_idx].mkey = res_mk;
            self.child_pool[abs_idx].hd = res_hd;
        };

        self.path_pop();
        self.child_pool.truncate(start);
        result
    }

    fn bn_search_and(
        &mut self,
        board: &mut Board,
        th: ShTData,
        depth: u16,
        reprove_avoid: Option<&HashSet<ExactBoardKey>>,
    ) -> (ShTData, u32, bool) {
        self.nodes += 1;
        if self.check_abort() || depth >= SH_MAX_DEPTH {
            return (ShTData::INIT, pack_hand(board.hand(self.attacker)), false);
        }

        let cur_mkey = pack_hand(board.hand(self.attacker));
        evasion_moves_into(board, &mut self.scratch_a, &mut self.scratch_b);
        if self.scratch_a.is_empty() && self.scratch_b.is_empty() {
            let mated_mk = pack_hand(&proof_hand_at_mated(board, self.attacker));
            self.tt.store(
                board.board_hash,
                board.board_hash2,
                false,
                mated_mk,
                ShTData::TSUMI,
                None,
                depth as i16,
            );
            return (ShTData::TSUMI, mated_mk, false);
        }

        // Phase SH-5b: Sound zero-allocation delayed interposition collapsing.
        // Eager evasions are initialized directly into `child_pool`; deferred
        // drops are appended to `deferred_pool[def_start..def_end]` and awakened
        // on demand so `pn == 0` is NEVER returned until 100% of legal evasions
        // are awakened and proven.
        let def_start = self.deferred_pool.len();
        let start = self.child_pool.len();
        if self.scratch_b.len() <= 1 {
            let n_a = self.scratch_a.len();
            for i in 0..n_a {
                let mv = self.scratch_a[i];
                let child = self.init_and_child(board, mv, cur_mkey, depth, reprove_avoid);
                self.child_pool.push(child);
            }
            if let Some(&mv) = self.scratch_b.first() {
                let child = self.init_and_child(board, mv, cur_mkey, depth, reprove_avoid);
                self.child_pool.push(child);
            }
        } else {
            let king_sq = board.king_sq(board.turn);
            let mut best_drop: [Option<(u8, usize)>; 81] = [None; 81];
            let mut drop_squares: [u8; 9] = [0; 9];
            let mut n_drop_sq = 0usize;
            let mut is_rep = [false; 128];

            let n_a = self.scratch_a.len();
            for i in 0..n_a {
                let mv = self.scratch_a[i];
                let child = self.init_and_child(board, mv, cur_mkey, depth, reprove_avoid);
                self.child_pool.push(child);
            }
            let n_b = self.scratch_b.len();
            for i in 0..n_b {
                let mv = self.scratch_b[i];
                if mv.from.is_some() {
                    let child = self.init_and_child(board, mv, cur_mkey, depth, reprove_avoid);
                    self.child_pool.push(child);
                    if i < is_rep.len() {
                        is_rep[i] = true;
                    }
                } else {
                    let sq = mv.to as usize;
                    let prio = mv.drop_kind.map_or(7u8, drop_piece_priority);
                    match best_drop[sq] {
                        None => {
                            best_drop[sq] = Some((prio, i));
                            if n_drop_sq < drop_squares.len() {
                                drop_squares[n_drop_sq] = mv.to;
                                n_drop_sq += 1;
                            }
                        }
                        Some((bp, _)) if prio < bp => {
                            best_drop[sq] = Some((prio, i));
                        }
                        _ => {}
                    }
                }
            }
            let sqs = &mut drop_squares[..n_drop_sq];
            if let Some(ksq) = king_sq {
                sqs.sort_unstable_by_key(|&sq| chebyshev_dist(ksq, sq));
            }
            let eager_sq_count = if n_drop_sq >= 3 { 1 } else { n_drop_sq };
            for &sq in &sqs[..eager_sq_count] {
                if let Some((_, idx)) = best_drop[sq as usize] {
                    let mv = self.scratch_b[idx];
                    let child = self.init_and_child(board, mv, cur_mkey, depth, reprove_avoid);
                    self.child_pool.push(child);
                    if idx < is_rep.len() {
                        is_rep[idx] = true;
                    }
                }
            }
            for &sq in &sqs[eager_sq_count..] {
                if let Some((_, idx)) = best_drop[sq as usize] {
                    self.deferred_pool.push(self.scratch_b[idx]);
                    if idx < is_rep.len() {
                        is_rep[idx] = true;
                    }
                }
            }
            for i in 0..n_b {
                if i >= is_rep.len() || !is_rep[i] {
                    self.deferred_pool.push(self.scratch_b[i]);
                }
            }
        }
        let mut def_end = self.deferred_pool.len();
        let mut def_cursor = def_start;
        let total_moves = (self.child_pool.len() - start) + (def_end - def_start);

        let bh1 = board.board_hash;
        let bh2 = board.board_hash2;
        self.path_push(board.hash);

        let result = loop {
            let end = self.child_pool.len();
            let awake = end - start;
            let deferred_remaining = def_end - def_cursor;

            let children = &self.child_pool[start..end];
            let mut best_i = 0usize;
            let mut wpn = 0u16;
            let mut live_pn = 0u16;
            let mut has_nomate = false;
            let mut max_sh = 0u16;
            let mut any_hd = false;

            for (i, c) in children.iter().enumerate() {
                if i > 0 && and_child_better(c, &children[best_i]) {
                    best_i = i;
                }
                if c.tdata.dn == 0 && c.tdata.pn == SH_INF {
                    has_nomate = true;
                } else if c.tdata.pn > 0 {
                    live_pn += 1;
                    if c.tdata.pn > wpn {
                        wpn = c.tdata.pn;
                    }
                }
                if c.tdata.sh > max_sh {
                    max_sh = c.tdata.sh;
                }
                any_hd |= c.hd;
            }

            // If all currently awake children are proven (`pn == 0`) while
            // deferred interpositions remain, awaken deferred moves (stopping at
            // the first unproven one; TT proof-hand dominance resolves most in O(1)).
            if !has_nomate && live_pn == 0 && deferred_remaining > 0 {
                while def_cursor < def_end {
                    let mv = self.deferred_pool[def_cursor];
                    def_cursor += 1;
                    let child = self.init_and_child(board, mv, cur_mkey, depth, reprove_avoid);
                    let proven_immediately = child.tdata.pn == 0;
                    self.child_pool.push(child);
                    if !proven_immediately {
                        break;
                    }
                }
                continue;
            }

            // Sound GHI dn-inflation serialization (mirrors shtsume's PRE_DISPROOF_MAX
            // collapsing): when multiple unproven evasions ping-pong and inflate `dn`,
            // defer the 2nd-best unproven evasion to `deferred_pool` so `best` is driven
            // to completion first. The deferred evasion is guaranteed to be awakened and
            // proven before `pn == 0` can ever be returned.
            if !has_nomate
                && live_pn >= 2
                && children[best_i].tdata.pn > 0
                && children[best_i].tdata.dn > SH_PRE_DISPROOF_MAX
            {
                let mut sec_i: Option<usize> = None;
                for (i, c) in children.iter().enumerate() {
                    if i != best_i
                        && c.tdata.pn > 0
                        && c.tdata.dn > 0
                        && sec_i.is_none_or(|si| and_child_better(c, &children[si]))
                    {
                        sec_i = Some(i);
                    }
                }
                if let Some(si) = sec_i {
                    let deferred_mv = self.child_pool.swap_remove(start + si).mv;
                    self.deferred_pool.push(deferred_mv);
                    def_end = self.deferred_pool.len();
                    continue;
                }
            }

            let best = children[best_i];
            let defer_pen: u16 = 0;
            let (pn_agg, pcnt) = if has_nomate {
                (SH_INF, 0)
            } else if live_pn == 0 {
                // deferred_remaining == 0 is guaranteed by the awakening branch above.
                (0, 0)
            } else {
                let pcnt = live_pn - 1;
                (wpn.saturating_add(pcnt).min(SH_INF - 1), pcnt)
            };

            let cur_td = ShTData {
                pn: pn_agg,
                dn: best.tdata.dn,
                sh: if pn_agg == 0 {
                    max_sh.saturating_add(1)
                } else {
                    best.tdata.sh.saturating_add(1)
                },
            };

            if cur_td.pn >= th.pn || cur_td.dn >= th.dn || cur_td.sh >= th.sh || self.aborted {
                if self.aborted {
                    break (cur_td, cur_mkey, any_hd);
                }
                if cur_td.pn == 0 {
                    debug_assert_eq!(awake, total_moves);
                    let mut atk_need = [0u8; 7];
                    for c in children {
                        let need = unpack_hand(c.mkey);
                        for (dst, src) in atk_need.iter_mut().zip(need.iter()) {
                            if *src > *dst {
                                *dst = *src;
                            }
                        }
                    }
                    clamp_proof_hand_for_def_zero(board, self.attacker, &mut atk_need);
                    let pk = pack_hand(&atk_need);
                    self.tt
                        .store(bh1, bh2, false, pk, cur_td, None, depth as i16);
                    break (cur_td, pk, false);
                } else if cur_td.dn == 0 {
                    if !best.hd && reprove_avoid.is_none() {
                        self.tt
                            .store(bh1, bh2, false, cur_mkey, cur_td, None, depth as i16);
                    }
                    break (cur_td, cur_mkey, best.hd);
                } else {
                    if reprove_avoid.is_none() {
                        self.tt
                            .store(bh1, bh2, false, cur_mkey, cur_td, None, depth as i16);
                    }
                    break (cur_td, cur_mkey, any_hd);
                }
            }

            let c_th = if awake > 1 {
                let mut next_dn = SH_INF;
                for (i, c) in children.iter().enumerate() {
                    if i != best_i && c.tdata.dn < next_dn {
                        next_dn = c.tdata.dn;
                    }
                }
                let c_dn = th.dn.min(next_dn.saturating_add(1).min(SH_INF));
                let c_pn = th.pn.saturating_sub(pcnt).max(1);
                ShTData {
                    pn: c_pn,
                    dn: c_dn.max(1),
                    sh: th.sh.saturating_sub(1),
                }
            } else {
                ShTData {
                    pn: th.pn.saturating_sub(defer_pen).max(1),
                    dn: th.dn,
                    sh: th.sh.saturating_sub(1),
                }
            };

            let abs_idx = start + best_i;
            let mv = self.child_pool[abs_idx].mv;
            let cur_coord = self
                .tt
                .set_current(bh1, bh2, false, cur_mkey, c_th.pn, depth as i16);

            let undo = board.make_move(mv);
            let (res_td, res_mk, res_hd) = self.bn_search_or(board, c_th, depth + 1, reprove_avoid);
            board.unmake_move(mv, undo);

            self.tt.clear_current(cur_coord);

            self.child_pool[abs_idx].tdata = res_td;
            self.child_pool[abs_idx].mkey = res_mk;
            self.child_pool[abs_idx].hd = res_hd;
        };

        self.path_pop();
        self.child_pool.truncate(start);
        self.deferred_pool.truncate(def_start);
        result
    }

    /// Phase SH-5: Fast `shtsume`-style `make_tree` post-pass over the proven
    /// TT. Probes unproven sibling checks with a tiny `pn` cap (`PROBE_PN = 4`)
    /// to discover shorter mates in milliseconds before `ProofDag` extraction.
    fn make_tree(&mut self, root: &Board, initial_sh: u16) {
        const MAKE_TREE_BUDGET: u64 = 40_000;
        const MAKE_TREE_MAX_DEPTH: u16 = 64;

        let saved_budget = self.visit_budget;
        let saved_aborted = self.aborted;
        self.visit_budget = self.nodes.saturating_add(MAKE_TREE_BUDGET);
        self.aborted = false;

        let mut visited: HashSet<u64> = HashSet::with_capacity(512);
        let mut work = root.clone();
        let _ = self.make_tree_or(&mut work, 0, initial_sh, MAKE_TREE_MAX_DEPTH, &mut visited);

        self.visit_budget = saved_budget;
        self.aborted = saved_aborted;
    }

    fn make_tree_or(
        &mut self,
        board: &mut Board,
        depth: u16,
        sh_cap: u16,
        max_depth: u16,
        visited: &mut HashSet<u64>,
    ) -> Option<(u16, u32, Move)> {
        const PROBE_PN: u16 = 64;

        if self.check_abort() || depth >= max_depth || !visited.insert(board.hash) {
            return None;
        }
        let checks = checking_moves(board);
        if checks.is_empty() {
            return None;
        }

        // Fast 1-ply mate scan first.
        for &mv in &checks {
            let undo = board.make_move(mv);
            let mated = is_mated(board);
            let child_need = if mated {
                proof_hand_at_mated(board, self.attacker)
            } else {
                [0u8; 7]
            };
            board.unmake_move(mv, undo);
            if mated {
                let need = adjust_atk_hand_back_or(
                    mv,
                    if mv.from.is_some() {
                        board.squares[mv.to as usize]
                    } else {
                        None
                    },
                    child_need,
                );
                let pk = pack_hand(&need);
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    true,
                    pk,
                    ShTData {
                        pn: 0,
                        dn: SH_INF,
                        sh: 1,
                    },
                    Some(mv),
                    depth as i16,
                );
                return Some((1, pk, mv));
            }
        }

        let mut best: Option<(u16, u32, Move, Option<crate::piece::Piece>)> = None;
        let mut limit_sh = sh_cap;

        // Probe closer checks (near enemy king) first so a deep non-mating far
        // check cannot starve shorter mates of `make_tree` budget.
        let enemy_king = board.king_sq(self.attacker.opp());
        let mut ordered_checks = checks;
        if let Some(ksq) = enemy_king {
            ordered_checks.sort_by_key(|&mv| (chebyshev_dist(ksq, mv.to), mv.from.is_some()));
        }
        const PER_MOVE_PROBE_BUDGET: u64 = 2_000;

        for mv in ordered_checks {
            if self.check_abort() {
                break;
            }
            let captured = if mv.from.is_some() {
                board.squares[mv.to as usize]
            } else {
                None
            };
            let undo = board.make_move(mv);
            let child_mk = pack_hand(board.hand(self.attacker));
            let (mut td, mut mk, searched, _) = self.tt.lookup(
                board.board_hash,
                board.board_hash2,
                false,
                child_mk,
                (depth + 1) as i16,
            );
            if td.pn > 0 && td.dn > 0 && (!searched || td.pn <= PROBE_PN) && limit_sh > 1 {
                let saved_budget = self.visit_budget;
                let saved_aborted = self.aborted;
                self.visit_budget =
                    saved_budget.min(self.nodes.saturating_add(PER_MOVE_PROBE_BUDGET));
                let probe_th = ShTData {
                    pn: PROBE_PN,
                    dn: SH_INF - 1,
                    sh: limit_sh.saturating_sub(1),
                };
                let (ptd, pmk, _) = self.bn_search_and(board, probe_th, depth + 1, None);
                self.visit_budget = saved_budget;
                // Only propagate abort if outer budget/deadline was actually hit.
                self.aborted = saved_aborted || self.nodes >= saved_budget;
                td = ptd;
                mk = pmk;
            }
            board.unmake_move(mv, undo);

            if td.pn == 0 {
                let cand_sh = td.sh.saturating_add(1);
                if best.is_none_or(|(bsh, _, _, _)| cand_sh < bsh) {
                    best = Some((cand_sh, mk, mv, captured));
                    if cand_sh < limit_sh {
                        limit_sh = cand_sh;
                    }
                }
            }
        }

        let (mut best_sh, mut best_child_mk, best_mv, best_cap) = best?;
        if best_sh > 1 && depth + 1 < max_depth && !self.aborted {
            let undo = board.make_move(best_mv);
            if let Some((refined_sh, refined_mk)) =
                self.make_tree_and(board, depth + 1, best_sh - 1, max_depth, visited)
            {
                if refined_sh.saturating_add(1) <= best_sh {
                    best_sh = refined_sh.saturating_add(1);
                    best_child_mk = refined_mk;
                }
            }
            board.unmake_move(best_mv, undo);
        }

        let need = adjust_atk_hand_back_or(best_mv, best_cap, unpack_hand(best_child_mk));
        let pk = pack_hand(&need);
        self.tt.store(
            board.board_hash,
            board.board_hash2,
            true,
            pk,
            ShTData {
                pn: 0,
                dn: SH_INF,
                sh: best_sh,
            },
            Some(best_mv),
            depth as i16,
        );
        Some((best_sh, pk, best_mv))
    }

    fn make_tree_and(
        &mut self,
        board: &mut Board,
        depth: u16,
        sh_cap: u16,
        max_depth: u16,
        visited: &mut HashSet<u64>,
    ) -> Option<(u16, u32)> {
        if self.check_abort() || depth >= max_depth || !visited.insert(board.hash) {
            return None;
        }
        let (mut evs, inter) = evasion_moves(board);
        evs.extend(inter);
        if evs.is_empty() {
            let mated_mk = pack_hand(&proof_hand_at_mated(board, self.attacker));
            return Some((0, mated_mk));
        }

        let mut max_sh = 0u16;
        let mut atk_need = [0u8; 7];
        for mv in evs {
            if self.check_abort() {
                return None;
            }
            let undo = board.make_move(mv);
            let child_mk = pack_hand(board.hand(self.attacker));
            let (td, mk, _, _) = self.tt.lookup(
                board.board_hash,
                board.board_hash2,
                true,
                child_mk,
                (depth + 1) as i16,
            );
            let (sub_sh, sub_mk) = if td.pn == 0 {
                if td.sh > 1 && depth + 1 < max_depth {
                    if let Some((rsh, rmk, _)) =
                        self.make_tree_or(board, depth + 1, td.sh.min(sh_cap), max_depth, visited)
                    {
                        (rsh.min(td.sh), rmk)
                    } else {
                        (td.sh, mk)
                    }
                } else {
                    (td.sh, mk)
                }
            } else {
                board.unmake_move(mv, undo);
                return None;
            };
            board.unmake_move(mv, undo);

            if sub_sh > max_sh {
                max_sh = sub_sh;
            }
            let need = unpack_hand(sub_mk);
            for (dst, src) in atk_need.iter_mut().zip(need.iter()) {
                if *src > *dst {
                    *dst = *src;
                }
            }
        }

        let total_sh = max_sh.saturating_add(1);
        clamp_proof_hand_for_def_zero(board, self.attacker, &mut atk_need);
        let pk = pack_hand(&atk_need);
        self.tt.store(
            board.board_hash,
            board.board_hash2,
            false,
            pk,
            ShTData {
                pn: 0,
                dn: SH_INF,
                sh: total_sh,
            },
            None,
            depth as i16,
        );
        Some((total_sh, pk))
    }

    fn ordered_or_proof_candidates(&self, board: &mut Board) -> Vec<Move> {
        let checks = checking_moves(board);
        let cur_mkey = pack_hand(board.hand(self.attacker));
        let (_, _, _, hint_mv) =
            self.tt
                .lookup(board.board_hash, board.board_hash2, true, cur_mkey, 0);

        let mut mated_cands = Vec::new();
        let mut tt_proven: Vec<(u16, Move)> = Vec::new();
        for mv in checks {
            let undo = board.make_move(mv);
            let mated = is_mated(board);
            let proven_sh = if mated {
                None
            } else {
                let child_mk = pack_hand(board.hand(self.attacker));
                let (td, _, _, _) =
                    self.tt
                        .lookup(board.board_hash, board.board_hash2, false, child_mk, 0);
                if td.pn == 0 {
                    Some(td.sh)
                } else {
                    None
                }
            };
            board.unmake_move(mv, undo);
            if mated {
                mated_cands.push(mv);
            } else if let Some(sh) = proven_sh {
                tt_proven.push((sh, mv));
            }
        }
        tt_proven.sort_by_key(|&(sh, _)| sh);

        let mut out = Vec::with_capacity(1 + mated_cands.len() + tt_proven.len());
        out.extend_from_slice(&mated_cands);
        if let Some(hmv) = hint_mv {
            if tt_proven.iter().any(|&(_, m)| m == hmv) && !out.contains(&hmv) {
                out.push(hmv);
            }
        }
        for (_, mv) in tt_proven {
            if !out.contains(&mv) {
                out.push(mv);
            }
        }
        out
    }

    /// Phase SH-4/SH-5b: Extract a strictly acyclic `ProofDag` rooted at `root`
    /// covering 100% of legal defender evasions, sharing isomorphic sub-DAGs
    /// via sound `StrictHandEnvelope` dominance and re-proving any evicted or
    /// cyclic OR subtrees on demand.
    pub(crate) fn extract_proof_dag(
        &mut self,
        root: &Board,
        ctl: &mut Control,
    ) -> Result<Option<(ProofDag, ProofId)>, StopReason> {
        let mut dag = ProofDag::new();
        let mut memo: HashMap<BoardCoreKey, Vec<(ProofId, StrictHandEnvelope)>> = HashMap::new();
        let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
        let mut work = root.clone();
        let Some((root_id, _)) =
            self.extract_rec(&mut work, true, &mut dag, &mut memo, &mut on_stack, ctl, 0)?
        else {
            return Ok(None);
        };
        dag.set_root(root_id);
        Ok(Some((dag, root_id)))
    }

    /// Prove an attacker-to-move (OR) subtree on demand and splice its acyclic
    /// `ProofDag` into `dag` (used by `sh_native` fallback for evasions omitted
    /// by upstream `invalid_drops`).
    #[cfg(feature = "sh-native")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prove_or_into_dag(
        &mut self,
        board: &mut Board,
        dag: &mut ProofDag,
        memo: &mut HashMap<BoardCoreKey, Vec<(ProofId, StrictHandEnvelope)>>,
        on_stack: &mut HashSet<ExactBoardKey>,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<Option<(ProofId, StrictHandEnvelope)>, StopReason> {
        self.extract_rec(board, true, dag, memo, on_stack, ctl, depth)
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_rec(
        &mut self,
        board: &mut Board,
        is_or: bool,
        dag: &mut ProofDag,
        memo: &mut HashMap<BoardCoreKey, Vec<(ProofId, StrictHandEnvelope)>>,
        on_stack: &mut HashSet<ExactBoardKey>,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<Option<(ProofId, StrictHandEnvelope)>, StopReason> {
        if depth > MAX_EXTRACT_DEPTH {
            return Ok(None);
        }
        ctl.step()?;
        let std_hands = crate::proof::hands_within_standard_bounds(board);
        let core_key = BoardCoreKey::from_board(board);
        if std_hands {
            let cur_atk = pack_hand(board.hand(self.attacker));
            let cur_def = pack_hand(board.hand(self.attacker.opp()));
            if let Some(entries) = memo.get(&core_key) {
                for &(pid, env) in entries {
                    if env.covers(cur_atk, cur_def) {
                        return Ok(Some((pid, env)));
                    }
                }
            }
        }
        let key = ExactBoardKey::from_board(board);
        if !on_stack.insert(key) {
            return Ok(None);
        }

        let out = if !is_or {
            if is_mated(board) {
                Ok(Some((
                    ProofDag::MATED_ID,
                    StrictHandEnvelope::for_mated(board, self.attacker),
                )))
            } else {
                let (mut evs, inter) = evasion_moves(board);
                evs.extend(inter);
                if evs.is_empty() {
                    Ok(Some((
                        ProofDag::MATED_ID,
                        StrictHandEnvelope::for_mated(board, self.attacker),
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
                        let sub =
                            self.extract_rec(board, true, dag, memo, on_stack, ctl, depth + 1);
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
                        let env = StrictHandEnvelope::for_defend(board, self.attacker, &envs_buf);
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
                let sub = self.extract_rec(board, false, dag, memo, on_stack, ctl, depth + 1);
                board.unmake_move(mv, undo);
                if let Some((cid, cenv)) = sub? {
                    let env = StrictHandEnvelope::for_attack(board, self.attacker, mv, cenv);
                    found = Some((dag.add_attack(mv, cid), env));
                    break;
                }
            }
            if found.is_none() {
                // Bounded on-demand re-prove avoiding `on_stack`.
                let saved_budget = self.visit_budget;
                let saved_aborted = self.aborted;
                let saved_nodes = self.nodes;
                let saved_path = std::mem::take(&mut self.path);
                let saved_path_cnt = std::mem::replace(&mut self.path_cnt, [0; 256]);

                let rem_budget = ctl.remaining_budget().unwrap_or(500_000).min(500_000);
                self.visit_budget = rem_budget;
                self.nodes = 0;
                self.aborted = false;
                let th = ShTData {
                    pn: SH_INF - 1,
                    dn: SH_INF - 1,
                    sh: SH_MAX_DEPTH,
                };
                let (td, _, _) = self.bn_search_or(board, th, 0, Some(on_stack));
                let reprove_aborted = self.aborted;

                self.path = saved_path;
                self.path_cnt = saved_path_cnt;
                self.visit_budget = saved_budget;
                self.aborted = saved_aborted;
                self.nodes = saved_nodes.saturating_add(self.nodes);

                if reprove_aborted {
                    if let Err(r) = ctl.check_now() {
                        on_stack.remove(&key);
                        return Err(r);
                    }
                }
                if td.pn == 0 {
                    for mv in self.ordered_or_proof_candidates(board) {
                        let undo = board.make_move(mv);
                        let sub =
                            self.extract_rec(board, false, dag, memo, on_stack, ctl, depth + 1);
                        board.unmake_move(mv, undo);
                        if let Some((cid, cenv)) = sub? {
                            let env =
                                StrictHandEnvelope::for_attack(board, self.attacker, mv, cenv);
                            found = Some((dag.add_attack(mv, cid), env));
                            break;
                        }
                    }
                }
            }
            Ok(found)
        };

        on_stack.remove(&key);
        if std_hands {
            if let Ok(Some(entry)) = out {
                let slot = memo.entry(core_key).or_default();
                if slot.len() < 16 {
                    slot.push(entry);
                }
            }
        }
        out
    }

    fn extract_pv(&self, root: &Board) -> Vec<Move> {
        let mut out = Vec::new();
        let mut cur = root.clone();
        let mut seen = HashSet::new();
        let mut is_or = true;
        for ply in 0..SH_MAX_DEPTH {
            if !seen.insert(cur.hash) {
                break;
            }
            if is_or {
                let mkey = pack_hand(cur.hand(self.attacker));
                let (_, _, _, best_mv) =
                    self.tt
                        .lookup(cur.board_hash, cur.board_hash2, true, mkey, ply as i16);
                let chosen = best_mv.or_else(|| {
                    let mut best: Option<(u16, Move)> = None;
                    for mv in checking_moves(&cur) {
                        let next = cur.apply(mv);
                        if is_mated(&next) {
                            return Some(mv);
                        }
                        let mk = pack_hand(next.hand(self.attacker));
                        let (td, _, _, _) = self.tt.lookup(
                            next.board_hash,
                            next.board_hash2,
                            false,
                            mk,
                            (ply + 1) as i16,
                        );
                        if td.pn == 0 && best.is_none_or(|(sh, _)| td.sh < sh) {
                            best = Some((td.sh, mv));
                        }
                    }
                    best.map(|(_, m)| m)
                });
                let Some(mv) = chosen else { break };
                out.push(mv);
                cur = cur.apply(mv);
                if is_mated(&cur) {
                    break;
                }
            } else {
                let (mut evs, inters) = evasion_moves(&cur);
                evs.extend(inters);
                if evs.is_empty() {
                    break;
                }
                let mut longest: Option<(u16, Move)> = None;
                for mv in evs {
                    let next = cur.apply(mv);
                    let mk = pack_hand(next.hand(self.attacker));
                    let (td, _, _, _) = self.tt.lookup(
                        next.board_hash,
                        next.board_hash2,
                        true,
                        mk,
                        (ply + 1) as i16,
                    );
                    if td.pn == 0 && longest.is_none_or(|(sh, _)| td.sh > sh) {
                        longest = Some((td.sh, mv));
                    }
                }
                let Some((_, mv)) = longest else { break };
                out.push(mv);
                cur = cur.apply(mv);
            }
            is_or = !is_or;
        }
        out
    }
}

pub fn solve_sh_rust(board: &Board, cfg: &EngineConfig) -> EngineResult {
    let t0 = Instant::now();
    let deadline = cfg
        .timeout_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));
    let req_mb = cfg.tt_mb.max(1);
    let tt = {
        let mut pool = REUSABLE_SH_TT.lock().unwrap_or_else(|e| e.into_inner());
        match pool.take() {
            Some((mb, mut existing)) if mb == req_mb => {
                existing.reset();
                existing
            }
            _ => ShFlatTt::new(req_mb),
        }
    };
    let mut solver = ShRustSolver {
        tt,
        attacker: board.turn,
        nodes: 0,
        visit_budget: cfg.visit_budget,
        deadline,
        stop: cfg.stop.clone(),
        aborted: false,
        path: Vec::with_capacity(256),
        path_cnt: [0; 256],
        child_pool: Vec::with_capacity(4096),
        scratch_a: Vec::with_capacity(128),
        scratch_b: Vec::with_capacity(128),
        deferred_pool: Vec::with_capacity(1024),
    };
    let mut work = board.clone();
    let root_th = ShTData {
        pn: SH_INF - 1,
        dn: SH_INF - 1,
        sh: SH_MAX_DEPTH,
    };
    let (td, _, hd) = solver.bn_search_or(&mut work, root_th, 0, None);
    let search_us = t0.elapsed().as_micros() as u64;

    let raw_verdict = if solver.aborted {
        EngineVerdict::Unknown
    } else if td.pn == 0 {
        EngineVerdict::Mate
    } else if td.dn == 0 && !hd {
        EngineVerdict::NoMate
    } else {
        EngineVerdict::Unknown
    };

    // Phase SH-5: Fast `make_tree` pass before ProofDag extraction to shorten
    // the proven mate line and shrink the extracted ProofDag.
    if raw_verdict == EngineVerdict::Mate && td.sh > 1 {
        solver.make_tree(board, td.sh);
    }

    let (verdict, verified, final_pv, proof_dag, proven_bound) = if !cfg.verify_independently {
        let pv = if raw_verdict == EngineVerdict::Mate {
            solver.extract_pv(board)
        } else {
            Vec::new()
        };
        (raw_verdict, false, pv, None, None)
    } else {
        match raw_verdict {
            EngineVerdict::Mate => {
                let stop_ref = cfg.stop.as_deref();
                let mut ext_ctl = Control::new(stop_ref, deadline, Some(4_000_000));
                let cert = match solver.extract_proof_dag(board, &mut ext_ctl) {
                    Ok(Some((dag, _))) => {
                        let mut chk_ctl = Control::new(stop_ref, deadline, Some(4_000_000));
                        let strict_ok =
                            check_proof_dag_for_controlled(board, &dag, board.turn, &mut chk_ctl)
                                .unwrap_or(false);
                        let cov = if strict_ok {
                            let mut cov_ctl = Control::new(stop_ref, deadline, Some(4_000_000));
                            verify_proof_dag_covering(board, &dag, board.turn, &mut cov_ctl)
                                .ok()
                                .flatten()
                        } else {
                            None
                        };
                        cov.map(|vp| (dag, vp))
                    }
                    _ => None,
                };
                if let Some((dag, vp)) = cert {
                    let extracted_pv = solver.extract_pv(board);
                    let base_pv = if !extracted_pv.is_empty()
                        && verify_pv(board, &extracted_pv)
                        && (vp.pv.is_empty() || extracted_pv.len() <= vp.pv.len())
                    {
                        extracted_pv
                    } else {
                        vp.pv
                    };
                    // Present nominal (mudaai-filtered) PV when verified modulo mudaai,
                    // while preserving the full strict ProofDag and proven_bound.
                    let presented_pv = if !cfg.proof_only && !base_pv.is_empty() {
                        let mut m_ctl = Control::new(None, deadline, Some(200_000));
                        match crate::mudaai::filter_and_truncate_pv_controlled(
                            board, &base_pv, &mut m_ctl,
                        ) {
                            Ok((filtered, removed, cut))
                                if (removed > 0 || cut > 0)
                                    && !filtered.is_empty()
                                    && verify_pv_excl(board, &filtered) =>
                            {
                                filtered
                            }
                            _ => base_pv,
                        }
                    } else {
                        base_pv
                    };
                    if !presented_pv.is_empty() {
                        (
                            EngineVerdict::Mate,
                            true,
                            presented_pv,
                            Some(Arc::new(dag)),
                            Some(vp.upper_bound),
                        )
                    } else {
                        (EngineVerdict::Unknown, false, Vec::new(), None, None)
                    }
                } else {
                    (EngineVerdict::Unknown, false, Vec::new(), None, None)
                }
            }
            EngineVerdict::NoMate | EngineVerdict::Unknown
                if !solver.aborted && (td.dn == 0 || td.pn >= SH_INF - 1) =>
            {
                // Independent DisproofCertificate extraction + replay verification.
                // Covers both clean `dn == 0` disproofs and repetition/loop-saturated
                // `pn >= SH_INF - 1` / `hd == true` candidates (such as `met-nomate-2`):
                // `verify_disproof_certificate` replays real board transitions with zero TT
                // reliance and admits only closed defender strategies covering 100% of
                // legal attacker checks. Any failure degrades cleanly to `Unknown`.
                let stop_ref = cfg.stop.as_deref();
                let attacker = solver.attacker;
                let mut ext_ctl = Control::new(stop_ref, deadline, Some(500_000));
                let cert_ok = match extract_disproof_certificate_guided(board, &mut ext_ctl, |b| {
                    let mk = pack_hand(b.hand(attacker));
                    let (etd, _, _, _) = solver.tt.lookup(b.board_hash, b.board_hash2, true, mk, 0);
                    if etd.dn == 0 && etd.pn > 0 {
                        0
                    } else if etd.pn == 0 {
                        u32::MAX
                    } else {
                        (u32::from(SH_INF.saturating_sub(etd.pn)) << 16) | u32::from(etd.dn)
                    }
                }) {
                    Ok(Some(cert)) => {
                        let mut ver_ctl = Control::new(stop_ref, deadline, Some(2_000_000));
                        verify_disproof_certificate(board, &cert, &mut ver_ctl).unwrap_or(false)
                    }
                    _ => false,
                };
                if cert_ok {
                    (EngineVerdict::NoMate, true, Vec::new(), None, None)
                } else {
                    (EngineVerdict::Unknown, false, Vec::new(), None, None)
                }
            }
            EngineVerdict::NoMate | EngineVerdict::Unknown => {
                (EngineVerdict::Unknown, false, Vec::new(), None, None)
            }
        }
    };

    let nodes = solver.nodes;
    let tt_entries = solver.tt.entries as u64;
    {
        let mut pool = REUSABLE_SH_TT.lock().unwrap_or_else(|e| e.into_inner());
        *pool = Some((req_mb, solver.tt));
    }
    let elapsed_us = t0.elapsed().as_micros() as u64;
    EngineResult {
        verdict,
        raw_verdict,
        pv: final_pv,
        nodes,
        tt_entries,
        search_us,
        elapsed_us,
        verified,
        proof_dag,
        proven_bound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineKind;

    fn sh_verified_cfg() -> EngineConfig {
        EngineConfig {
            kind: EngineKind::ShRust,
            tt_mb: 32,
            visit_budget: 20_000_000,
            timeout_ms: Some(10_000),
            search_level: 0,
            proof_only: false,
            verify_independently: true,
            stop: None,
        }
    }

    #[test]
    fn sh_rust_certifies_z087_z162_z045_and_nomate_corpus() {
        let cfg = sh_verified_cfg();
        for (name, sfen, expected) in [
            (
                "z087",
                "6knl/4+B4/5S1pp/7+b1/7P1/8N/9/9/9 b SL2r4g2s2n2l15p 1",
                EngineVerdict::Mate,
            ),
            (
                "z162",
                "3B5/6+P2/4PS3/9/4+B1pnL/3G1Lk2/2p4pS/4S4/4S4 b P2r3g3n2l12p 1",
                EngineVerdict::Mate,
            ),
            (
                "z045",
                "b1kgp4/p1p6/n4S3/1+R7/N+pS6/1N7/9/9/9 b Br3g2sn4l14p 1",
                EngineVerdict::Mate,
            ),
            (
                "met-nomate-1",
                "lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1",
                EngineVerdict::NoMate,
            ),
            (
                "met-nomate-2",
                "6R+P1/8k/7sp/9/9/9/9/9/9 b r2b4g3s4n4l16p 1",
                EngineVerdict::NoMate,
            ),
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let res = solve_sh_rust(&board, &cfg);
            assert_eq!(
                res.verdict, expected,
                "{name}: expected {expected:?}, got {:?} (raw={:?}, nodes={})",
                res.verdict, res.raw_verdict, res.nodes
            );
            assert!(res.verified, "{name}: must be independently verified");
            if expected == EngineVerdict::Mate {
                assert!(res.proof_dag.is_some(), "{name}: must carry ProofDag");
                assert!(!res.pv.is_empty(), "{name}: must carry verified PV");
            }
        }
    }
}
