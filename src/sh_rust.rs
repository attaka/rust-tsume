//! Phase SH-2 (Way B): Faithful Rust port of `shtsume`'s core df-pn+ search
//! architecture (`bn_search_or` / `bn_search_and`), keeping all soundness
//! invariants clean (no uncertified loop-nomate or heuristic drop pruning).
//!
//! Ported core mechanisms from `shtsume` v1.2.7e (MIT License, Hkijin):
//! 1. 3-tier hierarchical TT: board hash (`zkey_lo`, `zkey_hi`) -> attacker
//!    packed hand (`mkey`) with dominance (`SUPER_TSUMI` / `INFER_FUDUMI`) ->
//!    depth-indexed `(pn, dn, sh, dp)` plus `current` / `cpn` cycle tracking.
//! 2. `max + count` aggregation (`proof_number` / `disproof_number`) with
//!    `th_pn - pcnt` / `th_dn - dcnt` child threshold propagation.
//! 3. First-visit shallow probe at OR nodes (`search ? next.pn + 1 : 1`).
//! 4. King-distance initial `pn` prior (`max(pn, chebyshev_dist(king, dest))`).
//! 5. Zero-clone `make_move` / `unmake_move` and fast TT-lookup-only pass
//!    before descending into the best child.

use crate::board::{file_of, rank_of, Board, Move};
use crate::engine::{EngineConfig, EngineResult, EngineVerdict};
use crate::movegen::{checking_moves, evasion_moves, is_mated};
use crate::piece::Color;
use crate::solver::verify_pv;
use crate::tt_dfpn::{adjust_atk_hand_back_or, hand_geq, pack_hand, unpack_hand, MAX_HAND};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const SH_INF: u16 = i16::MAX as u16; // 32767, matches shtsume INFINATE = SHRT_MAX
const SH_PROOF_MAX: u16 = 256;
const SH_MAX_DEPTH: u16 = 2000;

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

#[derive(Clone)]
struct ShMCard {
    mkey: u32,
    tdata: ShTData,
    best_mv: Option<Move>,
    current: bool,
    cpn: u16,
    dp: i16,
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

struct ShTt {
    buckets: HashMap<(u64, u64, bool), Vec<ShMCard>>,
    max_entries: usize,
    entries: usize,
}

impl ShTt {
    fn new(tt_mb: usize) -> Self {
        // Rough cap matching shtsume's MCARDS_PER_MBYTE = 16384 scale.
        let max_entries = tt_mb.max(1).saturating_mul(16_384);
        Self {
            buckets: HashMap::with_capacity(max_entries.min(65_536)),
            max_entries,
            entries: 0,
        }
    }

    fn lookup(
        &self,
        bh1: u64,
        bh2: u64,
        is_or: bool,
        cur_mkey: u32,
        dp: i16,
    ) -> (ShTData, u32, bool, Option<Move>) {
        let Some(cards) = self.buckets.get(&(bh1, bh2, is_or)) else {
            return (ShTData::INIT, cur_mkey, false, None);
        };
        let mut equal_tsumi: Option<&ShMCard> = None;
        let mut equal_fudumi: Option<&ShMCard> = None;
        let mut equal_unknown: Option<&ShMCard> = None;
        let mut tmp_pn: u16 = 1;
        let tmp_dn: u16 = 1;

        for c in cards {
            if c.mkey == cur_mkey {
                if c.tdata.pn == 0 {
                    equal_tsumi = Some(c);
                } else if c.tdata.dn == 0 {
                    equal_fudumi = Some(c);
                    break;
                } else if equal_unknown.is_none() || c.dp == dp {
                    equal_unknown = Some(c);
                }
            } else if hand_geq(cur_mkey, c.mkey) {
                // cur_mkey >= c.mkey (SUPER)
                if c.tdata.pn == 0 {
                    return (c.tdata, c.mkey, true, c.best_mv);
                }
            } else if hand_geq(c.mkey, cur_mkey) {
                // cur_mkey <= c.mkey (INFER)
                if c.tdata.dn == 0 {
                    return (c.tdata, c.mkey, true, None);
                } else {
                    tmp_pn = tmp_pn.max(c.tdata.pn);
                    if c.current {
                        tmp_pn = tmp_pn.max(c.cpn);
                    }
                }
            }
        }

        if let Some(c) = equal_tsumi {
            return (c.tdata, c.mkey, true, c.best_mv);
        }
        if let Some(c) = equal_fudumi {
            return (c.tdata, c.mkey, true, None);
        }
        if let Some(c) = equal_unknown {
            if c.current {
                return (
                    ShTData {
                        pn: c.cpn.max(1),
                        dn: 1,
                        sh: 0,
                    },
                    cur_mkey,
                    true,
                    c.best_mv,
                );
            }
            return (c.tdata, cur_mkey, c.dp == dp, c.best_mv);
        }

        (
            ShTData {
                pn: tmp_pn,
                dn: tmp_dn,
                sh: 0,
            },
            cur_mkey,
            false,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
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
        if self.entries >= self.max_entries {
            // Simple generational half-eviction of non-terminal entries when full.
            let mut removed = 0usize;
            self.buckets.retain(|_, cards| {
                let before = cards.len();
                cards.retain(|c| c.current || c.tdata.pn == 0 || c.tdata.dn == 0);
                removed += before - cards.len();
                !cards.is_empty()
            });
            self.entries = self.entries.saturating_sub(removed);
            if self.entries >= self.max_entries {
                return;
            }
        }
        let cards = self.buckets.entry((bh1, bh2, is_or)).or_default();
        if tdata.pn == 0 {
            // Remove entries strictly dominated by this proof hand.
            let before = cards.len();
            cards.retain(|c| !(c.mkey != mkey && hand_geq(c.mkey, mkey) && !c.current));
            self.entries = self.entries.saturating_sub(before - cards.len());
        } else if tdata.dn == 0 {
            let before = cards.len();
            cards.retain(|c| !(c.mkey != mkey && hand_geq(mkey, c.mkey) && !c.current));
            self.entries = self.entries.saturating_sub(before - cards.len());
        }
        for c in cards.iter_mut() {
            if c.mkey == mkey {
                if (c.tdata.pn == 0 && tdata.pn > 0) || (c.tdata.dn == 0 && tdata.dn > 0) {
                    return;
                }
                if c.tdata.pn == 0 && tdata.pn == 0 && c.tdata.sh <= tdata.sh {
                    if c.best_mv.is_none() {
                        c.best_mv = best_mv;
                    }
                    return;
                }
                c.tdata = tdata;
                c.dp = if tdata.pn == 0 || tdata.dn == 0 {
                    -1
                } else {
                    dp
                };
                if best_mv.is_some() {
                    c.best_mv = best_mv;
                }
                return;
            }
        }
        cards.push(ShMCard {
            mkey,
            tdata,
            best_mv,
            current: false,
            cpn: 0,
            dp: if tdata.pn == 0 || tdata.dn == 0 {
                -1
            } else {
                dp
            },
        });
        self.entries += 1;
    }

    fn set_current(&mut self, bh1: u64, bh2: u64, is_or: bool, mkey: u32, cpn: u16, dp: i16) {
        let cards = self.buckets.entry((bh1, bh2, is_or)).or_default();
        for c in cards.iter_mut() {
            if c.mkey == mkey {
                c.current = true;
                c.cpn = cpn;
                return;
            }
        }
        if self.entries < self.max_entries {
            cards.push(ShMCard {
                mkey,
                tdata: ShTData::INIT,
                best_mv: None,
                current: true,
                cpn,
                dp,
            });
            self.entries += 1;
        }
    }

    fn clear_current(&mut self, bh1: u64, bh2: u64, is_or: bool, mkey: u32) {
        if let Some(cards) = self.buckets.get_mut(&(bh1, bh2, is_or)) {
            for c in cards.iter_mut() {
                if c.mkey == mkey {
                    c.current = false;
                    return;
                }
            }
        }
    }
}

/// shtsume's `proof_number`: max over unproven children + (#unproven - 1).
#[inline]
fn sh_proof_number(children: &[ShChild]) -> (u16, u16) {
    let mut wpn = 0u16;
    let mut live = 0u16;
    for c in children {
        if c.tdata.dn == 0 && c.tdata.pn == SH_INF {
            return (SH_INF, 0);
        }
        if c.tdata.pn > 0 {
            live += 1;
            if c.tdata.pn > wpn {
                wpn = c.tdata.pn;
            }
        }
    }
    if live == 0 {
        (0, 0)
    } else {
        let pcnt = live - 1;
        (wpn.saturating_add(pcnt).min(SH_INF - 1), pcnt)
    }
}

/// shtsume's `disproof_number`: max over non-disproven children + (#live - 1).
#[inline]
fn sh_disproof_number(children: &[ShChild]) -> (u16, u16) {
    let mut wdn = 0u16;
    let mut live = 0u16;
    for c in children {
        if c.tdata.pn == 0 && c.tdata.dn == SH_INF {
            return (SH_INF, 0);
        }
        if c.tdata.dn > 0 {
            live += 1;
            if c.tdata.dn > wdn {
                wdn = c.tdata.dn;
            }
        }
    }
    if live == 0 {
        (0, 0)
    } else {
        let dcnt = live - 1;
        (wdn.saturating_add(dcnt).min(SH_INF - 1), dcnt)
    }
}

#[inline]
fn chebyshev_dist(a: u8, b: u8) -> u16 {
    let df = (file_of(a) - file_of(b)).unsigned_abs() as u16;
    let dr = (rank_of(a) - rank_of(b)).unsigned_abs() as u16;
    df.max(dr)
}

struct ShRustSolver {
    tt: ShTt,
    attacker: Color,
    nodes: u64,
    visit_budget: u64,
    deadline: Option<Instant>,
    aborted: bool,
    path: Vec<u64>,
}

impl ShRustSolver {
    fn new(attacker: Color, cfg: &EngineConfig) -> Self {
        let deadline = cfg
            .timeout_ms
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        Self {
            tt: ShTt::new(cfg.tt_mb),
            attacker,
            nodes: 0,
            visit_budget: cfg.visit_budget,
            deadline,
            aborted: false,
            path: Vec::with_capacity(256),
        }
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
        if self.nodes.is_multiple_of(128) {
            if let Some(dl) = self.deadline {
                if Instant::now() >= dl {
                    self.aborted = true;
                    return true;
                }
            }
        }
        false
    }

    fn bn_search_or(&mut self, board: &mut Board, th: ShTData, depth: u16) -> (ShTData, u32, bool) {
        self.nodes += 1;
        if self.check_abort() || depth >= SH_MAX_DEPTH {
            return (ShTData::INIT, pack_hand(board.hand(self.attacker)), false);
        }

        let cur_mkey = pack_hand(board.hand(self.attacker));
        let moves = checking_moves(board);
        if moves.is_empty() {
            let dp_mkey = pack_hand(&MAX_HAND);
            self.tt.store(
                board.board_hash,
                board.board_hash2,
                true,
                cur_mkey,
                ShTData::FUDUMI,
                None,
                depth as i16,
            );
            return (ShTData::FUDUMI, dp_mkey, false);
        }

        let enemy_king = board.king_sq(self.attacker.opp());
        let mut children = Vec::with_capacity(moves.len());
        for mv in moves {
            let captured = if mv.from.is_some() {
                board.squares[mv.to as usize]
            } else {
                None
            };
            let undo = board.make_move(mv);
            let child_hash = board.hash;
            let child_mkey = pack_hand(board.hand(self.attacker));
            let (mut tdata, mkey, search, hd) = if self.path.contains(&child_hash) {
                (ShTData::FUDUMI, child_mkey, true, true)
            } else if is_mated(board) {
                (ShTData::TSUMI, pack_hand(&[0u8; 7]), true, false)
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

            let dist = enemy_king
                .map_or(1, |ksq| chebyshev_dist(ksq, mv.to))
                .max(1);
            if !search && tdata.pn > 0 && tdata.dn > 0 {
                tdata.pn = tdata.pn.max(dist);
            }
            children.push(ShChild {
                mv,
                captured,
                tdata,
                mkey,
                search,
                dist,
                hd,
            });
        }

        let bh1 = board.board_hash;
        let bh2 = board.board_hash2;
        self.path.push(board.hash);

        loop {
            // Sort children by shtsume OR priority: pn asc, sh asc, dn desc, dist asc
            children.sort_by_key(|c| {
                (
                    c.tdata.pn,
                    c.tdata.sh,
                    std::cmp::Reverse(c.tdata.dn),
                    c.dist,
                )
            });

            let best = children[0];
            let (dn_agg, dcnt) = if depth == 0 {
                (best.tdata.dn, 0)
            } else {
                sh_disproof_number(&children)
            };
            let cur_td = ShTData {
                pn: best.tdata.pn,
                dn: dn_agg,
                sh: best.tdata.sh.saturating_add(1),
            };
            let any_hd = children.iter().any(|c| c.hd);

            if cur_td.pn >= th.pn || cur_td.dn >= th.dn || cur_td.sh >= th.sh || self.aborted {
                self.path.pop();
                if self.aborted {
                    return (cur_td, cur_mkey, any_hd);
                }
                if cur_td.pn == 0 {
                    let child_need = unpack_hand(best.mkey);
                    let need = adjust_atk_hand_back_or(best.mv, best.captured, child_need);
                    let pk = pack_hand(&need);
                    self.tt
                        .store(bh1, bh2, true, pk, cur_td, Some(best.mv), depth as i16);
                    return (cur_td, pk, false);
                } else if cur_td.dn == 0 {
                    if !any_hd {
                        self.tt
                            .store(bh1, bh2, true, cur_mkey, cur_td, None, depth as i16);
                    }
                    return (cur_td, cur_mkey, any_hd);
                } else {
                    self.tt.store(
                        bh1,
                        bh2,
                        true,
                        cur_mkey,
                        cur_td,
                        Some(best.mv),
                        depth as i16,
                    );
                    return (cur_td, cur_mkey, any_hd);
                }
            }

            let c_th = if children.len() > 1 {
                let next_pn = children[1].tdata.pn;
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

            children[0].search = true;
            self.tt
                .set_current(bh1, bh2, true, cur_mkey, c_th.pn, depth as i16);

            let mv = children[0].mv;
            let undo = board.make_move(mv);
            let (res_td, res_mk, res_hd) = self.bn_search_and(board, c_th, depth + 1);
            board.unmake_move(mv, undo);

            self.tt.clear_current(bh1, bh2, true, cur_mkey);

            children[0].tdata = res_td;
            children[0].mkey = res_mk;
            children[0].hd = res_hd;
        }
    }

    fn bn_search_and(
        &mut self,
        board: &mut Board,
        th: ShTData,
        depth: u16,
    ) -> (ShTData, u32, bool) {
        self.nodes += 1;
        if self.check_abort() || depth >= SH_MAX_DEPTH {
            return (ShTData::INIT, pack_hand(board.hand(self.attacker)), false);
        }

        let cur_mkey = pack_hand(board.hand(self.attacker));
        let (mut moves, inters) = evasion_moves(board);
        moves.extend(inters);
        if moves.is_empty() {
            let zero_mk = pack_hand(&[0u8; 7]);
            self.tt.store(
                board.board_hash,
                board.board_hash2,
                false,
                zero_mk,
                ShTData::TSUMI,
                None,
                depth as i16,
            );
            return (ShTData::TSUMI, zero_mk, false);
        }

        let mut children = Vec::with_capacity(moves.len());
        for mv in moves {
            let captured = if mv.from.is_some() {
                board.squares[mv.to as usize]
            } else {
                None
            };
            let undo = board.make_move(mv);
            let child_hash = board.hash;
            let child_mkey = pack_hand(board.hand(self.attacker));
            let (tdata, mkey, search, hd) = if self.path.contains(&child_hash) {
                (ShTData::FUDUMI, child_mkey, true, true)
            } else {
                let (td, mk, s, _) = self.tt.lookup(
                    board.board_hash,
                    board.board_hash2,
                    true,
                    child_mkey,
                    (depth + 1) as i16,
                );
                (td, mk, s, false)
            };
            board.unmake_move(mv, undo);
            children.push(ShChild {
                mv,
                captured,
                tdata,
                mkey,
                search,
                dist: 0,
                hd,
            });
        }

        let bh1 = board.board_hash;
        let bh2 = board.board_hash2;
        self.path.push(board.hash);

        loop {
            // Sort children by shtsume AND priority: dn asc, pn desc, sh desc
            children.sort_by_key(|c| {
                (
                    c.tdata.dn,
                    std::cmp::Reverse(c.tdata.pn),
                    std::cmp::Reverse(c.tdata.sh),
                )
            });

            let best = children[0];
            let (pn_agg, pcnt) = sh_proof_number(&children);
            let max_sh = children.iter().map(|c| c.tdata.sh).max().unwrap_or(0);
            let cur_td = ShTData {
                pn: pn_agg,
                dn: best.tdata.dn,
                sh: if pn_agg == 0 {
                    max_sh.saturating_add(1)
                } else {
                    best.tdata.sh.saturating_add(1)
                },
            };
            let any_hd = children.iter().any(|c| c.hd);

            if cur_td.pn >= th.pn || cur_td.dn >= th.dn || cur_td.sh >= th.sh || self.aborted {
                self.path.pop();
                if self.aborted {
                    return (cur_td, cur_mkey, any_hd);
                }
                if cur_td.pn == 0 {
                    let mut atk_need = [0u8; 7];
                    for c in &children {
                        let need = unpack_hand(c.mkey);
                        for (dst, src) in atk_need.iter_mut().zip(need.iter()) {
                            if *src > *dst {
                                *dst = *src;
                            }
                        }
                    }
                    let pk = pack_hand(&atk_need);
                    self.tt
                        .store(bh1, bh2, false, pk, cur_td, None, depth as i16);
                    return (cur_td, pk, false);
                } else if cur_td.dn == 0 {
                    if !best.hd {
                        self.tt
                            .store(bh1, bh2, false, cur_mkey, cur_td, None, depth as i16);
                    }
                    return (cur_td, cur_mkey, best.hd);
                } else {
                    self.tt
                        .store(bh1, bh2, false, cur_mkey, cur_td, None, depth as i16);
                    return (cur_td, cur_mkey, any_hd);
                }
            }

            let c_th = if children.len() > 1 {
                let next_dn = children[1].tdata.dn;
                let c_dn = th.dn.min(next_dn.saturating_add(1).min(SH_INF));
                let c_pn = th.pn.saturating_sub(pcnt).max(1);
                ShTData {
                    pn: c_pn,
                    dn: c_dn.max(1),
                    sh: th.sh.saturating_sub(1),
                }
            } else {
                ShTData {
                    pn: th.pn,
                    dn: th.dn,
                    sh: th.sh.saturating_sub(1),
                }
            };

            self.tt
                .set_current(bh1, bh2, false, cur_mkey, c_th.pn, depth as i16);

            let mv = children[0].mv;
            let undo = board.make_move(mv);
            let (res_td, res_mk, res_hd) = self.bn_search_or(board, c_th, depth + 1);
            board.unmake_move(mv, undo);

            self.tt.clear_current(bh1, bh2, false, cur_mkey);

            children[0].tdata = res_td;
            children[0].mkey = res_mk;
            children[0].hd = res_hd;
        }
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
    let mut solver = ShRustSolver::new(board.turn, cfg);
    let mut work = board.clone();
    let root_th = ShTData {
        pn: SH_PROOF_MAX - 1,
        dn: SH_INF - 1,
        sh: SH_MAX_DEPTH,
    };
    let (td, _, hd) = solver.bn_search_or(&mut work, root_th, 0);
    let elapsed_us = t0.elapsed().as_micros() as u64;

    let raw_verdict = if solver.aborted {
        EngineVerdict::Unknown
    } else if td.pn == 0 {
        EngineVerdict::Mate
    } else if td.dn == 0 && !hd {
        EngineVerdict::NoMate
    } else {
        EngineVerdict::Unknown
    };

    let pv = if raw_verdict == EngineVerdict::Mate {
        solver.extract_pv(board)
    } else {
        Vec::new()
    };

    let (verdict, verified) = if !cfg.verify_independently {
        (raw_verdict, false)
    } else {
        match raw_verdict {
            EngineVerdict::Mate => {
                if !pv.is_empty() && verify_pv(board, &pv) {
                    (EngineVerdict::Mate, true)
                } else {
                    (EngineVerdict::Unknown, false)
                }
            }
            EngineVerdict::NoMate => (EngineVerdict::Unknown, false),
            EngineVerdict::Unknown => (EngineVerdict::Unknown, false),
        }
    };

    EngineResult {
        verdict,
        raw_verdict,
        pv: if verdict == EngineVerdict::Mate {
            pv
        } else {
            Vec::new()
        },
        nodes: solver.nodes,
        tt_entries: solver.tt.entries as u64,
        elapsed_us,
        verified,
    }
}
