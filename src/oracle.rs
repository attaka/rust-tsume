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
            hash: b.hash,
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
}

impl GraphBuilder {
    fn push(&mut self, b: &Board, depth: u32) -> (usize, bool) {
        let key = ExactKey::from_board(b);
        if let Some(&i) = self.index.get(&key) {
            return (i, false);
        }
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
pub fn oracle_solve_as(board: &Board, attacker: Color, cap: usize) -> (OracleVerdict, usize) {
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
