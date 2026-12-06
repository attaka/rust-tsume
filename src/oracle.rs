//! Least-fixed-point oracle v2 (Phase 0-B + Phase E-1).
//!
//! An independent reference solver used to validate the df-pn search.
//! It knows nothing about proof numbers, thresholds, or search
//! heuristics: it enumerates the reachable game graph incrementally
//! and computes the set W of positions from which the attacker forces
//! mate, via the least fixed point:
//!
//! ```text
//! W_0     = { defender-to-move positions that are mated }
//! W_{n+1} = W_n ∪ Pre_OR(W_n) ∪ Pre_AND(W_n)
//! ```
//!
//! Phase E-1 upgrades both layers:
//! * [`solve_graph`] uses reverse-edge BFS backward propagation in
//!   `O(V + E)` time instead of iterative full-graph relaxation sweeps,
//!   and supports explicit unexpanded frontier masks via
//!   [`solve_graph_with_frontier`]. The original relaxation loop is
//!   retained as [`solve_graph_reference`] for differential testing.
//! * [`oracle_solve`] expands the shogi graph incrementally across
//!   deepening plies using exact zero-allocation board keys
//!   (`ExactKey`, comparing full squares, hands, and turn rather than
//!   Zobrist hashes alone) and direct evasion generation, eliminating
//!   redundant re-enumeration and `to_sfen()` string overhead.
//!
//! Two evaluation contracts share this machinery and must not be
//! substituted for one another (decided 2026-12-03): contract A
//! ([`oracle_solve_as`]) is the positional query above — every
//! position is a fresh root with empty history. Contract B
//! ([`oracle_solve_as_root_visited`]) evaluates a position in the
//! first-repetition-failure game with a pre-visited original root,
//! implemented by registering the root's exact state as a non-mating
//! absorbing state during enumeration.

use crate::board::{Board, Move};
use crate::movegen::{checking_moves, evasion_moves, in_check, legal_moves};
use crate::piece::{Color, Piece};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};

/// Node kind in an abstract AND/OR graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// Attacker to move: joins W when any child is in W.
    Or,
    /// Defender to move: joins W when all children are in W.
    And,
}

/// An abstract AND/OR graph. `mate_leaf[i]` marks terminal AND
/// nodes that are mated (the seeds of W). AND nodes that are not
/// mate leaves and have no children never join W.
#[derive(Debug, Clone)]
pub struct Graph {
    pub kinds: Vec<NodeKind>,
    pub children: Vec<Vec<usize>>,
    pub mate_leaf: Vec<bool>,
}

/// Least fixed point of W using the original iterative relaxation loop
/// (`solve_graph` v1). Kept as an independent differential-test oracle
/// for [`solve_graph`].
pub fn solve_graph_reference(graph: &Graph) -> Vec<Option<u32>> {
    let n = graph.kinds.len();
    let mut dist: Vec<Option<u32>> = vec![None; n];
    for i in 0..n {
        if graph.mate_leaf[i] {
            dist[i] = Some(0);
        }
    }
    loop {
        let mut changed = false;
        for i in 0..n {
            if graph.mate_leaf[i] {
                continue;
            }
            let cand = match graph.kinds[i] {
                NodeKind::Or => graph.children[i]
                    .iter()
                    .filter_map(|&c| dist[c])
                    .min()
                    .map(|d| d + 1),
                NodeKind::And => {
                    if graph.children[i].is_empty() {
                        None
                    } else if graph.children[i].iter().all(|&c| dist[c].is_some()) {
                        graph.children[i]
                            .iter()
                            .filter_map(|&c| dist[c])
                            .max()
                            .map(|d| d + 1)
                    } else {
                        None
                    }
                }
            };
            match (cand, dist[i]) {
                (Some(d), None) => {
                    dist[i] = Some(d);
                    changed = true;
                }
                (Some(d), Some(cur)) if d < cur => {
                    dist[i] = Some(d);
                    changed = true;
                }
                _ => {}
            }
        }
        if !changed {
            return dist;
        }
    }
}

/// Core `O(V + E)` reverse-edge BFS least-fixed-point solver on graph
/// slices, treating any node `i` with `frontier.get(i) == Some(&true)`
/// as an unexpanded frontier leaf (unproven).
fn solve_slices(
    kinds: &[NodeKind],
    children: &[Vec<usize>],
    mate_leaf: &[bool],
    frontier: &[bool],
) -> Vec<Option<u32>> {
    let n = kinds.len();
    let mut dist: Vec<Option<u32>> = vec![None; n];
    if n == 0 {
        return dist;
    }

    let is_frontier = |i: usize| frontier.get(i).copied().unwrap_or(false);
    let mut parents: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut remaining: Vec<usize> = vec![0; n];
    let mut seen_stamp: Vec<u32> = vec![0; n];

    for p in 0..n {
        if mate_leaf[p] || is_frontier(p) {
            continue;
        }
        // Stamp deduplicates parallel/duplicate edges (p -> c) per parent p
        // in O(deg(p)) without per-node hash sets.
        let stamp = (p + 1) as u32;
        for &c in &children[p] {
            if seen_stamp[c] != stamp {
                seen_stamp[c] = stamp;
                parents[c].push(p);
                remaining[p] += 1;
            }
        }
    }

    let mut queue: VecDeque<usize> = VecDeque::new();
    for i in 0..n {
        if mate_leaf[i] && !is_frontier(i) {
            dist[i] = Some(0);
            queue.push_back(i);
        }
    }

    while let Some(v) = queue.pop_front() {
        let dv = dist[v].expect("queued node must have distance");
        for &p in &parents[v] {
            if dist[p].is_some() {
                continue;
            }
            match kinds[p] {
                NodeKind::Or => {
                    dist[p] = Some(dv + 1);
                    queue.push_back(p);
                }
                NodeKind::And => {
                    remaining[p] -= 1;
                    if remaining[p] == 0 {
                        dist[p] = Some(dv + 1);
                        queue.push_back(p);
                    }
                }
            }
        }
    }

    dist
}

/// Least fixed point of the mate set W in `O(V + E)` time, respecting
/// an explicit unexpanded `frontier` mask (`frontier[i] == true` marks
/// unexpanded nodes whose true subgame has not been enumerated yet).
pub fn solve_graph_with_frontier(graph: &Graph, frontier: &[bool]) -> Vec<Option<u32>> {
    solve_slices(&graph.kinds, &graph.children, &graph.mate_leaf, frontier)
}

/// Least fixed point of the mate set W in `O(V + E)` time. Returns,
/// per node, the exact mate distance in plies for nodes in W, or `None`
/// for nodes from which the defender avoids mate forever.
pub fn solve_graph(graph: &Graph) -> Vec<Option<u32>> {
    solve_slices(&graph.kinds, &graph.children, &graph.mate_leaf, &[])
}

/// Contract B (root-visited) evaluation of an abstract graph: the
/// first-repetition-failure game in which `root` is already visited
/// before play begins.
///
/// This is the graph-level counterpart of
/// [`oracle_solve_as_root_visited`]. By the audit's transformation
/// model, the history game is equivalent to the positional game on the
/// graph in which `root` is replaced by a non-mating absorbing state
/// (an AND node with no children that is not a mate leaf): any line
/// that reaches `root` again is a first-repetition failure for the
/// attacker. The returned distances are ranks in the *transformed*
/// graph; `dist[root]` itself is meaningless (the root's own children
/// are discarded) and callers classify the root's children from their
/// transformed distances.
///
/// Precondition: `root < graph.kinds.len()`.
pub fn solve_graph_root_visited(graph: &Graph, root: usize) -> Vec<Option<u32>> {
    let mut kinds = graph.kinds.clone();
    let mut children = graph.children.clone();
    let mut mate_leaf = graph.mate_leaf.clone();
    kinds[root] = NodeKind::And;
    children[root] = Vec::new();
    mate_leaf[root] = false;
    solve_slices(&kinds, &children, &mate_leaf, &[])
}

/// Oracle verdict for a shogi position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OracleVerdict {
    /// Forced mate in exactly this many plies.
    Mate(u32),
    /// The defender avoids mate forever (escape or repetition).
    NoMate,
    /// The reachable graph exceeded the node cap.
    Unknown,
}

#[derive(Clone, PartialEq, Eq)]
struct ExactKey {
    hash: u64,
    squares: [Option<Piece>; 81],
    hand_black: [u8; 7],
    hand_white: [u8; 7],
    turn: Color,
}

impl ExactKey {
    fn from_board(b: &Board) -> Self {
        Self {
            // Containment (Codex Rust audit follow-up, REQ-002): the
            // key's hash is recomputed from the position itself, never
            // copied from `b.hash`. `Board`'s stored hash fields are
            // publicly writable, so a caller-supplied board can carry
            // a stored hash that disagrees with its own squares /
            // hands / turn; trusting it let a one-bit flip of the
            // stored hash on a contract-B `visited_root` board change
            // the verdict from NoMate to Mate(0). For every honestly
            // maintained board `compute_hash() == b.hash` (asserted
            // by the board tests), so this changes no verdict — it
            // only makes the key a pure function of the position.
            hash: b.compute_hash(),
            squares: b.squares,
            hand_black: b.hand_black,
            hand_white: b.hand_white,
            turn: b.turn,
        }
    }
}

impl Hash for ExactKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash.hash(state);
    }
}

struct GraphBuilder {
    attacker: Color,
    index: HashMap<ExactKey, usize>,
    boards: Vec<Board>,
    kinds: Vec<NodeKind>,
    children: Vec<Vec<usize>>,
    mate_leaf: Vec<bool>,
    depth: Vec<u32>,
    is_frontier: Vec<bool>,
    cached_moves: Vec<Option<Vec<Move>>>,
    /// Contract B only: the pre-visited root's exact key. A node whose
    /// key matches is registered as a non-mating absorbing state and
    /// never expanded. `None` under contract A (positional) evaluation.
    visited_root: Option<ExactKey>,
    is_absorbing: Vec<bool>,
}

impl GraphBuilder {
    fn push(&mut self, b: &Board, depth: u32) -> (usize, bool) {
        let key = ExactKey::from_board(b);
        if let Some(&i) = self.index.get(&key) {
            return (i, false);
        }
        let absorbing = self.visited_root.as_ref() == Some(&key);
        let i = self.boards.len();
        self.index.insert(key, i);
        self.boards.push(b.clone());
        self.kinds.push(if b.turn == self.attacker {
            NodeKind::Or
        } else {
            NodeKind::And
        });
        self.children.push(Vec::new());
        self.mate_leaf.push(false);
        self.depth.push(depth);
        self.is_frontier.push(true);
        self.cached_moves.push(None);
        self.is_absorbing.push(absorbing);
        (i, true)
    }
}

fn gen_oracle_moves(b: &Board, attacker: Color) -> Vec<Move> {
    if b.turn == attacker {
        checking_moves(b)
    } else if in_check(b, b.turn) {
        let (mut real, inters) = evasion_moves(b);
        real.extend(inters);
        real
    } else {
        legal_moves(b)
    }
}

/// Enumerate the tsume graph of `board` incrementally (attacker = side
/// to move) and solve it exactly via `O(V + E)` backward propagation.
pub fn oracle_solve(board: &Board, cap: usize) -> (OracleVerdict, usize) {
    oracle_solve_as(board, board.turn, cap)
}

/// Like [`oracle_solve`], but with an explicit `attacker`, so a
/// defender-to-move root can be solved from the attacker's perspective.
/// The root becomes an AND node (defender to move); `Mate(k)` still means
/// "the attacker forces mate in `k` plies", `NoMate` means the defender
/// avoids mate.
///
/// This is contract A (positional): every position is evaluated as a
/// fresh root with empty history, under the positional least fixed
/// point in which a cycle is a defender escape.
pub fn oracle_solve_as(board: &Board, attacker: Color, cap: usize) -> (OracleVerdict, usize) {
    oracle_solve_impl(board, attacker, cap, None)
}

/// Contract B (root-visited) evaluation: like [`oracle_solve_as`], but
/// `board` is evaluated in the first-repetition-failure game whose
/// pre-visited set is `{visited_root}` — the original root, already
/// visited before the first move was played.
///
/// Implementation model (equivalent to the history game): while
/// enumerating the reachable graph of `board`, any node whose exact
/// state (squares + hands + side to move) equals `visited_root` is
/// registered as a non-mating absorbing state and never expanded, and
/// the positional least fixed point is taken over the transformed
/// graph. Repetitions of any *other* state are, as under contract A,
/// defender escapes by the positional semantics.
///
/// `cap` has the same meaning and accounting unit as in
/// [`oracle_solve_as`] (reachable-graph node cap; the second return
/// value is the number of nodes consumed), and exceeding it yields
/// [`OracleVerdict::Unknown`] — never `NoMate`. A `Mate(d)` distance
/// is the rank in the transformed graph, a different quantity from
/// the contract-A distance of the same position; the two must not be
/// conflated.
///
/// The value is computed independently of contract A: no contract-A
/// result is used to shortcut this evaluation.
pub fn oracle_solve_as_root_visited(
    board: &Board,
    attacker: Color,
    visited_root: &Board,
    cap: usize,
) -> (OracleVerdict, usize) {
    oracle_solve_impl(board, attacker, cap, Some(visited_root))
}

fn oracle_solve_impl(
    board: &Board,
    attacker: Color,
    cap: usize,
    visited_root: Option<&Board>,
) -> (OracleVerdict, usize) {
    let mut gb = GraphBuilder {
        attacker,
        index: HashMap::new(),
        boards: Vec::new(),
        kinds: Vec::new(),
        children: Vec::new(),
        mate_leaf: Vec::new(),
        depth: Vec::new(),
        is_frontier: Vec::new(),
        cached_moves: Vec::new(),
        visited_root: visited_root.map(ExactKey::from_board),
        is_absorbing: Vec::new(),
    };
    gb.push(board, 0);
    if gb.boards.len() > cap {
        return (OracleVerdict::Unknown, cap);
    }

    let mut frontier: VecDeque<usize> = VecDeque::new();
    frontier.push_back(0);
    let mut max_depth = 1u32;

    loop {
        let mut next_frontier: VecDeque<usize> = VecDeque::new();
        while let Some(u) = frontier.pop_front() {
            if gb.boards.len() > cap {
                return (OracleVerdict::Unknown, cap);
            }
            if gb.is_absorbing[u] {
                // Contract B: reaching the pre-visited root again is a
                // first-repetition failure, i.e. a non-mating terminal.
                // The node is never expanded; expanding it would
                // evaluate the position under contract A instead.
                gb.is_frontier[u] = false;
                continue;
            }
            let d = gb.depth[u];
            let is_defender = gb.boards[u].turn != gb.attacker;
            let moves = gb.cached_moves[u]
                .take()
                .unwrap_or_else(|| gen_oracle_moves(&gb.boards[u], gb.attacker));
            if is_defender && moves.is_empty() {
                // Defender to move with no legal move: mated when in check,
                // dead-end otherwise -- either way terminal with no children.
                gb.mate_leaf[u] = in_check(&gb.boards[u], gb.boards[u].turn);
                gb.is_frontier[u] = false;
                continue;
            }
            if d >= max_depth {
                gb.cached_moves[u] = Some(moves);
                gb.is_frontier[u] = true;
                next_frontier.push_back(u);
                continue;
            }
            gb.is_frontier[u] = false;
            let mut cs = Vec::with_capacity(moves.len());
            for mv in moves {
                let next = gb.boards[u].apply(mv);
                let (c, inserted) = gb.push(&next, d + 1);
                cs.push(c);
                if inserted {
                    if gb.boards.len() > cap {
                        return (OracleVerdict::Unknown, cap);
                    }
                    frontier.push_back(c);
                }
            }
            gb.children[u] = cs;
        }

        let closed = next_frontier.is_empty();
        let n = gb.kinds.len();
        let dist = solve_slices(&gb.kinds, &gb.children, &gb.mate_leaf, &gb.is_frontier);
        if let Some(d) = dist[0] {
            if closed || d <= max_depth {
                return (OracleVerdict::Mate(d), n);
            }
        }
        if closed {
            return (OracleVerdict::NoMate, n);
        }
        frontier = next_frontier;
        max_depth += 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;

    fn key_hash(k: &ExactKey) -> u64 {
        let mut h = DefaultHasher::new();
        k.hash(&mut h);
        h.finish()
    }

    /// Containment pin (Codex Rust audit follow-up, REQ-002): the
    /// exact key must be a pure function of the position. Two boards
    /// that differ only in the publicly writable stored hash fields
    /// must key identically; a genuinely different position must not.
    #[test]
    fn exact_key_ignores_stored_hash_fields() {
        let board = Board::from_sfen("9/9/9/9/6ppp/6l1k/6lR1/7KP/9 b - 1").unwrap();
        let mut tampered = board.clone();
        tampered.hash ^= 1;
        tampered.board_hash ^= 1;
        tampered.board_hash2 ^= 1;
        assert!(ExactKey::from_board(&board) == ExactKey::from_board(&tampered));
        assert_eq!(
            key_hash(&ExactKey::from_board(&board)),
            key_hash(&ExactKey::from_board(&tampered))
        );
        let other = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
        assert!(ExactKey::from_board(&board) != ExactKey::from_board(&other));
    }
}
