//! Phase S: KomoringHeights v1.1.0-inspired depth-bounded df-pn+
//! shortest-mate search with upper/lower ply-bound transposition tables,
//! finite vs unconditional disproof separation, GHI-safe repetition
//! provenance, and `ProofDag` guidance.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::dfpn::{build_delayed_evasions_into, order_checking_moves, INF};
use crate::movegen::{
    any_evasion, can_drop_check_of_kind, can_drop_interposition_of_kind, checking_moves,
    checking_moves_into, evasion_moves_into, in_check, is_mated, MoveList,
};
use crate::piece::{Color, HandKind, Piece};
use crate::proof::{
    check_proof_dag_for_controlled, copy_subdag_into, index_proof_dag_controlled,
    verify_proof_dag_covering, ExactBoardKey, ProofDag, ProofId,
};
use crate::solver::verify_pv_for;
use crate::tt_dfpn::{
    adjust_atk_hand_back_or, adjust_def_hand_back_and, adjust_packed_hand_forward, hand_geq,
    pack_hand, pack_move, proof_def_cap_at_mated, static_eval_and_post, static_eval_or_post,
    unpack_hand, unpack_move, MAX_HAND,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

#[path = "shortest_tt.rs"]
mod shortest_tt;

use shortest_tt::{seed_bounds_into_tt, BoundedTt, BoundedTtDfpn};

const EST_CLAMP: u32 = 1_000_000;
const SHORTEST_TT_CLUSTERS: usize = 32_768; // ~12 MiB cache-line-split TT reused across passes
const VERIFY_TT_CLUSTERS: usize = 1_024; // ~384 KiB TT for isolated record_verified_disproof

#[inline]
fn sat_add(a: u32, b: u32) -> u32 {
    a.saturating_add(b).min(INF)
}

#[inline]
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
pub struct SharedBounds {
    attacker: Color,
    entries: HashMap<ExactBoardKey, BoundEntry>,
    dom: HashMap<u64, Vec<BoundedDomEntry>>,
    proofs: HashMap<ExactBoardKey, IndexedProof>,
    use_dominance: bool,
}

impl SharedBounds {
    pub fn new(attacker: Color, use_dominance: bool) -> Self {
        Self {
            attacker,
            entries: HashMap::new(),
            dom: HashMap::new(),
            proofs: HashMap::new(),
            use_dominance,
        }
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
        let clusters = if dlen <= MateLen::from_plies(5)
            || ctl.remaining_budget().is_some_and(|b| b <= 50_000)
        {
            VERIFY_TT_CLUSTERS
        } else {
            SHORTEST_TT_CLUSTERS
        };
        let mut tt = BoundedTt::with_clusters(clusters);
        let (dn, hd, final_dlen, stop_reason) = {
            let mut checker = BoundedTtDfpn::new(&mut tt, &mut isolated, false, ctl);
            let res = checker.solve(board, root_is_attacker, dlen);
            (res.dn, res.hd, res.disproven_len, res.stop_reason)
        };
        if let Some(reason) = stop_reason {
            return Err(reason);
        }
        let verified = dn == 0 && !hd;
        if verified {
            self.record_disproof(board, final_dlen.max(dlen));
        }
        Ok(verified)
    }

    pub(crate) fn record_certified_unbounded_disproof(&mut self, board: &Board) {
        self.record_disproof(board, MateLen::UNBOUNDED);
    }

    fn record_unbounded_disproof(&mut self, board: &Board) {
        self.record_disproof(board, MateLen::UNBOUNDED);
    }

    fn record_disproof(&mut self, board: &Board, dlen: MateLen) {
        if dlen == MateLen::MINUS_1 {
            return;
        }
        let key = ExactBoardKey::from_board(board);
        let entry = self.entries.entry(key).or_default();
        if entry.proven_len <= dlen {
            // Never violate disproven_len < proven_len.
            return;
        }
        if dlen > entry.disproven_len {
            entry.disproven_len = dlen;
        }
        if self.use_dominance {
            let bkey = board.board_hash;
            let atk = *board.hand(self.attacker);
            let def = *board.hand(self.attacker.opp());
            let list = self.dom.entry(bkey).or_default();
            if list.len() < 16 {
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
                list.push(BoundedDomEntry {
                    squares: board.squares,
                    turn: board.turn,
                    atk,
                    def,
                    disproven_len: dlen,
                });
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
        let entry = self.entries.entry(key).or_default();
        if plen <= entry.disproven_len {
            return;
        }
        if plen < entry.proven_len {
            entry.proven_len = plen;
        }
        if let (Some(p), Some((dag, proof_id, attack_move))) = (plen.plies(), dag) {
            self.proofs
                .entry(key)
                .and_modify(|cur| {
                    if p < cur.exact_plies {
                        *cur = IndexedProof {
                            exact_plies: p,
                            dag: Arc::clone(&dag),
                            proof_id,
                            attack_move,
                        };
                    }
                })
                .or_insert(IndexedProof {
                    exact_plies: p,
                    dag,
                    proof_id,
                    attack_move,
                });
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
            let bkey = board.board_hash;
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

    pub fn disproof_entries(&self) -> usize {
        self.entries
            .values()
            .filter(|e| e.disproven_len > MateLen::MINUS_1)
            .count()
    }

    pub fn proof_entries(&self) -> usize {
        self.proofs.len()
    }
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
    let mut stats = ShortestStats::default();
    if board.turn != attacker || initial_upper_bound == 0 || bounds.attacker() != attacker {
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

    // Main KH loop: first obtain a verified proof at `norm_ub` if none was
    // valid on entry, then repeatedly probe `best_plies - 2`.
    let mut need_initial_verify = best_proof.is_none();
    let clusters = if ctl.remaining_budget().is_some_and(|b| b <= 50_000) {
        VERIFY_TT_CLUSTERS
    } else {
        SHORTEST_TT_CLUSTERS
    };
    let mut tt = BoundedTt::with_clusters(clusters);
    seed_bounds_into_tt(bounds, &mut tt, use_guidance);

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
        stats.iterations += 1;
        tt.new_iteration();

        let (pn, dn, hd, stop_reason, visits, p_hits, d_hits) = {
            let mut solver = BoundedTtDfpn::new(&mut tt, bounds, use_guidance, ctl);
            let res = solver.solve(board, true, rem);
            (
                res.pn,
                res.dn,
                res.hd,
                res.stop_reason,
                solver.visits,
                solver.proof_reuse_hits,
                solver.disproof_reuse_hits,
            )
        };
        stats.bounded_visits += visits;
        stats.bounded_nodes = stats.bounded_nodes.max(tt.stored_entries());
        stats.proof_reuse_hits += p_hits;
        stats.disproof_reuse_hits += d_hits;

        if let Some(reason) = stop_reason {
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

        if pn == 0 {
            let extracted = {
                let mut ext_ctl = ctl.sub_budget(1_000_000);
                let mut extractor = BoundedTtDfpn::new(&mut tt, bounds, use_guidance, &mut ext_ctl);
                let res = extractor.extract_proof_dag(board, rem);
                stats.bounded_visits += extractor.visits;
                drop(extractor);
                ctl.absorb_child(&ext_ctl);
                res
            };
            let dag = match extracted {
                Ok(Some(d)) => Arc::new(d),
                Ok(None) => {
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
            };
            let checked = check_proof_dag_for_controlled(board, &dag, attacker, ctl);
            let covered = match checked {
                Ok(true) => verify_proof_dag_covering(board, &dag, attacker, ctl),
                Ok(false) => {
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
            };
            let vp = match covered {
                Ok(Some(v)) if v.upper_bound <= target_plies && v.upper_bound >= 1 => v,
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

            if let Ok(Some(hints)) = index_proof_dag_controlled(board, &dag, attacker, ctl) {
                let use_dom = bounds.use_dominance();
                let atk_c = bounds.attacker();
                for (k, h) in hints {
                    let plen = MateLen::from_plies(h.exact_plies);
                    let mv = h.attack_move;
                    bounds.record_proven(k, plen, Some((Arc::clone(&dag), h.proof_id, mv)));
                    if use_guidance && !plen.is_unbounded() {
                        let (bh1, bh2) = k.board_hashes();
                        let (atk_h, def_h) = if atk_c == Color::Black {
                            (&k.hand_black, &k.hand_white)
                        } else {
                            (&k.hand_white, &k.hand_black)
                        };
                        tt.store(
                            bh1,
                            bh2,
                            k.turn == atk_c,
                            pack_hand(atk_h),
                            pack_hand(def_h),
                            0,
                            INF,
                            MateLen::MINUS_1,
                            plen,
                            MateLen::UNBOUNDED_PLUS_1,
                            1,
                            mv,
                            use_dom,
                        );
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
            if hd {
                stats.ghi_aborts += 1;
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
            if need_initial_verify {
                // Disproven at `norm_ub` when no valid initial proof existed.
                stats.disproof_entries = bounds.disproof_entries();
                stats.proof_entries = bounds.proof_entries();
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
            stats.disproof_entries = bounds.disproof_entries();
            stats.proof_entries = bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: None,
                stats,
            };
        } else {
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
