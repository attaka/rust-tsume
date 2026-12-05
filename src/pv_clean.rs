//! PV presentation cleaning: remove 駒余り (surplus pieces left in the
//! attacker's hand at mate) from a verified mate PV.
//!
//! Every line-selection stage of the engine (proof-DAG extraction,
//! strict minimization, futile-interposition filtering) chooses a
//! single witness line by length alone and never looks at the
//! attacker's hand in the final position. A presented PV can therefore
//! end with pieces still in hand, which disqualifies it as a solution
//! line under tsume conventions even though the mate proof itself is
//! unaffected. This module is a presentation-layer post-process: given
//! an already verified mate PV, it tries to find a *different* line of
//! exactly the same length that ends with the attacker's hand empty.
//!
//! Two proposal stages, cheapest first:
//!
//! 1. **Proof-DAG re-selection.** A dynamic program over the retained
//!    proof DAG computes, per node, the set of root-to-leaf path
//!    lengths that end at a mated leaf with an empty attacker hand. If
//!    the target length is achievable, one such line is reconstructed.
//!    Attacker moves are the proof's own; only defender replies are
//!    re-chosen, so the line's soundness reduces to the proof's.
//! 2. **Bounded line search outside the DAG (pace criterion).** When
//!    the DAG holds no clean line of the target length, an exact-length
//!    search constructs one directly. An attacker move is admissible
//!    only if it forces mate within the *pace* of the root proof
//!    (root proven bound minus elapsed plies) -- the same semantics the
//!    engine's own witness PVs satisfy, and the criterion that also
//!    covers witness PVs shorter than the proven bound. The
//!    forced-mate queries are delegated to the engine's existing
//!    bounded AND/OR search ([`Solver::solve_defender`]); this module
//!    implements no mate search of its own.
//!
//! A candidate is substituted only if it passes [`verify_pv`] and a
//! replay confirms mate with an empty attacker hand at the same length
//! as the original PV. Any failure -- no clean line found, budget
//! exhausted, external stop -- returns `None` and the caller keeps the
//! original line. Verdicts, proven bounds, and minimality flags are
//! never touched: this module only ever replaces one verified witness
//! line with another verified witness line of the same length.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use crate::board::{Board, Move};
use crate::control::Control;
use crate::movegen::{checking_moves, evasion_moves, is_mated};
use crate::piece::Color;
use crate::proof::{ProofDag, ProofDagNode};
use crate::solver::{verify_pv, SolveResult, Solver};

/// Budgets for the stage-2 bounded line search.
#[derive(Debug, Clone, Copy)]
pub struct CleanConfig {
    /// Total node budget for stage 2, counted as line-search
    /// expansions plus the nodes reported by the forced-mate oracle.
    pub stage2_node_budget: u64,
    /// Node limit of a single forced-mate oracle query.
    pub stage2_query_node_limit: u64,
}

impl Default for CleanConfig {
    fn default() -> Self {
        CleanConfig {
            stage2_node_budget: 200_000,
            stage2_query_node_limit: 20_000,
        }
    }
}

fn hand_empty(board: &Board, color: Color) -> bool {
    board.hand(color).iter().all(|&n| n == 0)
}

fn replay(board: &Board, pv: &[Move]) -> Board {
    let mut b = board.clone();
    for &mv in pv {
        b = b.apply(mv);
    }
    b
}

/// The substitution gate: same length as the original PV, passes the
/// engine's line verifier, and replays to a mate with the attacker's
/// hand empty.
fn verify_candidate(board: &Board, target_len: usize, cand: &[Move]) -> bool {
    if cand.len() != target_len || !verify_pv(board, cand) {
        return false;
    }
    let fin = replay(board, cand);
    is_mated(&fin) && hand_empty(&fin, board.turn)
}

/// Try to replace `pv` (a verified mate line for `board`) with a
/// same-length line that ends with the attacker's hand empty.
///
/// `dag` is the retained proof DAG for `board` when available (stage 1
/// and the stage-2 move ordering / shortcuts are built on it), and
/// `proven_bound` the root's proven forced-mate upper bound (the stage
/// -2 pace). Returns `None` when the PV is already clean, when no
/// clean line is found within budget, or when `ctl` stops the work;
/// the caller then keeps the original PV unchanged.
#[allow(clippy::too_many_arguments)]
pub fn clean_pv(
    board: &Board,
    pv: &[Move],
    dag: Option<&ProofDag>,
    proven_bound: Option<usize>,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    ctl: &mut Control,
    cfg: &CleanConfig,
) -> Option<Vec<Move>> {
    if pv.is_empty() {
        return None;
    }
    let target = pv.len();
    let fin = replay(board, pv);
    if hand_empty(&fin, board.turn) {
        return None; // already clean: nothing to fix
    }
    if ctl.check_now().is_err() {
        return None;
    }
    let attacker = board.turn;

    // Stage 1: re-select a line inside the proof DAG. The DP encodes
    // achievable lengths in a u64 bitmask, so it only applies to
    // lengths below 64 plies (every currently observed case is far
    // below that; longer lines fall through to stage 2 / fallback).
    let mut dp: Option<DagDp> = None;
    if let Some(dag) = dag {
        let mut d = DagDp::new(dag, attacker);
        if target < 64 {
            let root_mask = d.clean_mask(dag.root.0, board, ctl);
            if d.aborted {
                return None;
            }
            if root_mask & (1u64 << target) != 0 {
                if let Some(cand) = d.reconstruct(board, target) {
                    if verify_candidate(board, target, &cand) {
                        return Some(cand);
                    }
                }
            }
        }
        dp = Some(d);
    }
    if ctl.check_now().is_err() {
        return None;
    }

    // Stage 2: bounded exact-length search outside the DAG, pace
    // criterion. Needs the root proven bound for the pace and (for
    // ordering / shortcuts) the DAG position index; without a DAG the
    // index is empty and the search still runs, just less guided.
    let root_bound = proven_bound?;
    if target > 200 {
        return None;
    }
    let empty_value = HashMap::new();
    let empty_moves = HashMap::new();
    let empty_defend = HashMap::new();
    let (pos_value, pos_attack_move, pos_defend) = match (dag, dp.as_mut()) {
        (Some(dag), Some(d)) => {
            d.index_positions(dag.root.0, board);
            (&d.pos_value, &d.pos_attack_move, &d.pos_defend)
        }
        _ => (&empty_value, &empty_moves, &empty_defend),
    };
    let mut search = LineSearch::new(
        attacker,
        pos_value,
        pos_attack_move,
        pos_defend,
        root_bound,
        target,
        stop,
        deadline,
        cfg,
    );
    let mut path: HashSet<u64> = HashSet::new();
    path.insert(board.key());
    let found = search.line(board, target as u8, &mut path, ctl);
    match found {
        Some(cand) if verify_candidate(board, target, &cand) => Some(cand),
        _ => None,
    }
}

// ---------------------------------------------------------------------
// Stage 1: DP over the proof DAG.
// ---------------------------------------------------------------------

struct DagDp<'a> {
    dag: &'a ProofDag,
    attacker: Color,
    /// (node id, board key) -> (board, achievable-clean-length bitmask)
    memo: HashMap<(u32, u64), (Board, u64)>,
    /// node id -> longest root-to-leaf path length within the DAG
    value_memo: HashMap<u32, usize>,
    /// board key -> DAG longest-path value (stage-2 FM shortcut)
    pos_value: HashMap<u64, usize>,
    /// board key -> the proof's attacker move at that position
    pos_attack_move: HashMap<u64, Move>,
    /// board key -> defender replies with child DAG values
    pos_defend: HashMap<u64, Vec<(Move, usize)>>,
    /// (node id, board key) pairs already indexed by `index_positions`
    indexed: HashSet<(u32, u64)>,
    steps: u64,
    aborted: bool,
}

impl<'a> DagDp<'a> {
    fn new(dag: &'a ProofDag, attacker: Color) -> Self {
        DagDp {
            dag,
            attacker,
            memo: HashMap::new(),
            value_memo: HashMap::new(),
            pos_value: HashMap::new(),
            pos_attack_move: HashMap::new(),
            pos_defend: HashMap::new(),
            indexed: HashSet::new(),
            steps: 0,
            aborted: false,
        }
    }

    /// Charge the shared control every so often; once it stops, the
    /// whole cleaning attempt is abandoned (the caller keeps the
    /// original PV, so an abort here is always safe).
    fn pace(&mut self, ctl: &mut Control) {
        self.steps += 1;
        if self.steps.is_multiple_of(256) && ctl.step().is_err() {
            self.aborted = true;
        }
    }

    /// Bitmask of path lengths from this node to a mated leaf at which
    /// the attacker's hand is empty. Bit `l` set <=> a clean line of
    /// exactly `l` plies exists below this node.
    fn clean_mask(&mut self, id: u32, board: &Board, ctl: &mut Control) -> u64 {
        if self.aborted {
            return 0;
        }
        self.pace(ctl);
        let key = (id, board.key());
        if let Some((b, mask)) = self.memo.get(&key) {
            if *b == *board {
                return *mask;
            }
            // Same id reached with a different board (hash collision
            // or a specialised DAG node): recompute rather than trust
            // the memo. The final candidate is verified independently
            // either way.
        }
        let mask = match &self.dag.nodes[id as usize] {
            ProofDagNode::Mated => {
                if hand_empty(board, self.attacker) {
                    1u64
                } else {
                    0
                }
            }
            ProofDagNode::Attack { mv, child } => {
                let next = board.apply(*mv);
                self.clean_mask(child.0, &next, ctl) << 1
            }
            ProofDagNode::Defend { replies } => {
                let mut acc = 0u64;
                for (mv, child) in replies {
                    let next = board.apply(*mv);
                    acc |= self.clean_mask(child.0, &next, ctl) << 1;
                    if self.aborted {
                        return 0;
                    }
                }
                acc
            }
        };
        if !self.aborted {
            self.memo.insert(key, (board.clone(), mask));
        }
        mask
    }

    /// Longest path length (plies) from this node to a mated leaf,
    /// purely structural (board independent).
    fn dag_value(&mut self, id: u32) -> usize {
        if let Some(&v) = self.value_memo.get(&id) {
            return v;
        }
        let v = match &self.dag.nodes[id as usize] {
            ProofDagNode::Mated => 0,
            ProofDagNode::Attack { child, .. } => 1 + self.dag_value(child.0),
            ProofDagNode::Defend { replies } => {
                1 + replies
                    .iter()
                    .map(|(_, c)| self.dag_value(c.0))
                    .max()
                    .unwrap_or(0)
            }
        };
        self.value_memo.insert(id, v);
        v
    }

    /// Index every reachable node's board key -> DAG value / moves,
    /// for the stage-2 ordering and forced-mate shortcuts.
    fn index_positions(&mut self, id: u32, board: &Board) {
        if !self.indexed.insert((id, board.key())) {
            return;
        }
        let v = self.dag_value(id);
        self.pos_value.entry(board.key()).or_insert(v);
        match &self.dag.nodes[id as usize] {
            ProofDagNode::Mated => {}
            ProofDagNode::Attack { mv, child } => {
                self.pos_attack_move.entry(board.key()).or_insert(*mv);
                let next = board.apply(*mv);
                self.index_positions(child.0, &next);
            }
            ProofDagNode::Defend { replies } => {
                let entry: Vec<(Move, usize)> = replies
                    .iter()
                    .map(|(mv, c)| (*mv, self.dag_value(c.0)))
                    .collect();
                self.pos_defend.entry(board.key()).or_insert(entry);
                for (mv, child) in replies {
                    let next = board.apply(*mv);
                    self.index_positions(child.0, &next);
                }
            }
        }
    }

    /// Reconstruct one clean line of exactly `len` plies from the root.
    fn reconstruct(&mut self, board: &Board, len: usize) -> Option<Vec<Move>> {
        let mut out = Vec::new();
        let mut cur = board.clone();
        let mut id = self.dag.root.0;
        let mut rem = len;
        let mut ctl = Control::unlimited();
        loop {
            match &self.dag.nodes[id as usize] {
                ProofDagNode::Mated => {
                    return if rem == 0 && hand_empty(&cur, self.attacker) {
                        Some(out)
                    } else {
                        None
                    };
                }
                ProofDagNode::Attack { mv, child } => {
                    if rem == 0 {
                        return None;
                    }
                    let next = cur.apply(*mv);
                    let mask = self.clean_mask(child.0, &next, &mut ctl);
                    if mask & (1u64 << (rem - 1)) == 0 {
                        return None;
                    }
                    out.push(*mv);
                    cur = next;
                    id = child.0;
                    rem -= 1;
                }
                ProofDagNode::Defend { replies } => {
                    if rem == 0 {
                        return None;
                    }
                    let mut advanced = false;
                    for (mv, child) in replies {
                        let next = cur.apply(*mv);
                        let mask = self.clean_mask(child.0, &next, &mut ctl);
                        if mask & (1u64 << (rem - 1)) != 0 {
                            out.push(*mv);
                            cur = next;
                            id = child.0;
                            rem -= 1;
                            advanced = true;
                            break;
                        }
                    }
                    if !advanced {
                        return None;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------
// Stage 2: bounded exact-length clean-line search outside the DAG.
// ---------------------------------------------------------------------

struct LineSearch<'a> {
    attacker: Color,
    /// (board key, plies) -> forced-mate verdict of the oracle /
    /// shortcut layer. Only conclusive answers and budget-exhausted
    /// negatives are stored; both are safe to reuse within one
    /// `clean_pv` call (see `fm`).
    fm_cache: HashMap<(u64, u8), bool>,
    /// (board key, plies left) -> exact-length line failure memo
    line_fail: HashSet<(u64, u8)>,
    /// board key -> DAG longest-path value (FM shortcut)
    pos_value: &'a HashMap<u64, usize>,
    pos_attack_move: &'a HashMap<u64, Move>,
    pos_defend: &'a HashMap<u64, Vec<(Move, usize)>>,
    /// Root proven bound the pace is measured against.
    root_bound: usize,
    target_len: usize,
    /// The engine's bounded AND/OR search, reused as the forced-mate
    /// oracle (strict, mudaai-allowing mode).
    oracle: Solver,
    /// Line-search expansions plus oracle-reported nodes.
    nodes: u64,
    node_budget: u64,
    query_node_limit: u64,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    aborted: bool,
}

impl<'a> LineSearch<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        attacker: Color,
        pos_value: &'a HashMap<u64, usize>,
        pos_attack_move: &'a HashMap<u64, Move>,
        pos_defend: &'a HashMap<u64, Vec<(Move, usize)>>,
        root_bound: usize,
        target_len: usize,
        stop: Option<Arc<AtomicBool>>,
        deadline: Option<Instant>,
        cfg: &CleanConfig,
    ) -> Self {
        let mut oracle = Solver::new(cfg.stage2_query_node_limit);
        oracle.set_exclude_mudaai(false);
        oracle.set_cancellation(stop.clone(), deadline);
        LineSearch {
            attacker,
            fm_cache: HashMap::new(),
            line_fail: HashSet::new(),
            pos_value,
            pos_attack_move,
            pos_defend,
            root_bound,
            target_len,
            oracle,
            nodes: 0,
            node_budget: cfg.stage2_node_budget,
            query_node_limit: cfg.stage2_query_node_limit,
            stop,
            deadline,
            aborted: false,
        }
    }

    fn externally_stopped(&self) -> bool {
        if let Some(s) = &self.stop {
            if s.load(std::sync::atomic::Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(d) = self.deadline {
            if Instant::now() >= d {
                return true;
            }
        }
        false
    }

    /// Checking moves ordered for the clean-line search: the proof
    /// DAG's move first, then drops of piece types the attacker holds
    /// most of (shedding surplus), then other moves, captures last.
    fn ordered_checks(&self, board: &Board) -> Vec<Move> {
        let mut moves = checking_moves(board);
        let has_dag_first = if let Some(&dag_mv) = self.pos_attack_move.get(&board.key()) {
            if let Some(pos) = moves.iter().position(|&m| m == dag_mv) {
                moves.remove(pos);
                moves.insert(0, dag_mv);
                true
            } else {
                false
            }
        } else {
            false
        };
        if moves.len() > 1 {
            let hand = *board.hand(self.attacker);
            let key = |mv: &Move| -> (usize, usize) {
                match mv.drop_kind {
                    Some(kind) => {
                        let idx = kind as usize;
                        let cnt = if idx < 7 { hand[idx] as usize } else { 0 };
                        (0, usize::MAX - cnt)
                    }
                    None => {
                        // Captures (a board move landing on an enemy
                        // piece) go last: they grow the hand.
                        let is_capture = board.squares[mv.to as usize].is_some();
                        if is_capture {
                            (2, 0)
                        } else {
                            (1, 0)
                        }
                    }
                }
            };
            if has_dag_first {
                let dag_first = moves[0];
                let mut rest: Vec<Move> = moves.drain(1..).collect();
                rest.sort_by_key(|mv| key(mv));
                moves = vec![dag_first];
                moves.extend(rest);
            } else {
                moves.sort_by_key(|mv| key(mv));
            }
        }
        moves
    }

    /// Evasions with the proof DAG's replies first, longest child
    /// value (stubbornest defence) first.
    fn ordered_evasions(&self, board: &Board) -> Vec<Move> {
        let (real, inter) = evasion_moves(board);
        let mut all: Vec<Move> = real.into_iter().chain(inter).collect();
        if let Some(replies) = self.pos_defend.get(&board.key()) {
            let mut rank: HashMap<Move, usize> = HashMap::new();
            for (mv, v) in replies {
                rank.insert(*mv, *v);
            }
            all.sort_by(|a, b| {
                let ka = rank.get(a).map_or((0usize, 0usize), |v| (1, *v));
                let kb = rank.get(b).map_or((0usize, 0usize), |v| (1, *v));
                kb.cmp(&ka)
            });
        }
        all
    }

    /// Forced mate within `k` plies from a defender-to-move position
    /// (the position right after an attacker move).
    ///
    /// The DAG shortcut answers from the proof itself when the proven
    /// bound for the position already fits in `k`. Otherwise the query
    /// is delegated to the bounded AND/OR oracle. A `Mate` answer is
    /// used only as an admissibility hint for the line search (the
    /// constructed line itself forbids path repetitions and is
    /// verified before substitution); a `NoMateWithinDepth` answer is
    /// a path-independent negative -- the oracle's fresh-path search
    /// space is a superset of any path-constrained one, so the
    /// negative transfers. `Unknown` (budget / stop) counts as
    /// inadmissible and, once the stage budget is spent, aborts the
    /// stage.
    fn fm(&mut self, board: &Board, k: u8) -> bool {
        if self.aborted {
            return false;
        }
        if is_mated(board) {
            return true;
        }
        if k == 0 {
            return false;
        }
        if let Some(&v) = self.pos_value.get(&board.key()) {
            if v <= k as usize {
                return true;
            }
        }
        let key = (board.key(), k);
        if let Some(&r) = self.fm_cache.get(&key) {
            return r;
        }
        if self.nodes >= self.node_budget || self.externally_stopped() {
            self.aborted = true;
            return false;
        }
        let remaining = self.node_budget - self.nodes;
        self.oracle.node_limit = self.query_node_limit.min(remaining).max(1);
        let (result, used) = match self.oracle.solve_defender(board, k as usize) {
            SolveResult::Mate { nodes, .. } => (true, nodes),
            SolveResult::NoMateWithinDepth { nodes } => (false, nodes),
            SolveResult::Unknown { nodes } => (false, nodes),
        };
        self.nodes = self.nodes.saturating_add(used);
        if self.nodes >= self.node_budget || self.externally_stopped() {
            self.aborted = true;
        }
        self.fm_cache.insert(key, result);
        result
    }

    /// Exists a presentable line of exactly `k` plies from `board`
    /// ending mated with an empty attacker hand, where every attacker
    /// move on the line forces mate within the root proof's pace.
    /// `path` holds board keys on the current line (repetition =
    /// attacker failure, matching the engine model).
    fn line(
        &mut self,
        board: &Board,
        k: u8,
        path: &mut HashSet<u64>,
        ctl: &mut Control,
    ) -> Option<Vec<Move>> {
        if self.aborted {
            return None;
        }
        if k == 0 {
            return if board.turn != self.attacker
                && is_mated(board)
                && hand_empty(board, self.attacker)
            {
                Some(Vec::new())
            } else {
                None
            };
        }
        let key = (board.key(), k);
        if self.line_fail.contains(&key) {
            return None;
        }
        // Hand prune: each remaining attacker move can shed at most
        // one piece from the hand, and captures only add pieces, so a
        // hand larger than the number of remaining attacker moves can
        // never end empty.
        {
            let h: u32 = board.hand(self.attacker).iter().map(|&n| n as u32).sum();
            let atk_moves_left = if board.turn == self.attacker {
                (k as u32).div_ceil(2)
            } else {
                k as u32 / 2
            };
            if h > atk_moves_left {
                self.line_fail.insert(key);
                return None;
            }
        }
        self.nodes += 1;
        if self.nodes > self.node_budget {
            self.aborted = true;
            return None;
        }
        if self.nodes.is_multiple_of(256) && ctl.step().is_err() {
            self.aborted = true;
            return None;
        }
        let result = if board.turn == self.attacker {
            let mut found = None;
            for mv in self.ordered_checks(board) {
                let next = board.apply(mv);
                if path.contains(&next.key()) {
                    continue;
                }
                // The chosen attacker move must genuinely force mate
                // within the root proof's pace: the bound minus the
                // plies consumed up to and including this move.
                let depth = self.target_len - k as usize;
                let fm_k = self
                    .root_bound
                    .saturating_sub(depth + 1)
                    .min(u8::MAX as usize) as u8;
                if !self.fm(&next, fm_k) {
                    if self.aborted {
                        break;
                    }
                    continue;
                }
                path.insert(next.key());
                if let Some(mut rest) = self.line(&next, k - 1, path, ctl) {
                    let mut pv = vec![mv];
                    pv.append(&mut rest);
                    found = Some(pv);
                    path.remove(&next.key());
                    break;
                }
                path.remove(&next.key());
                if self.aborted {
                    break;
                }
            }
            found
        } else {
            if is_mated(board) {
                // Mated before the line length is exhausted: this is
                // a shorter line, not an exact-length one.
                None
            } else {
                let evasions = self.ordered_evasions(board);
                let mut found = None;
                for mv in evasions.iter() {
                    let next = board.apply(*mv);
                    if path.contains(&next.key()) {
                        continue;
                    }
                    path.insert(next.key());
                    if let Some(mut rest) = self.line(&next, k - 1, path, ctl) {
                        let mut pv = vec![*mv];
                        pv.append(&mut rest);
                        found = Some(pv);
                        path.remove(&next.key());
                        break;
                    }
                    path.remove(&next.key());
                    if self.aborted {
                        break;
                    }
                }
                found
            }
        };
        if result.is_none() && !self.aborted {
            self.line_fail.insert(key);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::ProofDag;

    fn unlimited() -> Control<'static> {
        Control::unlimited()
    }

    #[test]
    fn empty_pv_is_left_alone() {
        let board = Board::from_sfen("4k4/9/9/9/9/9/9/9/4K4 b - 1").unwrap();
        let mut ctl = unlimited();
        assert!(clean_pv(
            &board,
            &[],
            None,
            None,
            None,
            None,
            &mut ctl,
            &CleanConfig::default()
        )
        .is_none());
    }

    // Head-gold mate in 1: the gold on 2c steps to 1b, checking the
    // king on 1a; the rook on 1i covers the capture square and the
    // gold itself covers 2a / 2b.
    const MATE1: &str = "8k/9/7G1/9/9/9/9/9/K7R b - 1";
    const MATE1_SURPLUS: &str = "8k/9/7G1/9/9/9/9/9/K7R b G 1";

    #[test]
    fn already_clean_pv_is_left_alone() {
        // Mate in 1 with an empty hand from the start: nothing to fix,
        // and no DAG / bound is needed to decide that.
        let board = Board::from_sfen(MATE1).unwrap();
        let pv = vec![Move::from_usi("2c1b").unwrap()];
        let fin = replay(&board, &pv);
        assert!(is_mated(&fin) && hand_empty(&fin, board.turn));
        let mut ctl = unlimited();
        assert!(clean_pv(
            &board,
            &pv,
            None,
            None,
            None,
            None,
            &mut ctl,
            &CleanConfig::default()
        )
        .is_none());
    }

    #[test]
    fn surplus_pv_without_dag_or_bound_falls_back() {
        // Same mate in 1, but the attacker also holds a gold that the
        // line never uses: the PV is surplus. With neither a proof DAG
        // nor a proven bound there is nothing to re-select from, so
        // the attempt must fall back (None), never fabricate a line.
        let board = Board::from_sfen(MATE1_SURPLUS).unwrap();
        let pv = vec![Move::from_usi("2c1b").unwrap()];
        let fin = replay(&board, &pv);
        assert!(is_mated(&fin) && !hand_empty(&fin, board.turn));
        let mut ctl = unlimited();
        assert!(clean_pv(
            &board,
            &pv,
            None,
            None,
            None,
            None,
            &mut ctl,
            &CleanConfig::default()
        )
        .is_none());
    }

    #[test]
    fn stage2_pace_search_sheds_the_spare_piece() {
        // With the root proven bound (1 ply) but no DAG, stage 2 must
        // find the other mate in 1: dropping the spare gold on 1b,
        // which empties the hand.
        let board = Board::from_sfen(MATE1_SURPLUS).unwrap();
        let pv = vec![Move::from_usi("2c1b").unwrap()];
        let mut ctl = unlimited();
        let cleaned = clean_pv(
            &board,
            &pv,
            None,
            Some(1),
            None,
            None,
            &mut ctl,
            &CleanConfig::default(),
        )
        .expect("a clean mate-in-1 exists via the gold drop");
        assert_eq!(cleaned, vec![Move::from_usi("G*1b").unwrap()]);
    }

    #[test]
    fn dag_without_clean_line_and_no_bound_falls_back() {
        // A hand-built proof DAG whose only line is the surplus mate:
        // its leaf is reached with the spare gold still in hand, so
        // stage 1 finds no clean line of length 1, and without a
        // proven bound stage 2 cannot run -- the attempt falls back.
        let board = Board::from_sfen(MATE1_SURPLUS).unwrap();
        let mv = Move::from_usi("2c1b").unwrap();
        let mut dag = ProofDag::new();
        let atk = dag.add_attack(mv, ProofDag::MATED_ID);
        dag.set_root(atk);
        let pv = vec![mv];
        let mut ctl = unlimited();
        assert!(clean_pv(
            &board,
            &pv,
            Some(&dag),
            None,
            None,
            None,
            &mut ctl,
            &CleanConfig::default()
        )
        .is_none());
    }

    #[test]
    fn stage2_large_root_bound_does_not_wrap_u8() {
        let board = Board::from_sfen(MATE1_SURPLUS).unwrap();
        let pv = vec![Move::from_usi("2c1b").unwrap()];
        let mut ctl = unlimited();
        let cleaned = clean_pv(
            &board,
            &pv,
            None,
            Some(257),
            None,
            None,
            &mut ctl,
            &CleanConfig::default(),
        )
        .expect("root_bound=257 must saturate to u8::MAX rather than wrap to 0");
        assert_eq!(cleaned, vec![Move::from_usi("G*1b").unwrap()]);
    }
}
