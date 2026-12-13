//! Phase S: KomoringHeights v1.1.0-inspired depth-bounded df-pn+
//! shortest-mate search with upper/lower ply-bound transposition tables,
//! finite vs unconditional disproof separation, GHI-safe repetition
//! provenance, and `ProofDag` guidance.

use crate::board::{Board, Move, Z_SQ, Z_TURN};
use crate::control::{Control, StopReason};
use crate::dfpn::frontier_witness::FrontierHints;
use crate::dfpn::{gen_moves, INF};
use crate::movegen::{can_drop_check_of_kind, checking_moves, in_check, is_mated};
use crate::piece::{Color, HandKind, Piece};
use crate::proof::{
    check_proof_dag_for_controlled, copy_subdag_into, hands_within_standard_bounds,
    index_proof_dag_controlled, verify_and_index_proof_dag_strict, verify_proof_dag_covering,
    BoardCoreKey, ExactBoardKey, Proof, ProofDag, ProofId,
};
use crate::solver::verify_pv_for;
use crate::tt_dfpn::{
    adjust_atk_hand_back_or, adjust_def_hand_back_and, hand_geq, pack_hand, unpack_hand, MAX_HAND,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

#[path = "shortest_tt.rs"]
pub(crate) mod shortest_tt;

const EST_DEPTH: usize = 3;
const EST_BUDGET: u64 = 1200;
const EST_CLAMP: u32 = 1_000_000;
const BATCH: usize = 6;
const DEFAULT_ARENA_CAP: usize = 2_000_000;

fn sat_add(a: u32, b: u32) -> u32 {
    a.saturating_add(b).min(INF)
}

fn board_only_key(board: &Board) -> u64 {
    let mut h = 0u64;
    for (i, sq) in board.squares.iter().enumerate() {
        if let Some(p) = sq {
            h ^= Z_SQ[p.kind.index() * 2 + (p.color == Color::White) as usize][i];
        }
    }
    if board.turn == Color::White {
        h ^= Z_TURN;
    }
    h
}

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
    /// True iff the `ExactMinimal` lower-bound disproof (or `best_plies == 1`
    /// trivial minimality) passed independent certificate verification.
    pub disproof_cert_verified: bool,
    /// Number of times an `ExactMinimal` promotion was downgraded to
    /// `Incomplete` because bounded disproof certificate extraction or
    /// independent replay verification did not succeed.
    pub disproof_cert_downgrades: u64,
    /// Number of recorded AND-node choices in the verified
    /// [`BoundedDisproofCertificate`] (0 for `best_plies == 1` or unverified).
    pub disproof_cert_nodes: usize,
}

/// Maximum depth (in plies) accepted by [`verify_bounded_disproof_certificate`].
/// Covers 1525-ply Mikrokosmos-class problems with margin while bounding
/// recursion stack depth.
pub const MAX_BOUNDED_CERT_DEPTH: usize = 2048;

/// Step cap for bounded disproof certificate extraction + independent replay
/// verification at the `ExactMinimal` promotion gate.
const DISPROOF_CERT_STEP_CAP: u64 = 4_000_000;

/// Memory cap (bytes) for bounded disproof certificate extraction +
/// independent replay verification at the `ExactMinimal` promotion gate.
const DISPROOF_CERT_MEM_CAP: usize = 256 * 1024 * 1024;

/// A finite-horizon defender strategy certifying `¬StrictMate(root, max_plies)`.
///
/// Soundness property: if legal evasion `mv` defends AND position `b` at
/// horizon `r_max` (`¬StrictMate(b.apply(mv), r_max - 1)`), then `mv` also
/// defends `b` at every smaller horizon `r <= r_max`. Consequently a single
/// chosen legal evasion per AND position (`choices: HashMap<ExactBoardKey, Move>`)
/// suffices without indexing by `(board, rem)`.
///
/// Verify with [`verify_bounded_disproof_certificate`]: verification replays
/// real board transitions without consulting any transposition table, hand
/// dominance, or hash-only identity.
/// Sound hand-dominance envelope for a bounded disproof (`¬StrictMate(b, rem)`)
/// at a fixed `(squares, turn)` ([`BoardCoreKey`]), dual to [`crate::proof::StrictHandEnvelope`].
///
/// Invariant: any board with the exact same `(squares, turn)` whose attacker
/// hand is component-wise `<= atk_cap` and whose defender hand is component-wise
/// `>= def_need` satisfies `¬StrictMate(b', rem)`. Always falls back to exact
/// hands whenever the attacker king is on the board (double-king) or when
/// either hand exceeds standard 40-piece bounds (`MAX_HAND`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DisproofHandEnvelope {
    pub atk_cap: u32,
    pub def_need: u32,
}

impl DisproofHandEnvelope {
    #[inline]
    pub(crate) fn exact(board: &Board, attacker: Color) -> Self {
        Self {
            atk_cap: pack_hand(board.hand(attacker)),
            def_need: pack_hand(board.hand(attacker.opp())),
        }
    }

    #[inline]
    pub(crate) fn covers(self, cur_atk: u32, cur_def: u32) -> bool {
        hand_geq(self.atk_cap, cur_atk) && hand_geq(cur_def, self.def_need)
    }

    #[inline]
    pub(crate) fn dominates(self, other: Self) -> bool {
        hand_geq(self.atk_cap, other.atk_cap) && hand_geq(other.def_need, self.def_need)
    }

    #[inline]
    pub(crate) fn for_rem_zero(board: &Board, attacker: Color) -> Self {
        if board.king_sq(attacker).is_some() || !hands_within_standard_bounds(board) {
            return Self::exact(board, attacker);
        }
        Self {
            atk_cap: pack_hand(&MAX_HAND),
            def_need: 0,
        }
    }

    pub(crate) fn for_and_leaf(
        board: &Board,
        attacker: Color,
        real: &[Move],
        inter: &[Move],
    ) -> Self {
        if board.king_sq(attacker).is_some()
            || !hands_within_standard_bounds(board)
            || board.turn != attacker.opp()
        {
            return Self::exact(board, attacker);
        }
        if !real.is_empty() {
            return Self {
                atk_cap: pack_hand(&MAX_HAND),
                def_need: 0,
            };
        }
        if let Some(mv) = inter.first() {
            if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
                let mut def_need = [0u8; 7];
                def_need[hk as usize] = 1;
                return Self {
                    atk_cap: pack_hand(&MAX_HAND),
                    def_need: pack_hand(&def_need),
                };
            }
        }
        Self::exact(board, attacker)
    }

    pub(crate) fn for_and_choice(
        board: &Board,
        attacker: Color,
        mv: Move,
        captured: Option<Piece>,
        child_env: Self,
    ) -> Self {
        if board.king_sq(attacker).is_some()
            || !hands_within_standard_bounds(board)
            || board.turn != attacker.opp()
        {
            return Self::exact(board, attacker);
        }
        let raw_cdef = unpack_hand(child_env.def_need);
        if mv.from.is_none() {
            if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
                if raw_cdef[hk as usize] >= MAX_HAND[hk as usize] {
                    return Self::exact(board, attacker);
                }
            }
        }
        let mut def_need = adjust_def_hand_back_and(mv, captured, raw_cdef);
        if mv.from.is_none() {
            if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
                let k = hk as usize;
                if def_need[k] < 1 {
                    def_need[k] = 1;
                }
            }
        }
        let atk_cap = unpack_hand(child_env.atk_cap);
        let cur_atk = *board.hand(attacker);
        let cur_def = *board.hand(attacker.opp());
        for k in 0..7 {
            if atk_cap[k] < cur_atk[k] || def_need[k] > cur_def[k] {
                return Self::exact(board, attacker);
            }
        }
        Self {
            atk_cap: child_env.atk_cap,
            def_need: pack_hand(&def_need),
        }
    }

    pub(crate) fn for_or(
        board: &Board,
        attacker: Color,
        checks_with_envs: &[(Move, Option<Piece>, Self)],
    ) -> Self {
        if board.king_sq(attacker).is_some()
            || !hands_within_standard_bounds(board)
            || board.turn != attacker
        {
            return Self::exact(board, attacker);
        }
        let cur_atk = *board.hand(attacker);
        let cur_def = *board.hand(attacker.opp());
        let mut atk_cap = MAX_HAND;
        let mut def_need = [0u8; 7];
        for &(mv, captured, cenv) in checks_with_envs {
            let c_cap = unpack_hand(cenv.atk_cap);
            let c_need = unpack_hand(cenv.def_need);
            if let Some(p) = captured {
                if let Some(hk) = p.kind.as_hand_kind() {
                    // Guard against saturating_sub(1) aliasing 0 -> 0 after capture.
                    if c_cap[hk as usize] == 0 {
                        return Self::exact(board, attacker);
                    }
                }
            }
            let adj = adjust_atk_hand_back_or(mv, captured, c_cap);
            for k in 0..7 {
                if adj[k] < atk_cap[k] {
                    atk_cap[k] = adj[k];
                }
                if c_need[k] > def_need[k] {
                    def_need[k] = c_need[k];
                }
            }
        }
        for (k, &hk) in HandKind::ALL.iter().enumerate() {
            if cur_atk[k] == 0 && can_drop_check_of_kind(board, hk) {
                atk_cap[k] = 0;
            }
            if atk_cap[k] < cur_atk[k] || def_need[k] > cur_def[k] {
                return Self::exact(board, attacker);
            }
        }
        Self {
            atk_cap: pack_hand(&atk_cap),
            def_need: pack_hand(&def_need),
        }
    }
}

/// A finite-horizon defender strategy certifying `¬StrictMate(root, max_plies)`.
///
/// Soundness property: if legal evasion `mv` defends AND position `b` at
/// horizon `r_max` (`¬StrictMate(b.apply(mv), r_max - 1)`), then `mv` also
/// defends `b` at every smaller horizon `r <= r_max`.
///
/// Each AND board core (`BoardCoreKey`: exact 81-square array + side to move,
/// zero hash-only identity) maps to a compact list of `(atk_cap_hint,
/// def_need_hint, mv)` dispatch entries. The independent verifier
/// [`verify_bounded_disproof_certificate`] NEVER trusts the stored hand hints
/// as proof: it only uses them to select a single legal evasion `mv`, then
/// replays real board transitions and recomputes [`DisproofHandEnvelope`] from
/// the leaves bottom-up without consulting any transposition table.
#[derive(Clone)]
pub struct BoundedDisproofCertificate {
    pub(crate) attacker: Color,
    pub(crate) max_plies: usize,
    /// AND-node board core -> dispatch list `(rem_hint, atk_cap_hint, def_need_hint, mv)`.
    pub(crate) choices: HashMap<BoardCoreKey, Vec<(u16, u32, u32, Move)>>,
}

impl BoundedDisproofCertificate {
    pub fn attacker(&self) -> Color {
        self.attacker
    }

    pub fn max_plies(&self) -> usize {
        self.max_plies
    }

    /// Total number of recorded AND-node defence choice entries.
    pub fn len(&self) -> usize {
        self.choices.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.choices.is_empty()
    }
}

const MAX_DISPROOF_ENV_PER_CORE: usize = 32;

#[inline]
#[allow(clippy::too_many_arguments)]
pub(crate) fn disproof_env_lookup(
    core_key: &BoardCoreKey,
    exact_key: &ExactBoardKey,
    cur_atk: u32,
    cur_def: u32,
    rem: u16,
    use_env: bool,
    env_memo: &HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>>,
    exact_memo: &HashMap<ExactBoardKey, u16>,
) -> Option<DisproofHandEnvelope> {
    if use_env {
        if let Some(entries) = env_memo.get(core_key) {
            for &(r, env) in entries {
                if r >= rem && env.covers(cur_atk, cur_def) {
                    return Some(env);
                }
            }
        }
    }
    if exact_memo.get(exact_key).is_some_and(|&r| r >= rem) {
        return Some(DisproofHandEnvelope {
            atk_cap: cur_atk,
            def_need: cur_def,
        });
    }
    None
}

#[inline]
pub(crate) fn disproof_env_store(
    core_key: BoardCoreKey,
    exact_key: ExactBoardKey,
    rem: u16,
    env: DisproofHandEnvelope,
    use_env: bool,
    env_memo: &mut HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>>,
    exact_memo: &mut HashMap<ExactBoardKey, u16>,
) {
    if use_env {
        let slot = env_memo.entry(core_key).or_default();
        for &(r, e) in slot.iter() {
            if r >= rem && e.dominates(env) {
                return;
            }
        }
        slot.retain(|&(r, e)| !(rem >= r && env.dominates(e)));
        if slot.len() < MAX_DISPROOF_ENV_PER_CORE {
            slot.push((rem, env));
            return;
        }
    }
    exact_memo
        .entry(exact_key)
        .and_modify(|r| *r = (*r).max(rem))
        .or_insert(rem);
}

/// Independently verify a [`BoundedDisproofCertificate`] for `(root, max_plies)`
/// by replaying real board transitions (`Board::make_move` / `unmake_move`)
/// keyed by [`BoardCoreKey`] / [`ExactBoardKey`]. Uses no transposition table
/// and no hash-only identity; hand-dominance envelopes are recomputed
/// independently from leaves bottom-up and disabled on double-king or
/// out-of-bounds positions.
///
/// Returns `Ok(true)` iff `cert` proves `¬StrictMate(root, max_plies)`.
pub fn verify_bounded_disproof_certificate(
    root: &Board,
    max_plies: usize,
    cert: &BoundedDisproofCertificate,
    ctl: &mut Control,
) -> Result<bool, StopReason> {
    if cert.attacker != root.turn
        || cert.max_plies != max_plies
        || max_plies > MAX_BOUNDED_CERT_DEPTH
    {
        return Ok(false);
    }
    if max_plies == 0 {
        return Ok(true);
    }
    let mut verified_or: HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>> = HashMap::new();
    let mut verified_and: HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>> = HashMap::new();
    let mut exact_or: HashMap<ExactBoardKey, u16> = HashMap::new();
    let mut exact_and: HashMap<ExactBoardKey, u16> = HashMap::new();
    let mut work = root.clone();
    Ok(verify_bounded_disproof_rec(
        &mut work,
        true,
        max_plies as u16,
        cert,
        &mut verified_or,
        &mut verified_and,
        &mut exact_or,
        &mut exact_and,
        ctl,
    )?
    .is_some())
}

pub(crate) fn verify_rem1_or_disproof(
    board: &mut Board,
    attacker: Color,
) -> Option<DisproofHandEnvelope> {
    if board.turn != attacker {
        return None;
    }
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
fn verify_bounded_disproof_rec(
    board: &mut Board,
    is_or: bool,
    rem: u16,
    cert: &BoundedDisproofCertificate,
    verified_or: &mut HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>>,
    verified_and: &mut HashMap<BoardCoreKey, Vec<(u16, DisproofHandEnvelope)>>,
    exact_or: &mut HashMap<ExactBoardKey, u16>,
    exact_and: &mut HashMap<ExactBoardKey, u16>,
    ctl: &mut Control,
) -> Result<Option<DisproofHandEnvelope>, StopReason> {
    ctl.step()?;
    let core_sz = std::mem::size_of::<BoardCoreKey>() + 64;
    let exact_sz = std::mem::size_of::<ExactBoardKey>() + std::mem::size_of::<u16>();
    let memo_bytes = (verified_or.len() + verified_and.len())
        .saturating_mul(core_sz)
        .saturating_add((exact_or.len() + exact_and.len()).saturating_mul(exact_sz));
    ctl.check_memory(memo_bytes)?;

    let use_env = hands_within_standard_bounds(board) && board.king_sq(cert.attacker).is_none();

    if is_or {
        if rem == 0 {
            return Ok(Some(DisproofHandEnvelope::for_rem_zero(
                board,
                cert.attacker,
            )));
        }
        if board.turn != cert.attacker {
            return Ok(None);
        }
        if rem == 1 {
            // Fast 1-ply leaf: verify directly without bloating `verified_or`.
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
                    return Ok(None);
                }
                let cenv = DisproofHandEnvelope::for_and_leaf(board, cert.attacker, &real, &inter);
                board.unmake_move(mv, undo);
                envs_buf.push((mv, captured, cenv));
            }
            return Ok(Some(DisproofHandEnvelope::for_or(
                board,
                cert.attacker,
                &envs_buf,
            )));
        }
        let core_key = BoardCoreKey::from_board(board);
        let exact_key = ExactBoardKey::from_board(board);
        let cur_atk = pack_hand(board.hand(cert.attacker));
        let cur_def = pack_hand(board.hand(cert.attacker.opp()));
        if let Some(env) = disproof_env_lookup(
            &core_key,
            &exact_key,
            cur_atk,
            cur_def,
            rem,
            use_env,
            verified_or,
            exact_or,
        ) {
            return Ok(Some(env));
        }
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
            let sub = verify_bounded_disproof_rec(
                board,
                false,
                rem - 1,
                cert,
                verified_or,
                verified_and,
                exact_or,
                exact_and,
                ctl,
            );
            board.unmake_move(mv, undo);
            match sub? {
                Some(cenv) => envs_buf.push((mv, captured, cenv)),
                None => return Ok(None),
            }
        }
        let env = DisproofHandEnvelope::for_or(board, cert.attacker, &envs_buf);
        disproof_env_store(
            core_key,
            exact_key,
            rem,
            env,
            use_env,
            verified_or,
            exact_or,
        );
        Ok(Some(env))
    } else {
        if board.turn == cert.attacker {
            return Ok(None);
        }
        let (real, inter) = crate::movegen::evasion_moves(board);
        if rem <= 1 {
            if real.is_empty() && inter.is_empty() {
                return Ok(None);
            }
            return Ok(Some(DisproofHandEnvelope::for_and_leaf(
                board,
                cert.attacker,
                &real,
                &inter,
            )));
        }
        if rem == 2 {
            // 2-ply leaf: independently verify there exists a legal evasion
            // after which the attacker has no 1-ply mate (no `cert.choices`
            // entry or memo bloat needed for shallow 2-ply leaves).
            for &mv in real.iter().chain(inter.iter()) {
                let captured = if mv.from.is_some() {
                    board.squares[mv.to as usize]
                } else {
                    None
                };
                let undo = board.make_move(mv);
                let cenv_opt = verify_rem1_or_disproof(board, cert.attacker);
                board.unmake_move(mv, undo);
                if let Some(cenv) = cenv_opt {
                    return Ok(Some(DisproofHandEnvelope::for_and_choice(
                        board,
                        cert.attacker,
                        mv,
                        captured,
                        cenv,
                    )));
                }
            }
            return Ok(None);
        }
        let core_key = BoardCoreKey::from_board(board);
        let exact_key = ExactBoardKey::from_board(board);
        let cur_atk = pack_hand(board.hand(cert.attacker));
        let cur_def = pack_hand(board.hand(cert.attacker.opp()));
        if let Some(env) = disproof_env_lookup(
            &core_key,
            &exact_key,
            cur_atk,
            cur_def,
            rem,
            use_env,
            verified_and,
            exact_and,
        ) {
            return Ok(Some(env));
        }
        let Some(entries) = cert.choices.get(&core_key) else {
            return Ok(None);
        };
        let mv = if use_env {
            entries
                .iter()
                .find(|&&(r_hint, h_atk, h_def, _)| {
                    r_hint >= rem && hand_geq(h_atk, cur_atk) && hand_geq(cur_def, h_def)
                })
                .map(|&(_, _, _, m)| m)
        } else {
            entries
                .iter()
                .find(|&&(r_hint, h_atk, h_def, _)| {
                    r_hint >= rem && h_atk == cur_atk && h_def == cur_def
                })
                .map(|&(_, _, _, m)| m)
        };
        let Some(mv) = mv else {
            return Ok(None);
        };
        if !real.contains(&mv) && !inter.contains(&mv) {
            return Ok(None);
        }
        let captured = if mv.from.is_some() {
            board.squares[mv.to as usize]
        } else {
            None
        };
        let undo = board.make_move(mv);
        let sub = verify_bounded_disproof_rec(
            board,
            true,
            rem - 1,
            cert,
            verified_or,
            verified_and,
            exact_or,
            exact_and,
            ctl,
        );
        board.unmake_move(mv, undo);
        match sub? {
            Some(cenv) => {
                let env =
                    DisproofHandEnvelope::for_and_choice(board, cert.attacker, mv, captured, cenv);
                disproof_env_store(
                    core_key,
                    exact_key,
                    rem,
                    env,
                    use_env,
                    verified_and,
                    exact_and,
                );
                Ok(Some(env))
            }
            None => Ok(None),
        }
    }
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
/// A certified unbounded disproof fact transferred verbatim from the
/// proof TT (Method A). Keyed by board hashes with attacker-relative
/// packed hand bounds, exactly as stored in the proof TT entry: the
/// fact covers a query position with the same board whose attacker
/// hand is component-wise `<= hand_atk` and whose defender hand is
/// component-wise `>= hand_def` (the proof TT's own dominance
/// coverage rule). The bounds are never widened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransferredDisproof {
    pub key_lo: u64,
    pub key_hi: u64,
    pub is_or: bool,
    pub hand_atk: u32,
    pub hand_def: u32,
    pub best_mv: Option<Move>,
}

pub struct SharedBounds {
    attacker: Color,
    entries: HashMap<ExactBoardKey, BoundEntry>,
    dom: HashMap<u64, Vec<BoundedDomEntry>>,
    proofs: HashMap<ExactBoardKey, IndexedProof>,
    use_dominance: bool,
    transferred: Vec<TransferredDisproof>,
}

impl SharedBounds {
    pub fn new(attacker: Color, use_dominance: bool) -> Self {
        Self {
            attacker,
            entries: HashMap::new(),
            dom: HashMap::new(),
            proofs: HashMap::new(),
            use_dominance,
            transferred: Vec::new(),
        }
    }

    /// Record a certified unbounded disproof transferred verbatim
    /// from the proof TT (Method A). The only producer is
    /// `TtSolver::export_disproof_facts`, which exports live terminal
    /// (`dn == 0`, `pn != 0`) entries only, so no estimate ever enters
    /// through this path.
    ///
    /// Soundness basis: a `dn == 0` entry is stored only from a clear
    /// aggregation (every child certified with `dh` present and no
    /// history dependence) or from a true leaf, and the store path
    /// forces the history-dependence flag off for terminal values, so
    /// repetition-derived disproofs — generated history-dependent and
    /// never satisfying the clear condition — cannot be among the
    /// exported facts. The facts are seeded into every minimization
    /// iteration's `BoundedTt` by `seed_bounds_into_tt` with
    /// `disproven_len = MateLen::UNBOUNDED`, under the same dominance
    /// coverage rule the proof TT itself used; the bounds are never
    /// widened.
    ///
    /// Residual risk: unlike [`SharedBounds::record_verified_disproof`]
    /// and the `CertifiedAcyclic` seeding path, this transfer performs
    /// no independent certificate re-verification at record time; it
    /// relies on the proof TT's store discipline — the same trust the
    /// engine itself places in its internal disproof lookups, but
    /// weaker than the root `NoMate` verification boundary, which
    /// re-verifies a `DisproofCertificate` without consulting the TT.
    /// If the proof TT's history-dependence propagation or hand-bounds
    /// composition contained an implementation error, this path has no
    /// independent check that would catch it. The exposure is limited
    /// to the minimality claim (L2): the root verdict (mate existence,
    /// L1) and the certified upper bound never depend on the seeds,
    /// because every bound improvement in the minimization loop still
    /// passes the proof-DAG verification; a wrong seed can only make
    /// the bounded search report a disproof at `best - 2` that does
    /// not hold, i.e. corrupt `pv_minimal`. Note also that
    /// dominance-routed disproofs are conditionally sound under the
    /// GHI stopgap (AGENTS.md Theorem 2 caveat).
    ///
    /// The transfer is gated by `DfpnSolver::set_tt_disproof_transfer`
    /// (default on, adopted after the 50-problem benchmark in
    /// Issue #25 comment 7391190509).
    pub(crate) fn record_transferred_disproof(&mut self, fact: TransferredDisproof) {
        self.transferred.push(fact);
    }

    pub(crate) fn transferred_disproofs(&self) -> &[TransferredDisproof] {
        &self.transferred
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
        let mut checker =
            BoundedDfpn::new(board, root_is_attacker, dlen, &mut isolated, false, ctl);
        if checker.nodes[0].state != NodeState::Terminal && !checker.aborted {
            checker.search(0, INF, INF);
        }
        if let Some(reason) = checker.stop_reason {
            return Err(reason);
        }
        let verified = checker.nodes[0].dn == 0 && checker.nodes[0].rep_deps.is_empty();
        if verified {
            let final_dlen = checker.nodes[0].disproven_len.max(dlen);
            self.record_disproof(board, final_dlen);
        }
        Ok(verified)
    }

    pub(crate) fn record_certified_unbounded_disproof(&mut self, board: &Board) {
        self.record_disproof(board, MateLen::UNBOUNDED);
    }

    fn record_unbounded_disproof(&mut self, board: &Board) {
        self.record_disproof(board, MateLen::UNBOUNDED);
    }

    /// Default maximum non-root disproof entries retained in `SharedBounds`
    /// (matching Method A's transfer cap). With persistent `BoundedTt`
    /// (Track A), the TT itself retains millions of disproofs in fixed memory;
    /// capping `SharedBounds` prevents unbounded `ExactBoardKey` +
    /// `BoundedDomEntry` heap growth (e.g., `z038` reaching 561 MiB RSS in 20s).
    /// Override via `RT_SHARED_BOUNDS_CAP` for speed/memory ablation experiments.
    const DEFAULT_MAX_NON_ROOT_DISPROOFS: usize = 16_384;

    pub(super) fn max_non_root_disproofs() -> usize {
        use std::sync::OnceLock;
        static CAP: OnceLock<usize> = OnceLock::new();
        *CAP.get_or_init(|| {
            std::env::var("RT_SHARED_BOUNDS_CAP")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(Self::DEFAULT_MAX_NON_ROOT_DISPROOFS)
        })
    }

    fn record_disproof(&mut self, board: &Board, dlen: MateLen) {
        self.record_disproof_with_priority(board, dlen, true);
    }

    fn record_disproof_non_root(&mut self, board: &Board, dlen: MateLen) {
        self.record_disproof_with_priority(board, dlen, false);
    }

    fn record_disproof_with_priority(&mut self, board: &Board, dlen: MateLen, force: bool) {
        if dlen == MateLen::MINUS_1 {
            return;
        }
        let key = ExactBoardKey::from_board(board);
        if !force
            && self.entries.len() >= Self::max_non_root_disproofs()
            && !self.entries.contains_key(&key)
        {
            return;
        }
        let entry = self.entries.entry(key).or_default();
        if entry.proven_len <= dlen {
            // Never violate disproven_len < proven_len.
            return;
        }
        if dlen > entry.disproven_len {
            entry.disproven_len = dlen;
        }
        if self.use_dominance {
            let bkey = board_only_key(board);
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
            let bkey = board_only_key(board);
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

    fn disproven_bound(&self, board: &Board, key: &ExactBoardKey) -> MateLen {
        let mut best = self
            .entries
            .get(key)
            .map_or(MateLen::MINUS_1, |e| e.disproven_len);
        if self.use_dominance {
            let bkey = board_only_key(board);
            if let Some(list) = self.dom.get(&bkey) {
                let atk = board.hand(self.attacker);
                let def = board.hand(self.attacker.opp());
                for e in list {
                    if e.turn == board.turn
                        && e.squares == board.squares
                        && hand_leq(atk, &e.atk)
                        && hand_leq(&e.def, def)
                        && e.disproven_len > best
                    {
                        best = e.disproven_len;
                    }
                }
            }
        }
        best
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

// Payloads are consumed by `BoundedDfpn::extract_proof_dag`, retained for
// the arena engine's verifier role (see the note on `extract_proof_dag`).
#[allow(dead_code)]
#[derive(Clone)]
enum BoundedLeafProof {
    Mated,
    OnePly(Move),
    Tree(Proof),
    SubDag(Arc<ProofDag>, ProofId),
}

#[derive(Clone, PartialEq)]
enum NodeState {
    Unexpanded,
    Expanded {
        moves: Vec<Move>,
        children: Vec<(Move, usize)>,
    },
    Terminal,
}

#[derive(Clone)]
struct BNode {
    board: Board,
    key: ExactBoardKey,
    rem: MateLen,
    attacker: bool,
    pn: u32,
    dn: u32,
    state: NodeState,
    proven_len: MateLen,
    disproven_len: MateLen,
    /// Sorted-free set of `(recursion_depth, exact_board_key)` ancestors on the
    /// active stack whose path-repetition leaves contributed to this disproof.
    /// Empty iff the disproof is independent of all ancestors above this node.
    rep_deps: Vec<(usize, ExactBoardKey)>,
    leaf_proof: Option<BoundedLeafProof>,
}

struct EstOut {
    pn: u32,
    dn: u32,
    proof: Option<(usize, Proof)>,
    rep_deps: Vec<(usize, ExactBoardKey)>,
}

#[allow(clippy::too_many_arguments)]
fn bounded_estimate(
    board: &Board,
    attacker: bool,
    rem: MateLen,
    depth: usize,
    ctl: &mut Control,
    path_keys: &mut Vec<ExactBoardKey>,
    bounds: &SharedBounds,
    hints: &mut FrontierHints,
) -> EstOut {
    if ctl.step().is_err() {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    let bkey = ExactBoardKey::from_board(board);
    if let Some(rd) = path_keys.iter().position(|&k| k == bkey) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: vec![(rd, bkey)],
        };
    }
    if !attacker && is_mated(board) {
        return EstOut {
            pn: 0,
            dn: INF,
            proof: Some((0, Proof::Mated)),
            rep_deps: Vec::new(),
        };
    }
    if rem <= MateLen::ZERO {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if rem <= bounds.disproven_bound(board, &bkey) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if cfg!(feature = "research-frontier-witness")
        && depth == 0
        && rem > MateLen::ZERO
        && hints.has_witness(board, attacker)
    {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    let moves = gen_moves(board, attacker);
    hints.generated += 1;
    if cfg!(feature = "research-frontier-witness") && depth == 0 {
        hints.remember(board, attacker, &moves);
    }
    if moves.is_empty() {
        return if attacker {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: Vec::new(),
            }
        } else if in_check(board, board.turn) {
            EstOut {
                pn: 0,
                dn: INF,
                proof: Some((0, Proof::Mated)),
                rep_deps: Vec::new(),
            }
        } else {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: Vec::new(),
            }
        };
    }
    if !attacker && rem <= MateLen::from_plies(1) {
        return EstOut {
            pn: INF,
            dn: 0,
            proof: None,
            rep_deps: Vec::new(),
        };
    }
    if depth == 0 {
        return EstOut {
            pn: 1,
            dn: 1,
            proof: None,
            rep_deps: Vec::new(),
        };
    }

    let cur_depth = path_keys.len();
    path_keys.push(bkey);
    let rem_c = rem.sub_plies(1);
    let mut out = if attacker {
        let mut pn = INF;
        let mut dn = 0u32;
        let mut proven: Option<(usize, Proof)> = None;
        let mut all_reps: Vec<(usize, ExactBoardKey)> = Vec::new();
        let mut aborted_loop = false;
        for mv in moves {
            if ctl.stop_reason().is_some() {
                aborted_loop = true;
                break;
            }
            let cb = board.apply(mv);
            let c = bounded_estimate(&cb, false, rem_c, depth - 1, ctl, path_keys, bounds, hints);
            for dep in c.rep_deps {
                if dep.0 < cur_depth && !all_reps.contains(&dep) {
                    all_reps.push(dep);
                }
            }
            if ctl.stop_reason().is_some() {
                aborted_loop = true;
                break;
            }
            if c.pn == 0 {
                if let Some((cp, cproof)) = c.proof {
                    let cand = (
                        1 + cp,
                        Proof::Attack {
                            mv,
                            child: Box::new(cproof),
                        },
                    );
                    if proven.as_ref().is_none_or(|(bp, _)| cand.0 < *bp) {
                        proven = Some(cand);
                    }
                }
                pn = 0;
                dn = INF;
                break;
            }
            if c.pn < pn {
                pn = c.pn;
            }
            dn = sat_add(dn, c.dn);
        }
        if pn == 0 {
            EstOut {
                pn: 0,
                dn: INF,
                proof: proven,
                rep_deps: Vec::new(),
            }
        } else if dn == 0 && !aborted_loop {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: all_reps,
            }
        } else {
            EstOut {
                pn: pn.clamp(1, EST_CLAMP),
                dn: dn.clamp(1, EST_CLAMP),
                proof: None,
                rep_deps: Vec::new(),
            }
        }
    } else {
        let mut pn = 0u32;
        let mut dn = INF;
        let mut disproven_reps: Option<Vec<(usize, ExactBoardKey)>> = None;
        let mut all_proven = true;
        let mut max_plies = 0usize;
        let mut replies: Vec<(Move, Proof)> = Vec::with_capacity(moves.len());
        for mv in moves {
            if ctl.stop_reason().is_some() {
                all_proven = false;
                break;
            }
            let cb = board.apply(mv);
            let c = bounded_estimate(&cb, true, rem_c, depth - 1, ctl, path_keys, bounds, hints);
            if ctl.stop_reason().is_some() {
                all_proven = false;
                break;
            }
            if c.dn == 0 {
                let mut deps = Vec::new();
                for dep in c.rep_deps {
                    if dep.0 < cur_depth && !deps.contains(&dep) {
                        deps.push(dep);
                    }
                }
                disproven_reps = Some(deps);
                all_proven = false;
                break;
            }
            if c.dn < dn {
                dn = c.dn;
            }
            pn = sat_add(pn, c.pn);
            if c.pn == 0 {
                if let Some((cp, cproof)) = c.proof {
                    if 1 + cp > max_plies {
                        max_plies = 1 + cp;
                    }
                    replies.push((mv, cproof));
                } else {
                    all_proven = false;
                }
            } else {
                all_proven = false;
            }
        }
        if let Some(deps) = disproven_reps {
            EstOut {
                pn: INF,
                dn: 0,
                proof: None,
                rep_deps: deps,
            }
        } else if all_proven {
            EstOut {
                pn: 0,
                dn: INF,
                proof: Some((max_plies, Proof::Defend { replies })),
                rep_deps: Vec::new(),
            }
        } else {
            EstOut {
                pn: pn.clamp(1, EST_CLAMP),
                dn: dn.clamp(1, EST_CLAMP),
                proof: None,
                rep_deps: Vec::new(),
            }
        }
    };
    path_keys.pop();
    if out.pn == 0 && out.proof.is_none() {
        out.pn = 1;
        out.dn = 1;
    }
    out
}

struct BoundedDfpn<'a, 'c> {
    nodes: Vec<BNode>,
    arena_index: HashMap<(ExactBoardKey, MateLen), usize>,
    on_path: HashSet<usize>,
    path_keys: Vec<ExactBoardKey>,
    bounds: &'a mut SharedBounds,
    use_proof_guidance: bool,
    hints: FrontierHints,
    ctl: &'a mut Control<'c>,
    visits: u64,
    est_nodes: u64,
    proof_reuse_hits: u64,
    disproof_reuse_hits: u64,
    // Read by the minimization loop before the BoundedTtDfpn port; the TT
    // engine folds path-guard aborts into its `hd` result flag instead.
    #[allow(dead_code)]
    ghi_aborts: u64,
    ghi_repairs: u64,
    aborted: bool,
    stop_reason: Option<StopReason>,
}

impl<'a, 'c> BoundedDfpn<'a, 'c> {
    fn new(
        board: &Board,
        root_is_attacker: bool,
        rem: MateLen,
        bounds: &'a mut SharedBounds,
        use_proof_guidance: bool,
        ctl: &'a mut Control<'c>,
    ) -> Self {
        let mut s = Self {
            nodes: Vec::new(),
            arena_index: HashMap::new(),
            on_path: HashSet::new(),
            path_keys: Vec::new(),
            bounds,
            use_proof_guidance,
            hints: FrontierHints::default(),
            ctl,
            visits: 0,
            est_nodes: 0,
            proof_reuse_hits: 0,
            disproof_reuse_hits: 0,
            ghi_aborts: 0,
            ghi_repairs: 0,
            aborted: false,
            stop_reason: None,
        };
        let root_idx = s.create_node(board.clone(), root_is_attacker, rem, true);
        debug_assert_eq!(root_idx, 0);
        s
    }

    fn check_budget(&mut self) -> bool {
        if self.aborted {
            return false;
        }
        if self.nodes.len() > DEFAULT_ARENA_CAP {
            self.aborted = true;
            self.stop_reason = Some(StopReason::MemoryBudget);
            return false;
        }
        if let Err(reason) = self.ctl.step() {
            self.aborted = true;
            self.stop_reason = Some(reason);
            return false;
        }
        true
    }

    fn rep_deps_match_path(&self, deps: &[(usize, ExactBoardKey)]) -> bool {
        deps.iter()
            .all(|(rd, rkey)| self.path_keys.get(*rd) == Some(rkey))
    }

    fn get_or_make_child(&mut self, parent_idx: usize, mv: Move) -> usize {
        let child_board = self.nodes[parent_idx].board.apply(mv);
        let attacker = !self.nodes[parent_idx].attacker;
        let rem = self.nodes[parent_idx].rem.sub_plies(1);
        let key = ExactBoardKey::from_board(&child_board);

        // Path repetition takes precedence: repetition on current stack is a
        // path-dependent leaf anchored at its ancestor depth.
        if let Some(rd) = self.path_keys.iter().position(|&k| k == key) {
            let idx = self.nodes.len();
            self.nodes.push(BNode {
                board: child_board,
                key,
                rem,
                attacker,
                pn: INF,
                dn: 0,
                state: NodeState::Terminal,
                proven_len: MateLen::UNBOUNDED_PLUS_1,
                disproven_len: rem,
                rep_deps: vec![(rd, key)],
                leaf_proof: None,
            });
            return idx;
        }

        if let Some(&existing) = self.arena_index.get(&(key, rem)) {
            if self.nodes[existing].attacker == attacker {
                let valid =
                    if self.nodes[existing].dn == 0 && !self.nodes[existing].rep_deps.is_empty() {
                        self.rep_deps_match_path(&self.nodes[existing].rep_deps)
                    } else {
                        true
                    };
                if valid {
                    return existing;
                }
                // Cross-path repetition mismatch: create unshared node on this path.
                self.ghi_repairs += 1;
                return self.create_node(child_board, attacker, rem, false);
            }
        }

        self.create_node(child_board, attacker, rem, true)
    }

    fn create_node(&mut self, board: Board, attacker: bool, rem: MateLen, register: bool) -> usize {
        let key = ExactBoardKey::from_board(&board);
        let idx = self.nodes.len();

        let (
            mut pn,
            mut dn,
            mut state,
            mut proven_len,
            mut disproven_len,
            mut rep_deps,
            mut leaf_proof,
        ) = (
            1u32,
            1u32,
            NodeState::Unexpanded,
            MateLen::UNBOUNDED_PLUS_1,
            MateLen::MINUS_1,
            Vec::new(),
            None,
        );

        if !attacker && is_mated(&board) {
            pn = 0;
            dn = INF;
            state = NodeState::Terminal;
            proven_len = MateLen::ZERO;
            leaf_proof = Some(BoundedLeafProof::Mated);
        } else if rem <= MateLen::ZERO {
            pn = INF;
            dn = 0;
            state = NodeState::Terminal;
            disproven_len = MateLen::ZERO;
        } else if !attacker && rem <= MateLen::from_plies(1) {
            // Defender node has legal evasions only if not mated; wait: if mated
            // we returned above! Could defender stalemate without check? In tsume
            // defender is always in check at defender nodes, still double check `in_check`.
            let legal = crate::movegen::legal_moves(&board);
            if legal.is_empty() && in_check(&board, board.turn) {
                pn = 0;
                dn = INF;
                state = NodeState::Terminal;
                proven_len = MateLen::ZERO;
                leaf_proof = Some(BoundedLeafProof::Mated);
            } else {
                pn = INF;
                dn = 0;
                state = NodeState::Terminal;
                disproven_len = MateLen::from_plies(1);
            }
        } else if let Some(ip) = self.bounds.proofs.get(&key) {
            let ip_len = MateLen::from_plies(ip.exact_plies);
            if ip_len <= rem {
                pn = 0;
                dn = INF;
                state = NodeState::Terminal;
                proven_len = ip_len;
                leaf_proof = Some(BoundedLeafProof::SubDag(Arc::clone(&ip.dag), ip.proof_id));
                self.proof_reuse_hits += 1;
            }
        }

        if state == NodeState::Unexpanded {
            let dbound = self.bounds.disproven_bound(&board, &key);
            if rem <= dbound {
                pn = INF;
                dn = 0;
                state = NodeState::Terminal;
                disproven_len = dbound;
                self.disproof_reuse_hits += 1;
            } else if attacker && rem == MateLen::from_plies(1) {
                let checks = checking_moves(&board);
                let has_checks = !checks.is_empty();
                let mut found_mate = None;
                for mv in checks {
                    let nb = board.apply(mv);
                    if is_mated(&nb) {
                        found_mate = Some(mv);
                        break;
                    }
                }
                state = NodeState::Terminal;
                if let Some(mv) = found_mate {
                    pn = 0;
                    dn = INF;
                    proven_len = MateLen::from_plies(1);
                    leaf_proof = Some(BoundedLeafProof::OnePly(mv));
                } else {
                    pn = INF;
                    dn = 0;
                    if has_checks {
                        disproven_len = MateLen::from_plies(1);
                        if register {
                            self.bounds.record_disproof(&board, disproven_len);
                        }
                    } else {
                        disproven_len = MateLen::UNBOUNDED;
                        if register {
                            self.bounds.record_unbounded_disproof(&board);
                        }
                    }
                }
            } else if let Some(rem_plies) = rem.plies().or(Some(EST_DEPTH)) {
                let depth_cap = EST_DEPTH.min(rem_plies);
                let mut est_ctl = self.ctl.sub_budget(EST_BUDGET);
                let est = bounded_estimate(
                    &board,
                    attacker,
                    rem,
                    depth_cap,
                    &mut est_ctl,
                    &mut self.path_keys,
                    self.bounds,
                    &mut self.hints,
                );
                self.est_nodes += est_ctl.nodes_used();
                self.ctl.absorb_child(&est_ctl);
                if let Some(reason) = self.ctl.stop_reason() {
                    self.aborted = true;
                    self.stop_reason = Some(reason);
                }
                pn = est.pn;
                dn = est.dn;
                if pn == 0 {
                    if let Some((plies, p)) = est.proof {
                        let plen = MateLen::from_plies(plies);
                        if plen <= rem {
                            state = NodeState::Terminal;
                            proven_len = plen;
                            leaf_proof = Some(BoundedLeafProof::Tree(p));
                        } else {
                            pn = 1;
                            dn = 1;
                        }
                    } else {
                        pn = 1;
                        dn = 1;
                    }
                } else if dn == 0 {
                    let depth_here = self.path_keys.len();
                    let deps: Vec<_> = est
                        .rep_deps
                        .into_iter()
                        .filter(|&(rd, _)| rd < depth_here)
                        .collect();
                    rep_deps = deps;
                    state = NodeState::Terminal;
                    disproven_len = rem;
                    if rep_deps.is_empty() && register {
                        self.bounds.record_disproof(&board, disproven_len);
                    }
                }
            }
        }

        self.nodes.push(BNode {
            board,
            key,
            rem,
            attacker,
            pn,
            dn,
            state,
            proven_len,
            disproven_len,
            rep_deps,
            leaf_proof,
        });
        if register {
            self.arena_index.insert((key, rem), idx);
        }
        idx
    }

    fn expand(&mut self, idx: usize) {
        let board = self.nodes[idx].board.clone();
        let attacker = self.nodes[idx].attacker;
        let rem = self.nodes[idx].rem;
        let key = self.nodes[idx].key;
        let mut moves = gen_moves(&board, attacker);
        if moves.is_empty() {
            if !attacker && in_check(&board, board.turn) {
                self.nodes[idx].pn = 0;
                self.nodes[idx].dn = INF;
                self.nodes[idx].proven_len = MateLen::ZERO;
                self.nodes[idx].leaf_proof = Some(BoundedLeafProof::Mated);
            } else {
                self.nodes[idx].pn = INF;
                self.nodes[idx].dn = 0;
                self.nodes[idx].disproven_len = MateLen::UNBOUNDED;
                self.bounds.record_unbounded_disproof(&board);
            }
            self.nodes[idx].state = NodeState::Terminal;
            return;
        }
        if attacker && self.use_proof_guidance {
            if let Some(ip) = self.bounds.proofs.get(&key) {
                if let Some(hint_mv) = ip.attack_move {
                    if let Some(pos) = moves.iter().position(|&m| m == hint_mv) {
                        if pos != 0 {
                            moves.swap(0, pos);
                        }
                    }
                }
            }
        }
        // Extra safety: non-mated defender with <= 1 ply left cannot mate.
        if !attacker && rem <= MateLen::from_plies(1) {
            self.nodes[idx].pn = INF;
            self.nodes[idx].dn = 0;
            self.nodes[idx].disproven_len = rem;
            self.nodes[idx].state = NodeState::Terminal;
            self.bounds.record_disproof(&board, rem);
            return;
        }

        let first_n = moves.len().min(BATCH);
        let mut children = Vec::with_capacity(first_n);
        for &mv in &moves[..first_n] {
            let c = self.get_or_make_child(idx, mv);
            children.push((mv, c));
        }
        self.nodes[idx].state = NodeState::Expanded { moves, children };
    }

    fn create_batch(&mut self, idx: usize) {
        let (start, end, batch) = match &self.nodes[idx].state {
            NodeState::Expanded { moves, children } => {
                let s = children.len();
                let e = moves.len().min(s + BATCH);
                (s, e, moves[s..e].to_vec())
            }
            _ => return,
        };
        if start >= end {
            return;
        }
        let mut added = Vec::with_capacity(batch.len());
        for mv in batch {
            let c = self.get_or_make_child(idx, mv);
            added.push((mv, c));
        }
        if let NodeState::Expanded { children, .. } = &mut self.nodes[idx].state {
            children.extend(added);
        }
    }

    fn search(&mut self, idx: usize, thpn: u32, thdn: u32) {
        self.visits += 1;
        if !self.check_budget() {
            return;
        }
        if self.nodes[idx].state == NodeState::Terminal
            || self.nodes[idx].pn == 0
            || (self.nodes[idx].dn == 0 && self.rep_deps_match_path(&self.nodes[idx].rep_deps))
        {
            return;
        }
        let key = self.nodes[idx].key;
        self.path_keys.push(key);
        self.on_path.insert(idx);
        self.search_inner(idx, thpn, thdn);
        self.on_path.remove(&idx);
        self.path_keys.pop();
    }

    fn search_inner(&mut self, idx: usize, thpn: u32, thdn: u32) {
        let attacker = self.nodes[idx].attacker;
        let rem = self.nodes[idx].rem;
        let my_depth = self.path_keys.len() - 1;

        loop {
            if !self.check_budget() {
                return;
            }
            if self.nodes[idx].state == NodeState::Unexpanded {
                self.expand(idx);
                if self.nodes[idx].state == NodeState::Terminal {
                    return;
                }
            }

            // Verify any cached/shared dn==0 children that depended on repetition
            // ancestors still match the active path.
            let mut repaired = false;
            if let NodeState::Expanded { children, .. } = &self.nodes[idx].state {
                let snapshot: Vec<(usize, Move, usize)> = children
                    .iter()
                    .enumerate()
                    .map(|(i, &(m, c))| (i, m, c))
                    .collect();
                for (slot, mv, c) in snapshot {
                    if self.nodes[c].dn == 0
                        && !self.nodes[c].rep_deps.is_empty()
                        && !self.rep_deps_match_path(&self.nodes[c].rep_deps)
                    {
                        let child_board = self.nodes[idx].board.apply(mv);
                        let rem_c = rem.sub_plies(1);
                        self.ghi_repairs += 1;
                        let fresh = self.create_node(child_board, !attacker, rem_c, false);
                        if let NodeState::Expanded { children, .. } = &mut self.nodes[idx].state {
                            children[slot].1 = fresh;
                        }
                        repaired = true;
                        break;
                    }
                }
            }
            if repaired {
                continue;
            }

            let (total_moves, children) = match &self.nodes[idx].state {
                NodeState::Expanded { moves, children } => (moves.len(), children.clone()),
                NodeState::Terminal => return,
                NodeState::Unexpanded => unreachable!(),
            };
            let pending = total_moves - children.len();

            // Treat any child whose key already appears on the active path as a
            // virtual repetition leaf (pn = INF, dn = 0, finite disproof = rem - 1)
            // without mutating shared arena entries.
            let (mut pn_n, mut dn_n) = if attacker {
                let mut min_pn = INF;
                let mut sum_dn = 0u32;
                for &(_, c) in &children {
                    if self.path_keys.contains(&self.nodes[c].key) {
                        min_pn = min_pn.min(INF);
                        sum_dn = sat_add(sum_dn, 0);
                    } else {
                        min_pn = min_pn.min(self.nodes[c].pn);
                        sum_dn = sat_add(sum_dn, self.nodes[c].dn);
                    }
                }
                for _ in 0..pending {
                    min_pn = min_pn.min(1);
                    sum_dn = sat_add(sum_dn, 1);
                }
                (min_pn, sum_dn)
            } else {
                let mut sum_pn = 0u32;
                let mut min_dn = INF;
                for &(_, c) in &children {
                    if self.path_keys.contains(&self.nodes[c].key) {
                        sum_pn = INF;
                        min_dn = 0;
                    } else {
                        sum_pn = sat_add(sum_pn, self.nodes[c].pn);
                        min_dn = min_dn.min(self.nodes[c].dn);
                    }
                }
                for _ in 0..pending {
                    sum_pn = sat_add(sum_pn, 1);
                    min_dn = min_dn.min(1);
                }
                (sum_pn, min_dn)
            };

            // If every generated child on an OR node failed with dn == 0 while
            // pending == 0, aggregate rep_deps + bounded disproven_len.
            if pn_n == 0 {
                let plen = if attacker {
                    children
                        .iter()
                        .filter(|&&(_, c)| {
                            self.nodes[c].pn == 0 && !self.path_keys.contains(&self.nodes[c].key)
                        })
                        .map(|&(_, c)| self.nodes[c].proven_len.add_plies(1))
                        .min()
                        .unwrap_or(rem)
                } else {
                    children
                        .iter()
                        .map(|&(_, c)| self.nodes[c].proven_len.add_plies(1))
                        .max()
                        .unwrap_or(rem)
                };
                self.nodes[idx].pn = 0;
                self.nodes[idx].dn = INF;
                self.nodes[idx].proven_len = plen;
                self.nodes[idx].rep_deps.clear();
                self.bounds.record_proven(self.nodes[idx].key, plen, None);
                return;
            }
            if dn_n == 0 {
                let mut deps: Vec<(usize, ExactBoardKey)> = Vec::new();
                let mut all_unbounded = true;
                let mut best_dlen = if attacker {
                    MateLen::UNBOUNDED
                } else {
                    MateLen::MINUS_1
                };
                if attacker {
                    for &(_, c) in &children {
                        if let Some(rd) =
                            self.path_keys.iter().position(|&k| k == self.nodes[c].key)
                        {
                            all_unbounded = false;
                            if rem < best_dlen {
                                best_dlen = rem;
                            }
                            if rd < my_depth {
                                let d = (rd, self.nodes[c].key);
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
                    // Pick a disproven (or on-path cycle) child; prefer one without rep_deps.
                    let chosen = children
                        .iter()
                        .filter_map(|&(_, c)| {
                            let cyc = self.path_keys.iter().position(|&k| k == self.nodes[c].key);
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
                        .min_by_key(|&(has_deps, not_unbounded, _, _)| (has_deps, not_unbounded));
                    if let Some((_, _, c, cyc)) = chosen {
                        if let Some(rd) = cyc {
                            all_unbounded = false;
                            best_dlen = rem;
                            if rd < my_depth {
                                deps.push((rd, self.nodes[c].key));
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
                    let b = self.nodes[idx].board.clone();
                    self.bounds.record_disproof(&b, final_dlen);
                }
                return;
            }

            self.nodes[idx].pn = pn_n;
            self.nodes[idx].dn = dn_n;

            if pn_n >= thpn || dn_n >= thdn {
                return;
            }

            let key_val = |s: &Self, c: usize| {
                if s.path_keys.contains(&s.nodes[c].key) {
                    if attacker {
                        INF
                    } else {
                        0
                    }
                } else if attacker {
                    s.nodes[c].pn
                } else {
                    s.nodes[c].dn
                }
            };
            let mut best = usize::MAX;
            let mut best_key = INF;
            for &(_, c) in &children {
                if self.nodes[c].state == NodeState::Terminal
                    || self.nodes[c].pn == 0
                    || self.nodes[c].dn == 0
                    || self.on_path.contains(&c)
                    || self.path_keys.contains(&self.nodes[c].key)
                {
                    continue;
                }
                let k = key_val(self, c);
                if k < best_key {
                    best_key = k;
                    best = c;
                }
            }
            if pending > 0 && (best == usize::MAX || best_key > 1) {
                self.create_batch(idx);
                continue;
            }
            if best == usize::MAX {
                return;
            }
            let mut second_val = if pending > 0 { 1 } else { INF };
            for &(_, c) in &children {
                if c == best {
                    continue;
                }
                let k = key_val(self, c);
                if k < second_val {
                    second_val = k;
                }
            }
            let (bpn, bdn) = (self.nodes[best].pn, self.nodes[best].dn);
            let (thpn_c, thdn_c) = if attacker {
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
                // Local stall (rare under virtual=1): refresh thresholds once by
                // re-reading or returning.
                pn_n = self.nodes[idx].pn;
                dn_n = self.nodes[idx].dn;
                if pn_n >= thpn || dn_n >= thdn {
                    return;
                }
                return;
            }
            self.search(best, thpn_c, thdn_c);
            if self.aborted {
                return;
            }
        }
    }

    // Retained: `BoundedDfpn` still serves as the isolated verifier inside
    // `SharedBounds::record_verified_disproof`; its extraction path is no
    // longer on the minimization hot path since the BoundedTtDfpn port
    // (the TT engine extracts through `shortest_tt::BoundedTtDfpn`).
    #[allow(dead_code)]
    fn extract_proof_dag(&self, ctl: &mut Control) -> Result<Option<ProofDag>, StopReason> {
        struct ExtractCtx<'e, 'c> {
            out: &'e mut ProofDag,
            arena_cache: &'e mut HashMap<usize, ProofId>,
            subdag_maps: &'e mut HashMap<usize, HashMap<ProofId, ProofId>>,
            visiting: &'e mut HashSet<usize>,
            ctl: &'e mut Control<'c>,
        }

        fn rec(
            solver: &BoundedDfpn<'_, '_>,
            idx: usize,
            depth: usize,
            ctx: &mut ExtractCtx<'_, '_>,
        ) -> Result<Option<ProofId>, StopReason> {
            ctx.ctl.step()?;
            if depth > 400 {
                return Ok(None);
            }
            if let Some(&pid) = ctx.arena_cache.get(&idx) {
                return Ok(Some(pid));
            }
            let node = &solver.nodes[idx];
            if node.pn != 0 {
                return Ok(None);
            }
            if !ctx.visiting.insert(idx) {
                return Ok(None);
            }
            let res = match &node.state {
                NodeState::Terminal | NodeState::Unexpanded => {
                    if !node.attacker && is_mated(&node.board) {
                        Ok(Some(ProofDag::MATED_ID))
                    } else {
                        match &node.leaf_proof {
                            Some(BoundedLeafProof::Mated) => Ok(Some(ProofDag::MATED_ID)),
                            Some(BoundedLeafProof::OnePly(mv)) => {
                                Ok(Some(ctx.out.add_attack(*mv, ProofDag::MATED_ID)))
                            }
                            Some(BoundedLeafProof::Tree(p)) => Ok(Some(intern_tree(ctx.out, p))),
                            Some(BoundedLeafProof::SubDag(src, src_id)) => {
                                let map = ctx
                                    .subdag_maps
                                    .entry(Arc::as_ptr(src) as usize)
                                    .or_default();
                                let mut lv = HashSet::new();
                                copy_subdag_into(src, *src_id, ctx.out, map, &mut lv, ctx.ctl)
                            }
                            None => Ok(None),
                        }
                    }
                }
                NodeState::Expanded { moves, children } => {
                    if !node.attacker && moves.is_empty() && is_mated(&node.board) {
                        Ok(Some(ProofDag::MATED_ID))
                    } else if !node.attacker && children.len() != moves.len() {
                        Ok(None)
                    } else if node.attacker {
                        // Pick proven child with smallest proven_len first.
                        let mut cands: Vec<(MateLen, Move, usize)> = children
                            .iter()
                            .filter(|&&(_, c)| solver.nodes[c].pn == 0)
                            .map(|&(mv, c)| (solver.nodes[c].proven_len, mv, c))
                            .collect();
                        cands.sort_by_key(|&(len, _, _)| len);
                        let mut found = None;
                        for (_, mv, c) in cands {
                            if let Some(sub) = rec(solver, c, depth + 1, ctx)? {
                                found = Some(ctx.out.add_attack(mv, sub));
                                break;
                            }
                        }
                        Ok(found)
                    } else {
                        let mut replies = Vec::with_capacity(children.len());
                        let mut ok = true;
                        for &(mv, c) in children {
                            if solver.nodes[c].pn != 0 {
                                ok = false;
                                break;
                            }
                            match rec(solver, c, depth + 1, ctx)? {
                                Some(sub) => replies.push((mv, sub)),
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            Ok(Some(ctx.out.add_defend(replies)))
                        } else {
                            Ok(None)
                        }
                    }
                }
            };
            ctx.visiting.remove(&idx);
            if let Ok(Some(pid)) = res {
                ctx.arena_cache.insert(idx, pid);
            }
            res
        }

        fn intern_tree(out: &mut ProofDag, p: &Proof) -> ProofId {
            match p {
                Proof::Mated => ProofDag::MATED_ID,
                Proof::Attack { mv, child } => {
                    let cid = intern_tree(out, child);
                    out.add_attack(*mv, cid)
                }
                Proof::Defend { replies } => {
                    let out_replies = replies
                        .iter()
                        .map(|(mv, sub)| (*mv, intern_tree(out, sub)))
                        .collect();
                    out.add_defend(out_replies)
                }
            }
        }

        let mut out = ProofDag::new();
        let mut arena_cache = HashMap::new();
        let mut subdag_maps = HashMap::new();
        let mut visiting = HashSet::new();
        let root_opt = {
            let mut ctx = ExtractCtx {
                out: &mut out,
                arena_cache: &mut arena_cache,
                subdag_maps: &mut subdag_maps,
                visiting: &mut visiting,
                ctl,
            };
            rec(self, 0, 0, &mut ctx)?
        };
        match root_opt {
            Some(root_pid) => {
                out.set_root(root_pid);
                Ok(Some(out))
            }
            None => Ok(None),
        }
    }
}

/// Fallback cluster count for the per-iteration bounded-search TT:
/// used when an explicit `RT_MIN_TT_CLUSTERS` is unparseable, and as
/// the effective default when the D1 large capacity is opted out
/// (`RT_MIN_TT_LARGE=0`, see [`min_tt_large_capacity`]). The
/// historical `1 << 15` (≈12 MiB).
const DEFAULT_MIN_TT_CLUSTERS: usize = 1 << 15;

/// Cluster count for the per-iteration bounded-search TT when
/// `RT_MIN_TT_CLUSTERS` is unset and the D1 large capacity is in
/// effect (the default, see [`min_tt_large_capacity`]): `1 << 18`
/// clusters (2,097,152 slots, ≈100 MiB). P3 stage 1 (D1): the
/// stalling probes of the six L2-unreached works need 0.94M–2.10M
/// unique states against the historical default's 262,144 slots, so
/// they thrash on eviction and re-expansion; capacity and aggregation
/// are complementary there, not substitutes (the largest probe still
/// fills ≈99.99% of this capacity). Design and experiment record:
/// Issue #25 (P3 analysis).
const LARGE_MIN_TT_CLUSTERS: usize = 1 << 18;

/// P3 stage 1 (D1): when true and `RT_MIN_TT_CLUSTERS` is unset, the
/// per-iteration bounded-search TT defaults to
/// [`LARGE_MIN_TT_CLUSTERS`] instead of [`DEFAULT_MIN_TT_CLUSTERS`].
/// An explicit `RT_MIN_TT_CLUSTERS` always wins over the flag (see
/// [`resolve_min_tt_clusters_with_large`]).
///
/// Default **on** (the default-on adoption followed the formal
/// regression: verdicts and certified bounds unchanged on all works,
/// minimal-mate reach 44/50 → 48/50 cold and warm, total time −25.6%
/// cold / −36.1% warm; the cost is memory — peak RSS up to ≈507 MiB
/// in the bench — and a small per-iteration initialization increase.
/// Records: Issue #25, P3 stage 1 regression reports). Set
/// `RT_MIN_TT_LARGE=0` (or `false`) to restore the historical
/// capacity — and its per-iteration initialization cost —
/// byte-identically.
fn min_tt_large_capacity() -> bool {
    use std::sync::OnceLock;
    static CFG: OnceLock<bool> = OnceLock::new();
    *CFG.get_or_init(|| {
        std::env::var("RT_MIN_TT_LARGE")
            .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
            .unwrap_or(true)
    })
}

/// Resolve a raw `RT_MIN_TT_CLUSTERS` value to the effective cluster count.
///
/// Returns the effective count and, when the requested value cannot be
/// honored exactly, a warning describing the adjustment. Parseable values go
/// through [`shortest_tt::clamp_cluster_count`] — the same rule the argument
/// path (`BoundedTt::with_clusters`) applies — so an oversized request
/// clamps to `MAX_TT_CLUSTERS` instead of silently falling back to the
/// default. The pre-fix filter silently discarded out-of-range requests,
/// which discarded the operator's intent and silently changed the measured
/// conditions of capacity experiments (e.g. the z144 R-B protocol's
/// `1 << 23` arm ran at the `1 << 15` default). Unparseable values fall back
/// to the default, also with a warning. Kept separate from the env read so
/// the resolution is unit-testable without allocating the TT.
fn resolve_min_tt_clusters(raw: Option<&str>) -> (usize, Option<String>) {
    let Some(raw) = raw else {
        return (DEFAULT_MIN_TT_CLUSTERS, None);
    };
    match raw.parse::<usize>() {
        Ok(requested) => {
            let effective = shortest_tt::clamp_cluster_count(requested);
            let warning = (effective != requested).then(|| {
                format!(
                    "RT_MIN_TT_CLUSTERS={requested} cannot be honored exactly \
                     (cluster counts are powers of two within [64, {}]); \
                     using {effective} clusters instead",
                    shortest_tt::MAX_TT_CLUSTERS
                )
            });
            (effective, warning)
        }
        Err(_) => (
            DEFAULT_MIN_TT_CLUSTERS,
            Some(format!(
                "RT_MIN_TT_CLUSTERS={raw:?} is not a valid cluster count; \
                 using the default {DEFAULT_MIN_TT_CLUSTERS} clusters instead"
            )),
        ),
    }
}

/// [`resolve_min_tt_clusters`] plus the D1 large capacity: the flag
/// only replaces the *unset* default. An explicit value —
/// valid or not — keeps the historical resolution (including its
/// clamp / fallback-and-warning behavior), so an operator's explicit
/// setting is never silently overridden by the flag.
fn resolve_min_tt_clusters_with_large(raw: Option<&str>, large: bool) -> (usize, Option<String>) {
    if raw.is_none() && large {
        return (LARGE_MIN_TT_CLUSTERS, None);
    }
    resolve_min_tt_clusters(raw)
}

/// Number of clusters for the per-iteration bounded-search TT
/// (`BoundedTtDfpn`). Defaults to `1 << 18` (≈100 MiB) since the P3
/// stage 1 (D1) default-on adoption; `RT_MIN_TT_LARGE=0` restores
/// the historical `1 << 15` (≈12 MiB) default, and an explicit
/// `RT_MIN_TT_CLUSTERS` (a power-of-two cluster count) always wins
/// over the flag when set (see
/// [`resolve_min_tt_clusters_with_large`]). Out-of-range requests are
/// clamped (see [`resolve_min_tt_clusters`]) and reported on stderr,
/// never silently replaced. TT capacity only affects search
/// efficiency: extracted proofs and disproofs are independently
/// verified, and bounded disproofs are never widened, so this knob
/// cannot change verdicts.
fn min_tt_clusters() -> usize {
    use std::sync::OnceLock;
    static CLUSTERS: OnceLock<usize> = OnceLock::new();
    *CLUSTERS.get_or_init(|| {
        let raw = std::env::var("RT_MIN_TT_CLUSTERS").ok();
        let (effective, warning) =
            resolve_min_tt_clusters_with_large(raw.as_deref(), min_tt_large_capacity());
        if let Some(warning) = warning {
            eprintln!("warning: {warning}");
        }
        effective
    })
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
                stats.disproof_cert_verified = true;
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

    // Allocate the bounded-search TT once across all 2-ply shortening
    // iterations instead of zero-allocating ~100 MiB and discarding every
    // learned `disproven_len` / `proven_len` / `best_mv` entry per iteration.
    // Soundness: every slot carries explicit `proven_len`, `disproven_len`,
    // and `est_rem`; `lookup_keys` only returns terminal hits when
    // `plen <= rem` or `dlen >= rem`, and only returns undecided `Exact` hits
    // when `est_rem == rem`. Advancing `generation` each iteration ages out
    // stale undecided entries naturally while preserving all terminal bounds.
    let mut tt = shortest_tt::BoundedTt::with_clusters(min_tt_clusters());
    shortest_tt::seed_bounds_into_tt(bounds, &mut tt, use_guidance);

    // Main KH loop: first obtain a verified proof at `norm_ub` if none was
    // valid on entry, then repeatedly probe `best_plies - 2`.
    let mut need_initial_verify = best_proof.is_none();

    // Stall-triggered adaptive bottom-up lower-bound warm-up for deep targets
    // (`target_plies >= 13`). Fast problems that finish within the initial
    // `250_000`-visit probe slice pay zero warm-up overhead; only when a deep
    // probe stalls past `250_000` visits do we run cheap shallow probes
    // `w = 5, 7, 9, ..., target_plies - 2` (capped at `250_000` visits each)
    // to either certify a shorter mate immediately or populate `BoundedTt`
    // with `UNBOUNDED`/`w`-bounded disproofs and `best_mv` refutation hints.
    // Disable via `RT_MIN_BOTTOM_UP_WARMUP=0`.
    let bottom_up_enabled = std::env::var("RT_MIN_BOTTOM_UP_WARMUP")
        .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
        .unwrap_or(true);
    let mut bottom_up_done = false;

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
                    stats.disproof_cert_verified = true;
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
        if bottom_up_enabled && !bottom_up_done && !need_initial_verify && target_plies >= 13 {
            const STALL_PROBE_BUDGET: u64 = 2_000_000;
            const WARMUP_STEP_BUDGET: u64 = 250_000;
            const MAX_WARMUP_PLIES: usize = 13;
            if stats.iterations > 0 {
                tt.next_generation();
            }
            let mut probe_ctl = ctl.sub_budget(STALL_PROBE_BUDGET);
            let (probe_stop, probe_visits, probe_nodes, probe_ph, probe_dh) = {
                let mut solver =
                    shortest_tt::BoundedTtDfpn::new(&mut tt, bounds, use_guidance, &mut probe_ctl);
                let res = solver.solve(board, true, rem);
                (
                    res.stop_reason,
                    solver.visits,
                    solver.stored_entries(),
                    solver.proof_reuse_hits,
                    solver.disproof_reuse_hits,
                )
            };
            ctl.absorb_child(&probe_ctl);
            stats.bounded_visits += probe_visits;
            stats.bounded_nodes = stats.bounded_nodes.max(probe_nodes);
            stats.proof_reuse_hits += probe_ph;
            stats.disproof_reuse_hits += probe_dh;
            if probe_stop == Some(StopReason::NodeBudget) && ctl.check_now().is_ok() {
                bottom_up_done = true;
                let mut last_clean_disproven: Option<usize> = None;
                let mut w = 5usize;
                while w <= MAX_WARMUP_PLIES && w + 2 < best_plies {
                    if ctl.check_now().is_err() {
                        break;
                    }
                    tt.next_generation();
                    stats.iterations += 1;
                    let w_rem = MateLen::from_plies(w);
                    let mut sub_ctl = ctl.sub_budget(WARMUP_STEP_BUDGET);
                    let (pn, dn, hd, stop_reason, visits, nodes_len, p_hits, d_hits, extracted_dag) = {
                        let mut solver = shortest_tt::BoundedTtDfpn::new(
                            &mut tt,
                            bounds,
                            use_guidance,
                            &mut sub_ctl,
                        );
                        let res = solver.solve(board, true, w_rem);
                        let dag = if res.pn == 0 && res.stop_reason.is_none() {
                            solver.extract_proof_dag(board, w_rem).ok().flatten()
                        } else {
                            None
                        };
                        (
                            res.pn,
                            res.dn,
                            res.hd,
                            res.stop_reason,
                            solver.visits,
                            solver.stored_entries(),
                            solver.proof_reuse_hits,
                            solver.disproof_reuse_hits,
                            dag,
                        )
                    };
                    ctl.absorb_child(&sub_ctl);
                    stats.bounded_visits += visits;
                    stats.bounded_nodes = stats.bounded_nodes.max(nodes_len);
                    stats.proof_reuse_hits += p_hits;
                    stats.disproof_reuse_hits += d_hits;
                    if pn == 0 && stop_reason.is_none() {
                        if let Some(d) = extracted_dag {
                            let dag = Arc::new(d);
                            if let Ok(Some((vp, hints))) =
                                verify_and_index_proof_dag_strict(board, &dag, attacker, ctl)
                            {
                                if vp.upper_bound <= w && vp.upper_bound >= 1 {
                                    best_plies = if vp.upper_bound.is_multiple_of(2) {
                                        vp.upper_bound - 1
                                    } else {
                                        vp.upper_bound
                                    };
                                    best_pv = Some(vp.pv);
                                    best_proof = Some(Arc::clone(&dag));
                                    let use_dom = bounds.use_dominance();
                                    for (k, h) in hints {
                                        bounds.record_proven(
                                            k,
                                            MateLen::from_plies(h.exact_plies),
                                            Some((Arc::clone(&dag), h.proof_id, h.attack_move)),
                                        );
                                        if use_guidance {
                                            tt.seed_proof_entry(
                                                attacker,
                                                use_dom,
                                                &k,
                                                h.exact_plies,
                                                h.attack_move,
                                            );
                                        }
                                    }
                                    let certified_minimal = best_plies == 1
                                        || last_clean_disproven
                                            == Some(best_plies.saturating_sub(2));
                                    if certified_minimal {
                                        if let (Some(pv), Some(proof_dag)) =
                                            (best_pv.clone(), best_proof.clone())
                                        {
                                            if verify_pv_for(board, &pv, attacker) {
                                                let cert_ok = if best_plies == 1 {
                                                    stats.disproof_cert_verified = true;
                                                    true
                                                } else {
                                                    let lower_plies = best_plies - 2;
                                                    let mut cert_ctl = Control::new(
                                                        ctl.stop_flag(),
                                                        ctl.deadline(),
                                                        Some(DISPROOF_CERT_STEP_CAP),
                                                    )
                                                    .with_memory_budget(DISPROOF_CERT_MEM_CAP);
                                                    match tt.extract_bounded_disproof_certificate(
                                                        board,
                                                        attacker,
                                                        bounds,
                                                        lower_plies,
                                                        &mut cert_ctl,
                                                    ) {
                                                        Ok(Some(cert)) => {
                                                            let mut verify_ctl = Control::new(
                                                                ctl.stop_flag(),
                                                                ctl.deadline(),
                                                                Some(DISPROOF_CERT_STEP_CAP),
                                                            )
                                                            .with_memory_budget(
                                                                DISPROOF_CERT_MEM_CAP,
                                                            );
                                                            match verify_bounded_disproof_certificate(
                                                                board,
                                                                lower_plies,
                                                                &cert,
                                                                &mut verify_ctl,
                                                            ) {
                                                                Ok(true) => {
                                                                    stats.disproof_cert_verified =
                                                                        true;
                                                                    stats.disproof_cert_nodes =
                                                                        cert.len();
                                                                    true
                                                                }
                                                                _ => false,
                                                            }
                                                        }
                                                        _ => false,
                                                    }
                                                };
                                                stats.disproof_entries = bounds.disproof_entries();
                                                stats.proof_entries = bounds.proof_entries();
                                                if cert_ok {
                                                    return ShortestOutcome::ExactMinimal {
                                                        strict_plies: best_plies,
                                                        pv,
                                                        proof_dag,
                                                        stats,
                                                    };
                                                }
                                                stats.disproof_cert_downgrades += 1;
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
                                }
                            }
                        }
                        break;
                    } else if dn == 0 && !hd && stop_reason.is_none() {
                        last_clean_disproven = Some(w);
                        w += 2;
                    } else {
                        break;
                    }
                }
                continue;
            }
        }
        if stats.iterations > 0 {
            tt.next_generation();
        }
        stats.iterations += 1;

        // BoundedTtDfpn (Stage 6 port, `shortest_tt.rs`): cluster-TT bounded
        // df-pn+ replacing the per-call BoundedDfpn arena for both the
        // KhBoundedDfpn and ProofDagGuided policies (`use_guidance` still
        // selects proof-DAG seeding). Soundness mapping vs the arena engine:
        // - `res.hd` (history-dependent result, e.g. derived through a
        //   repetition cut on the current path) plays the role of a
        //   non-empty root `rep_deps`: such a disproof is never promoted to
        //   a path-independent ExactMinimal conclusion below.
        // - Bounded disproofs stay bounded: the TT stores
        //   `disproven_len < UNBOUNDED` as a finite bound only, and seeding
        //   copies SharedBounds entries verbatim (never widened).
        // - Proof soundness does not rely on the TT search: extracted DAGs
        //   go through the same independent check/verify below.
        let mut solver = shortest_tt::BoundedTtDfpn::new(&mut tt, bounds, use_guidance, ctl);
        let res = solver.solve(board, true, rem);
        let (
            pn,
            dn,
            stop_reason,
            root_reps,
            visits,
            nodes_len,
            est_n,
            p_hits,
            d_hits,
            g_aborts,
            g_repairs,
        ) = {
            (
                res.pn,
                res.dn,
                res.stop_reason,
                if res.hd {
                    vec![(0usize, ExactBoardKey::from_board(board))]
                } else {
                    Vec::new()
                },
                solver.visits,
                solver.stored_entries(),
                0,
                solver.proof_reuse_hits,
                solver.disproof_reuse_hits,
                0,
                0,
            )
        };
        stats.bounded_visits += visits;
        stats.bounded_nodes = stats.bounded_nodes.max(nodes_len);
        stats.est_nodes += est_n;
        stats.proof_reuse_hits += p_hits;
        stats.disproof_reuse_hits += d_hits;
        stats.ghi_aborts += g_aborts;
        stats.ghi_repairs += g_repairs;

        if let Some(reason) = stop_reason {
            stats.disproof_entries = solver.bounds.disproof_entries();
            stats.proof_entries = solver.bounds.proof_entries();
            return ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stop_reason: Some(reason),
                stats,
            };
        }

        if pn == 0 {
            // Extraction steps the solver's own control internally
            // (BoundedTtDfpn::extract_proof_dag takes no separate budget).
            let extracted = solver.extract_proof_dag(board, rem);
            let dag = match extracted {
                Ok(Some(d)) => Arc::new(d),
                Ok(None) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
                        stats,
                    };
                }
                Err(r) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
            };
            let checked = check_proof_dag_for_controlled(board, &dag, attacker, solver.ctl);
            let covered = match checked {
                Ok(true) => verify_proof_dag_covering(board, &dag, attacker, solver.ctl),
                Ok(false) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
                        stats,
                    };
                }
                Err(r) => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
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
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: Some(r),
                        stats,
                    };
                }
                _ => {
                    stats.disproof_entries = solver.bounds.disproof_entries();
                    stats.proof_entries = solver.bounds.proof_entries();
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

            drop(solver);
            if use_guidance {
                if let Ok(Some(hints)) = index_proof_dag_controlled(board, &dag, attacker, ctl) {
                    let use_dom = bounds.use_dominance();
                    // TT seeding order affects which equal-bound witness is explored first.
                    let mut hints: Vec<_> = hints
                        .into_iter()
                        .map(|(k, h)| ((k.board_hashes(), *k.hand_black(), *k.hand_white()), k, h))
                        .collect();
                    hints.sort_unstable_by(|a, b| {
                        a.0.cmp(&b.0).then_with(|| a.1.position_cmp(&b.1))
                    });
                    for (_, k, h) in hints {
                        bounds.record_proven(
                            k,
                            MateLen::from_plies(h.exact_plies),
                            Some((Arc::clone(&dag), h.proof_id, h.attack_move)),
                        );
                        tt.seed_proof_entry(attacker, use_dom, &k, h.exact_plies, h.attack_move);
                    }
                }
            }
            if best_plies == 1 {
                if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
                    if verify_pv_for(board, &pv, attacker) {
                        stats.disproof_cert_verified = true;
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
            // Item 4 invariant (arena BoundedDfpn): internal cycles anchored
            // at `my_depth == 0` are eliminated, so root rep_deps were always
            // empty there. For BoundedTtDfpn the equivalent signal is
            // `res.hd`: a root disproof derived through a repetition cut on
            // the current path is history-dependent and is represented here
            // as a non-empty `root_reps`, which takes the same safe
            // Incomplete exit instead of promoting to ExactMinimal.
            if !root_reps.is_empty() {
                stats.ghi_aborts += 1;
                stats.disproof_entries = solver.bounds.disproof_entries();
                stats.proof_entries = solver.bounds.proof_entries();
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
                stats.disproof_entries = solver.bounds.disproof_entries();
                stats.proof_entries = solver.bounds.proof_entries();
                return ShortestOutcome::Incomplete {
                    best_plies,
                    best_pv: None,
                    best_proof: None,
                    stop_reason: None,
                    stats,
                };
            }
            // Issue #205: ExactMinimal promotion gate. The bounded search
            // claimed `¬StrictMate(board, target_plies)` (with `target_plies ==
            // best_plies - 2`), potentially assisted by TT disproof transfers
            // (Method A) or hand-dominance lookups. Before certifying
            // `ExactMinimal`, extract a self-contained
            // `BoundedDisproofCertificate` and replay-verify it independently
            // without consulting any TT or hand dominance. If extraction or
            // verification fails/aborts, preserve the verified upper bound and
            // downgrade to `Incomplete`.
            drop(solver);
            if let (Some(pv), Some(proof_dag)) = (best_pv.clone(), best_proof.clone()) {
                if verify_pv_for(board, &pv, attacker) {
                    let mut cert_ctl = Control::new(
                        ctl.stop_flag(),
                        ctl.deadline(),
                        Some(DISPROOF_CERT_STEP_CAP),
                    )
                    .with_memory_budget(DISPROOF_CERT_MEM_CAP);
                    let cert_ok = match tt.extract_bounded_disproof_certificate(
                        board,
                        attacker,
                        bounds,
                        target_plies,
                        &mut cert_ctl,
                    ) {
                        Ok(Some(cert)) => {
                            let mut verify_ctl = Control::new(
                                ctl.stop_flag(),
                                ctl.deadline(),
                                Some(DISPROOF_CERT_STEP_CAP),
                            )
                            .with_memory_budget(DISPROOF_CERT_MEM_CAP);
                            match verify_bounded_disproof_certificate(
                                board,
                                target_plies,
                                &cert,
                                &mut verify_ctl,
                            ) {
                                Ok(true) => {
                                    stats.disproof_cert_verified = true;
                                    stats.disproof_cert_nodes = cert.len();
                                    true
                                }
                                _ => false,
                            }
                        }
                        _ => false,
                    };
                    stats.disproof_entries = bounds.disproof_entries();
                    stats.proof_entries = bounds.proof_entries();
                    if cert_ok {
                        return ShortestOutcome::ExactMinimal {
                            strict_plies: best_plies,
                            pv,
                            proof_dag,
                            stats,
                        };
                    }
                    stats.disproof_cert_downgrades += 1;
                    return ShortestOutcome::Incomplete {
                        best_plies,
                        best_pv,
                        best_proof,
                        stop_reason: None,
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
            stats.disproof_entries = solver.bounds.disproof_entries();
            stats.proof_entries = solver.bounds.proof_entries();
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

/// Outcome of a single bounded strict-mate probe ([`BoundedStrictProver::prove_within`]).
///
/// **Soundness boundary (REQ-008 Phase 2)**:
/// - `Proven { strict_plies }` certifies `StrictMate(board, max_plies)` with an
///   independently verified `ProofDag` (`upper_bound <= max_plies`). Because
///   mudaai folding never increases mate length, this soundly implies
///   `NominalMate(board, max_plies) == Yes`.
/// - `DisprovenWithin` certifies ONLY `¬StrictMate(board, max_plies)` (bounded
///   strict disproof). Callers MUST NEVER convert `DisprovenWithin` into a
///   nominal disproof (`¬NominalMate(board, max_plies)`), because a futile
///   interposition can push the strict length above `max_plies` while the
///   nominal length remains `<= max_plies`.
/// - `Unknown` means budget/deadline exhaustion or GHI/verification ambiguity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrictBoundedVerdict {
    Proven { strict_plies: usize },
    DisprovenWithin,
    Unknown,
}

/// Reusable KH-style bounded strict-mate prover for Stage 1 of the REQ-008
/// Phase 2 decider cascade.
///
/// Enforces the double-king exact-hand invariant: whenever
/// `board.king_sq(attacker).is_some()`, hand dominance is disabled (`exact`
/// matching only) and the internal table is cleared if the `(attacker,
/// use_dominance)` contract changes.
pub struct BoundedStrictProver {
    tt: shortest_tt::BoundedTt,
    bounds: SharedBounds,
    attacker: Option<Color>,
    use_dominance: bool,
    clusters: usize,
}

impl BoundedStrictProver {
    pub fn new(clusters: usize) -> Self {
        let clamped = shortest_tt::clamp_cluster_count(clusters);
        Self {
            tt: shortest_tt::BoundedTt::with_clusters(clamped),
            bounds: SharedBounds::new(Color::Black, false),
            attacker: None,
            use_dominance: false,
            clusters: clamped,
        }
    }

    pub fn use_dominance(&self) -> bool {
        self.use_dominance
    }

    fn ensure_contract(&mut self, attacker: Color, use_dominance: bool) {
        if self.attacker != Some(attacker) || self.use_dominance != use_dominance {
            self.tt = shortest_tt::BoundedTt::with_clusters(self.clusters);
            self.bounds = SharedBounds::new(attacker, use_dominance);
            self.attacker = Some(attacker);
            self.use_dominance = use_dominance;
        } else {
            // Age out stale undecided estimates while preserving verified
            // finite/unbounded terminal bounds.
            self.tt.next_generation();
        }
    }

    /// Probe whether `board` (attacker-to-move) has a strict forced mate within
    /// `max_plies`. Returns `(verdict, visits_used)`.
    pub fn prove_within(
        &mut self,
        board: &Board,
        attacker: Color,
        max_plies: usize,
        ctl: &mut Control,
    ) -> (StrictBoundedVerdict, u64) {
        if board.turn != attacker || max_plies == 0 {
            return (StrictBoundedVerdict::Unknown, 0);
        }
        // Double-king exact-hand invariant: never enable hand dominance when
        // the attacker's king is on the board.
        let use_dom = board.king_sq(attacker).is_none();
        self.ensure_contract(attacker, use_dom);

        let rem = MateLen::from_plies(max_plies);
        let mut solver =
            shortest_tt::BoundedTtDfpn::new(&mut self.tt, &mut self.bounds, false, ctl);
        let res = solver.solve(board, true, rem);
        let visits = solver.visits;
        if res.stop_reason.is_some() {
            return (StrictBoundedVerdict::Unknown, visits);
        }
        if res.pn == 0 {
            let Ok(Some(dag)) = solver.extract_proof_dag(board, rem) else {
                return (StrictBoundedVerdict::Unknown, visits);
            };
            let checked = check_proof_dag_for_controlled(board, &dag, attacker, solver.ctl);
            if checked != Ok(true) {
                return (StrictBoundedVerdict::Unknown, visits);
            }
            match verify_proof_dag_covering(board, &dag, attacker, solver.ctl) {
                Ok(Some(vp)) if vp.upper_bound >= 1 && vp.upper_bound <= max_plies => {
                    return (
                        StrictBoundedVerdict::Proven {
                            strict_plies: vp.upper_bound,
                        },
                        visits,
                    );
                }
                _ => return (StrictBoundedVerdict::Unknown, visits),
            }
        }
        if res.dn == 0 && !res.hd {
            return (StrictBoundedVerdict::DisprovenWithin, visits);
        }
        (StrictBoundedVerdict::Unknown, visits)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_min_tt_clusters_honors_valid_values_exactly() {
        // Unset resolves to the historical default, without a warning.
        assert_eq!(
            resolve_min_tt_clusters(None),
            (DEFAULT_MIN_TT_CLUSTERS, None)
        );
        assert_eq!(resolve_min_tt_clusters(Some("64")), (64, None));
        assert_eq!(resolve_min_tt_clusters(Some("32768")), (1 << 15, None));
        assert_eq!(resolve_min_tt_clusters(Some("2097152")), (1 << 21, None));
        // MAX itself is a legitimate request and is honored exactly.
        assert_eq!(
            resolve_min_tt_clusters(Some("4194304")),
            (shortest_tt::MAX_TT_CLUSTERS, None)
        );
    }

    #[test]
    fn resolve_min_tt_clusters_clamps_oversized_requests_with_warning() {
        // The z144 R-B protocol's `1 << 23` arm: must clamp to MAX, not fall
        // back to the `1 << 15` default (the pre-fix silent fallback).
        let (effective, warning) = resolve_min_tt_clusters(Some("8388608"));
        assert_eq!(effective, shortest_tt::MAX_TT_CLUSTERS);
        assert!(warning.is_some());
        // The historical panic value clamps instead of overflowing.
        let (effective, warning) = resolve_min_tt_clusters(Some("9223372036854775808"));
        assert_eq!(effective, shortest_tt::MAX_TT_CLUSTERS);
        assert!(warning.is_some());
        // Just above MAX clamps as well.
        let (effective, warning) = resolve_min_tt_clusters(Some("4194305"));
        assert_eq!(effective, shortest_tt::MAX_TT_CLUSTERS);
        assert!(warning.is_some());
    }

    #[test]
    fn resolve_min_tt_clusters_adjusts_other_bad_values_with_warning() {
        // Below the minimum cluster count: raised to 64, with a warning.
        let (effective, warning) = resolve_min_tt_clusters(Some("32"));
        assert_eq!(effective, 64);
        assert!(warning.is_some());
        // Not a power of two: rounded up like every other path, with a warning.
        let (effective, warning) = resolve_min_tt_clusters(Some("100"));
        assert_eq!(effective, 128);
        assert!(warning.is_some());
        // Unparseable: default, with a warning (never silent).
        let (effective, warning) = resolve_min_tt_clusters(Some("not-a-number"));
        assert_eq!(effective, DEFAULT_MIN_TT_CLUSTERS);
        assert!(warning.is_some());
    }

    #[test]
    fn resolve_min_tt_clusters_with_large_only_replaces_the_unset_default() {
        // Unset + opt-in: the large capacity, no warning.
        assert_eq!(
            resolve_min_tt_clusters_with_large(None, true),
            (LARGE_MIN_TT_CLUSTERS, None)
        );
        // Unset without the opt-in: the historical default.
        assert_eq!(
            resolve_min_tt_clusters_with_large(None, false),
            (DEFAULT_MIN_TT_CLUSTERS, None)
        );
        // An explicit value always wins over the flag and resolves
        // exactly as before.
        assert_eq!(
            resolve_min_tt_clusters_with_large(Some("64"), true),
            (64, None)
        );
        assert_eq!(
            resolve_min_tt_clusters_with_large(Some("32768"), true),
            (1 << 15, None)
        );
        // An explicit but unparseable value keeps the historical
        // fallback (default + warning); the flag does not rescue it.
        let (effective, warning) = resolve_min_tt_clusters_with_large(Some("not-a-number"), true);
        assert_eq!(effective, DEFAULT_MIN_TT_CLUSTERS);
        assert!(warning.is_some());
    }

    #[test]
    fn bounded_disproof_certificate_extract_verify_and_forgeries() {
        // z076 has strict shortest mate = 9 plies; therefore at max_plies = 5
        // a valid BoundedDisproofCertificate must exist and pass independent
        // replay verification.
        let root =
            Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
        let mut tt = shortest_tt::BoundedTt::with_clusters(256);
        let mut bounds = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(2_000_000));
        {
            let mut solver = shortest_tt::BoundedTtDfpn::new(&mut tt, &mut bounds, false, &mut ctl);
            let res = solver.solve(&root, true, MateLen::from_plies(5));
            assert_eq!(res.dn, 0, "z076 must be disproven at 5 plies");
            assert!(!res.hd);
        }
        let cert = tt
            .extract_bounded_disproof_certificate(&root, Color::Black, &mut bounds, 5, &mut ctl)
            .expect("extraction must not abort")
            .expect("disproven 5-ply z076 must yield a certificate");
        assert_eq!(cert.attacker(), Color::Black);
        assert_eq!(cert.max_plies(), 5);
        assert!(
            !cert.is_empty(),
            "5-ply certificate must record AND choices"
        );

        // Positive control: valid certificate verifies.
        assert_eq!(
            verify_bounded_disproof_certificate(&root, 5, &cert, &mut Control::unlimited()),
            Ok(true)
        );

        // Forgery 1: wrong attacker color.
        let mut bad = cert.clone();
        bad.attacker = Color::White;
        assert_eq!(
            verify_bounded_disproof_certificate(&root, 5, &bad, &mut Control::unlimited()),
            Ok(false)
        );

        // Forgery 2: max_plies mismatch.
        assert_eq!(
            verify_bounded_disproof_certificate(&root, 7, &cert, &mut Control::unlimited()),
            Ok(false)
        );
        let mut bad_max = cert.clone();
        bad_max.max_plies = 7;
        assert_eq!(
            verify_bounded_disproof_certificate(&root, 7, &bad_max, &mut Control::unlimited()),
            Ok(false)
        );

        // Forgery 3: depth cap exceeded.
        let mut bad_cap = cert.clone();
        bad_cap.max_plies = MAX_BOUNDED_CERT_DEPTH + 1;
        assert_eq!(
            verify_bounded_disproof_certificate(
                &root,
                MAX_BOUNDED_CERT_DEPTH + 1,
                &bad_cap,
                &mut Control::unlimited()
            ),
            Ok(false)
        );

        // Forgery 4: empty choices at max_plies = 5 (missing AND choices).
        let empty = BoundedDisproofCertificate {
            attacker: Color::Black,
            max_plies: 5,
            choices: HashMap::new(),
        };
        assert_eq!(
            verify_bounded_disproof_certificate(&root, 5, &empty, &mut Control::unlimited()),
            Ok(false)
        );

        // Forgery 5: replace a reachable AND choice with an illegal move (king staying put).
        let mut bad_move = cert.clone();
        let first_and = checking_moves(&root)
            .into_iter()
            .map(|mv| root.apply(mv))
            .find(|b| cert.choices.contains_key(&BoardCoreKey::from_board(b)))
            .expect("at least one ply-1 AND node must be in cert.choices");
        let first_and_key = BoardCoreKey::from_board(&first_and);
        let ksq = first_and.king_sq(Color::White).unwrap();
        bad_move.choices.insert(
            first_and_key,
            vec![(
                5,
                pack_hand(&MAX_HAND),
                0,
                Move {
                    from: Some(ksq),
                    to: ksq,
                    promote: false,
                    drop_kind: None,
                },
            )],
        );
        assert_eq!(
            verify_bounded_disproof_certificate(&root, 5, &bad_move, &mut Control::unlimited()),
            Ok(false)
        );

        // Forgery 6: remove a reachable ply-1 AND choice.
        let mut missing_and = cert.clone();
        missing_and.choices.remove(&first_and_key);
        assert_eq!(
            verify_bounded_disproof_certificate(&root, 5, &missing_and, &mut Control::unlimited()),
            Ok(false)
        );

        // Forgery 7: mate-in-3 root cannot be certified disproven at max_plies = 3.
        let mate3 = Board::from_sfen("3sks3/9/4+P4/9/9/+B8/9/9/9 b S2rb4gs4n4l17p 1").unwrap();
        let mut tt3 = shortest_tt::BoundedTt::with_clusters(64);
        let mut bounds3 = SharedBounds::new(Color::Black, true);
        assert!(
            matches!(
                tt3.extract_bounded_disproof_certificate(
                    &mate3,
                    Color::Black,
                    &mut bounds3,
                    3,
                    &mut Control::unlimited()
                ),
                Ok(None)
            ),
            "mate-in-3 position must not extract a 3-ply disproof certificate"
        );
        let mut forged_choices: HashMap<BoardCoreKey, Vec<(u16, u32, u32, Move)>> = HashMap::new();
        for mv in checking_moves(&mate3) {
            let child = mate3.apply(mv);
            let (real, inter) = crate::movegen::evasion_moves(&child);
            if let Some(&ev) = real.first().or_else(|| inter.first()) {
                forged_choices
                    .entry(BoardCoreKey::from_board(&child))
                    .or_default()
                    .push((2, pack_hand(&MAX_HAND), 0, ev));
            }
        }
        let forged_mate3 = BoundedDisproofCertificate {
            attacker: Color::Black,
            max_plies: 3,
            choices: forged_choices,
        };
        assert_eq!(
            verify_bounded_disproof_certificate(
                &mate3,
                3,
                &forged_mate3,
                &mut Control::unlimited()
            ),
            Ok(false)
        );
    }

    #[test]
    fn exact_minimal_gate_downgrades_poisoned_transferred_disproof() {
        // Issue #205 fault-injection test:
        // `pos` has a 1-ply mate (`G*5b`) AND a valid 3-ply mate (`S*5b -> K4b/K6b -> G*4c/G*6c`).
        // Injecting a poisoned Method A `TransferredDisproof` for `pos` into `SharedBounds`
        // causes the bounded probe at `target_plies = 1` to hit the poisoned TT entry and
        // return `dn == 0` immediately. The ExactMinimal promotion gate must reject this
        // unverified disproof via independent certificate extraction/verification and
        // downgrade to `Incomplete` while preserving `best_plies = 3` and recording the downgrade.
        let pos = Board::from_sfen("2llkll2/9/4P4/9/9/9/9/9/9 b SG 1").unwrap();
        let mv_g5b = Move::from_usi("G*5b").unwrap();
        assert!(is_mated(&pos.apply(mv_g5b)), "G*5b must be 1-ply mate");
        let mv_s5b = Move::from_usi("S*5b").unwrap();
        let after_s5b = pos.apply(mv_s5b);
        let (real, inter) = crate::movegen::evasion_moves(&after_s5b);
        assert!(inter.is_empty() && !real.is_empty());
        let mut dag = ProofDag::new();
        let mut replies = Vec::new();
        for ev in real {
            let after_ev = after_s5b.apply(ev);
            let mate1 = checking_moves(&after_ev)
                .into_iter()
                .find(|&m| is_mated(&after_ev.apply(m)))
                .expect("every evasion after S*5b must have a 1-ply mate");
            let atk_id = dag.add_attack(mate1, ProofDag::MATED_ID);
            replies.push((ev, atk_id));
        }
        let def_id = dag.add_defend(replies);
        let root_id = dag.add_attack(mv_s5b, def_id);
        dag.set_root(root_id);
        let dag = Arc::new(dag);
        assert_eq!(
            check_proof_dag_for_controlled(&pos, &dag, Color::Black, &mut Control::unlimited()),
            Ok(true)
        );

        // Positive control: toybox_01 (strict minimal = 3) cleanly certifies ExactMinimal(3).
        let toybox = Board::from_sfen("3sks3/9/4+P4/9/9/+B8/9/9/9 b S2rb4gs4n4l17p 1").unwrap();
        let mut solver = crate::dfpn::DfpnSolver::new(500_000);
        solver.set_solve_mode(crate::dfpn::SolveMode::ProofDagOnly);
        let _ = solver.solve(&toybox);
        let toybox_dag = solver.last_proof_dag().unwrap().clone();
        let mut clean_bounds = SharedBounds::new(Color::Black, true);
        let mut ctl = Control::new(None, None, Some(500_000));
        match minimize_strict_mate_with_bounds(
            &toybox,
            Color::Black,
            5,
            Some(&toybox_dag),
            &mut clean_bounds,
            MinimizationPolicy::ProofDagGuided,
            &mut ctl,
        ) {
            ShortestOutcome::ExactMinimal {
                strict_plies,
                stats,
                ..
            } => {
                assert_eq!(strict_plies, 3);
                assert!(stats.disproof_cert_verified);
                assert_eq!(stats.disproof_cert_downgrades, 0);
            }
            other => panic!("expected ExactMinimal(3) on clean run, got {other:?}"),
        }

        // Poisoned transfer: must downgrade to Incomplete(best_plies = 3).
        let mut poisoned = SharedBounds::new(Color::Black, true);
        poisoned.record_transferred_disproof(TransferredDisproof {
            key_lo: pos.board_hash,
            key_hi: pos.board_hash2,
            is_or: true,
            hand_atk: crate::tt_dfpn::pack_hand(&crate::tt_dfpn::MAX_HAND),
            hand_def: 0,
            best_mv: None,
        });
        let mut ctl2 = Control::new(None, None, Some(500_000));
        match minimize_strict_mate_with_bounds(
            &pos,
            Color::Black,
            3,
            Some(&dag),
            &mut poisoned,
            MinimizationPolicy::ProofDagGuided,
            &mut ctl2,
        ) {
            ShortestOutcome::Incomplete {
                best_plies,
                best_pv,
                best_proof,
                stats,
                ..
            } => {
                assert_eq!(best_plies, 3, "verified upper bound must be preserved");
                assert!(best_pv.is_some());
                assert!(best_proof.is_some());
                assert!(!stats.disproof_cert_verified);
                assert_eq!(
                    stats.disproof_cert_downgrades, 1,
                    "gate must record the downgrade"
                );
            }
            ShortestOutcome::ExactMinimal { strict_plies, .. } => {
                panic!(
                    "poisoned TransferredDisproof must NEVER be promoted to ExactMinimal({strict_plies})"
                );
            }
        }
    }
}
