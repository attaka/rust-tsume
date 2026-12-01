//! Least-fixed-point oracle (Phase 0-B, 2026-12-01).
//!
//! An independent reference solver used to validate the df-pn
//! search. It knows nothing about proof numbers, thresholds or
//! graph sharing: it enumerates the game graph of a position and
//! computes the set W of positions from which the attacker forces
//! mate, by the least fixed point
//!
//! ```text
//! W_0     = { defender-to-move positions that are mated }
//! W_{n+1} = W_n ∪ Pre_OR(W_n) ∪ Pre_AND(W_n)
//! ```
//!
//! where an OR (attacker) node joins when at least one legal child
//! is in W, and an AND (defender) node joins when every legal child
//! is in W. A position that never joins W is one from which the
//! defender avoids mate forever -- by escaping, or by cycling.
//! That is exactly the engine's repetition model (a repeated
//! position counts as an attacker failure), stated without any
//! path: on a finite closed graph, "avoids mate forever" and
//! "every attacking line eventually repeats or escapes" coincide.
//!
//! The iteration index at which a node joins W is its exact mate
//! distance in plies.
//!
//! Two layers:
//! * [`solve_graph`] works on an abstract AND/OR graph, so the
//!   fixed-point machinery itself is testable on hand-built graphs
//!   (cycles, confluence, escapes) with no shogi rules involved.
//! * [`oracle_solve`] enumerates a shogi position's graph (using
//!   only the move-generation rules) and applies the same solver.
//!   Sharing only the rules -- not the search -- is what separates
//!   "is the search correct" from "are the rules correct".
//!
//! The oracle is a test instrument, not a production solver: it
//! enumerates the whole reachable graph and gives up (`Unknown`)
//! past a node cap.

use crate::board::Board;
use crate::movegen::{checking_moves, in_check, legal_moves};
use std::collections::HashMap;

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

/// Least fixed point of the mate set W. Returns, per node, the
/// exact mate distance in plies for nodes in W, or `None` for
/// nodes from which the defender avoids mate forever.
pub fn solve_graph(graph: &Graph) -> Vec<Option<u32>> {
    let n = graph.kinds.len();
    let mut dist: Vec<Option<u32>> = vec![None; n];
    for i in 0..n {
        if graph.mate_leaf[i] {
            dist[i] = Some(0);
        }
    }
    // Relaxation to the least fixed point. A node's candidate is
    // recomputed on every sweep and *replaces* the stored distance
    // whenever it is smaller: a long path may be discovered before
    // a short one (the outcome must not depend on node order), and
    // only allowing decreases makes the stored values converge to
    // the true shortest distances. Distances are positive integers
    // that only ever decrease or appear, and the graph is finite,
    // so this terminates. (Test-scale graphs; no efficiency
    // claims.)
    loop {
        let mut changed = false;
        for i in 0..n {
            if graph.mate_leaf[i] {
                continue; // seeded at 0; final by definition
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

/// Enumerate the tsume graph of `board` (attacker = side to move)
/// and solve it exactly. Returns the verdict and the number of
/// enumerated positions (or the cap, when `Unknown`).
struct GraphBuilder {
    attacker: crate::piece::Color,
    index: HashMap<String, usize>,
    boards: Vec<Board>,
    kinds: Vec<NodeKind>,
    children: Vec<Vec<usize>>,
    mate_leaf: Vec<bool>,
    depth: Vec<u32>,
}

impl GraphBuilder {
    fn push(&mut self, b: &Board, depth: u32) -> usize {
        let key = b.to_sfen();
        if let Some(&i) = self.index.get(&key) {
            return i;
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
        i
    }
}

/// Enumerate the graph out to `max_depth` plies. Returns the graph
/// and whether it closed (no frontier node was left unexpanded).
fn enumerate(board: &Board, max_depth: u32, cap: usize) -> Option<(Graph, bool)> {
    let mut gb = GraphBuilder {
        attacker: board.turn,
        index: HashMap::new(),
        boards: Vec::new(),
        kinds: Vec::new(),
        children: Vec::new(),
        mate_leaf: Vec::new(),
        depth: Vec::new(),
    };
    gb.push(board, 0);
    let mut closed = true;
    let mut head = 0;
    while head < gb.boards.len() {
        if gb.boards.len() > cap {
            return None;
        }
        let b = gb.boards[head].clone();
        let d = gb.depth[head];
        let moves = if b.turn == gb.attacker {
            checking_moves(&b)
        } else {
            legal_moves(&b)
        };
        if b.turn != gb.attacker && moves.is_empty() {
            // Defender to move with no legal move: mated when in
            // check (the only way an AND node arises), a dead end
            // otherwise -- either way it has no children.
            gb.mate_leaf[head] = in_check(&b, b.turn);
            head += 1;
            continue;
        }
        if d >= max_depth {
            closed = false;
            head += 1;
            continue;
        }
        let mut cs = Vec::with_capacity(moves.len());
        for mv in moves {
            let next = b.apply(mv);
            cs.push(gb.push(&next, d + 1));
        }
        gb.children[head] = cs;
        head += 1;
    }
    Some((
        Graph {
            kinds: gb.kinds,
            children: gb.children,
            mate_leaf: gb.mate_leaf,
        },
        closed,
    ))
}

pub fn oracle_solve(board: &Board, cap: usize) -> (OracleVerdict, usize) {
    // Depth-bounded fixed point, deepening by 2 plies (a mate
    // distance from an attacker root is always odd). A mate found
    // at any bound is exact: a shorter one would have closed at a
    // smaller bound. If the graph closes before the bound, the
    // verdict -- mate or no-mate -- is exact for the full game.
    // Only the node cap makes the oracle give up.
    let mut max_depth = 1u32;
    loop {
        let Some((graph, closed)) = enumerate(board, max_depth, cap) else {
            return (OracleVerdict::Unknown, cap);
        };
        let n = graph.kinds.len();
        let dist = solve_graph(&graph);
        if let Some(d) = dist[0] {
            return (OracleVerdict::Mate(d), n);
        }
        if closed {
            return (OracleVerdict::NoMate, n);
        }
        max_depth += 2;
    }
}
