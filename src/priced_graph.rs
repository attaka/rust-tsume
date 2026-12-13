//! Opt-in, per-candidate strict interposition pricing (Predicate 3: REQ-002
//! baseline-value-preserving pair per `SEMANTICS.md §4.2`).
//!
//! This module neither produces proof certificates nor participates in their
//! validation. Per `SEMANTICS.md §4` and Issue #257, the mathematical definition
//! of REQ-002 covers all interpositions `I(P)` (including moving interpositions
//! `I_move(P)`), and is kept distinct from composition-evaluation conventional
//! futility `U(x)` (`crate::sakui::FutileStatus`). Currently
//! [`candidates`] restricts certified enumeration to drop interpositions
//! (`drop.from.is_none()`) as a certification-scope limitation only, not as a
//! narrowing of the REQ-002 definition.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::movegen::{checking_moves, in_check, legal_moves};
use crate::mudaai::is_interposition;
use crate::piece::Color;
use crate::proof::ExactBoardKey;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// Context of a strict query. Prior positions are an unordered set. The
/// caller supplies the history relevant to the contract (empty for a fresh
/// query). Legality of the historical path itself is not certified here.
pub struct StrictQuery<'a> {
    pub board: &'a Board,
    pub attacker: Color,
    pub prior: &'a [Board],
}

/// One defender drop and the immediately following attacker capture.
/// Labels are validated against the complete strict state for each call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub drop: Move,
    pub capture: Move,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum number of registered complete states per query.
    pub states: NonZeroUsize,
    /// Maximum number of edges traversed from each query root.
    pub plies: u32,
    /// Bound on estimated graph and solver storage, in bytes. Process RSS
    /// also includes allocator overhead and allocations outside this module.
    pub graph_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            states: NonZeroUsize::new(200_000).expect("nonzero"),
            plies: 26,
            graph_bytes: 512 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Classification {
    Included,
    Excluded,
    Unknown,
}

/// `None` represents infinity. Lower and upper are conservative: a frontier
/// is respectively an immediate win and a loss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub lower: Option<u64>,
    pub upper: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    pub bounds: Bounds,
    pub states: usize,
    pub frontier: usize,
    pub state_limit: bool,
    pub memory_limit: bool,
    pub stopped: Option<StopReason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub classification: Classification,
    pub baseline: Observation,
    pub single_discount: Option<Observation>,
    pub after_capture: Option<Observation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidCandidate;

fn canonical_key(board: &Board) -> ExactBoardKey {
    let mut copy = board.clone();
    copy.hash = copy.compute_hash();
    ExactBoardKey::from_board(&copy)
}

fn strict_moves(board: &Board, attacker: Color) -> Vec<Move> {
    if board.turn == attacker {
        checking_moves(board)
    } else {
        legal_moves(board)
    }
}

/// Lists labeled candidate pairs from one complete defender state. Each
/// source must permit a move. A capture leading to a repeated position
/// is still a legal candidate, with a losing after-capture query.
///
/// Note on scope (Issue #257 / `SEMANTICS.md §4`): `SEMANTICS.md §4` defines
/// `I(P)` to include moving interpositions, whereas this function enumerates
/// drop interpositions (`drop.from.is_none()`) as a certification-scope
/// restriction only (it does not narrow the REQ-002 definition).
pub fn candidates(query: &StrictQuery<'_>) -> Vec<Candidate> {
    let prior: HashSet<_> = query.prior.iter().map(canonical_key).collect();
    let parent = canonical_key(query.board);
    if query.board.turn == query.attacker || prior.contains(&parent) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for drop in strict_moves(query.board, query.attacker) {
        if drop.from.is_some() || !is_interposition(query.board, drop) {
            continue;
        }
        let middle = query.board.apply(drop);
        let key = canonical_key(&middle);
        if key == parent || prior.contains(&key) {
            continue;
        }
        for capture in strict_moves(&middle, query.attacker) {
            if capture.from.is_none() || capture.to != drop.to {
                continue;
            }
            out.push(Candidate { drop, capture });
        }
    }
    out
}

#[derive(Clone, Copy)]
enum Mode {
    Unit,
    Single(Candidate),
}

// Per-query namespace: board/visited IDs and distances never escape or get
// used by a different candidate, pricing mode, budget, or history context.
#[derive(Hash, PartialEq, Eq)]
struct Key {
    board: usize,
    prior: Box<[usize]>,
    tagged: bool,
}

#[derive(Clone, Copy)]
struct Edge {
    target: usize,
    label: Move,
    cost: u8,
}

enum Node {
    Frontier,
    Loss,
    Mate,
    Or(Vec<Edge>),
    And(Vec<Edge>),
}

struct Graph {
    nodes: Vec<Node>,
    state_limit: bool,
    memory_limit: bool,
    stopped: Option<StopReason>,
}

fn position_id(positions: &mut HashMap<ExactBoardKey, usize>, board: &Board) -> usize {
    let next = positions.len();
    *positions.entry(canonical_key(board)).or_insert(next)
}

fn build(
    board: &Board,
    attacker: Color,
    initial: &[&Board],
    mode: Mode,
    limits: Limits,
    control: &mut Control<'_>,
) -> Graph {
    let mut graph = Graph {
        nodes: vec![Node::Frontier],
        state_limit: false,
        memory_limit: false,
        stopped: None,
    };
    let mut positions = HashMap::new();
    let mut prior: Vec<_> = initial
        .iter()
        .map(|board| position_id(&mut positions, board))
        .collect();
    prior.sort_unstable();
    prior.dedup();
    let root_id = position_id(&mut positions, board);
    let root = Rc::new(Key {
        board: root_id,
        prior: prior.into_boxed_slice(),
        tagged: false,
    });
    let mut keys = HashMap::from([(Rc::clone(&root), 0)]);
    // FIFO here establishes minimum *ply* at registration. Distances are
    // solved independently by the weighted heap.
    let mut pending = std::collections::VecDeque::from([(0, root, board.clone(), 0)]);
    let mut bytes = 1024usize.saturating_add(initial.len().saturating_mul(256));
    let candidate = match mode {
        Mode::Unit => None,
        Mode::Single(candidate) => Some(candidate),
    };
    while let Some((id, key, current, depth)) = pending.pop_front() {
        if let Err(reason) = control.step() {
            graph.stopped = Some(reason);
            break;
        }
        if let Err(reason) = control.check_memory(bytes) {
            graph.stopped = Some(reason);
            break;
        }
        if bytes > limits.graph_bytes {
            graph.memory_limit = true;
            break;
        }
        let Err(insertion) = key.prior.binary_search(&key.board) else {
            graph.nodes[id] = Node::Loss;
            continue;
        };
        let attack = current.turn == attacker;
        let moves = strict_moves(&current, attacker);
        if moves.is_empty() {
            graph.nodes[id] = if !attack && in_check(&current, current.turn) {
                Node::Mate
            } else {
                Node::Loss
            };
            continue;
        }
        if depth >= limits.plies {
            continue;
        }
        let mut next_prior = key.prior.to_vec();
        next_prior.insert(insertion, key.board);
        let mut edges = Vec::with_capacity(moves.len());
        let mut complete = true;
        for mv in moves {
            let cost = u8::from(!key.tagged || !candidate.is_some_and(|c| c.capture == mv));
            // Each query's discount is bound to the full original root.
            // Even a later visit to the same board is not that source edge.
            let tagged = id == 0 && candidate.is_some_and(|c| c.drop == mv);
            let state_bytes =
                1024usize.saturating_add(next_prior.len().saturating_mul(2 * size_of::<usize>()));
            let edge_bytes = 96;
            let next_bytes = bytes.saturating_add(state_bytes.saturating_add(edge_bytes));
            if let Err(reason) = control.check_memory(next_bytes) {
                graph.stopped = Some(reason);
                complete = false;
                break;
            }
            if next_bytes > limits.graph_bytes {
                graph.memory_limit = true;
                complete = false;
                break;
            }
            let child = current.apply(mv);
            let next = Key {
                board: position_id(&mut positions, &child),
                prior: next_prior.clone().into_boxed_slice(),
                tagged,
            };
            let target = if let Some(&target) = keys.get(&next) {
                target
            } else {
                if graph.nodes.len() >= limits.states.get() {
                    graph.state_limit = true;
                    complete = false;
                    break;
                }
                let target = graph.nodes.len();
                let next = Rc::new(next);
                keys.insert(Rc::clone(&next), target);
                pending.push_back((target, next, child, depth + 1));
                graph.nodes.push(Node::Frontier);
                bytes = bytes.saturating_add(state_bytes);
                target
            };
            bytes = bytes.saturating_add(edge_bytes);
            edges.push(Edge {
                target,
                label: mv,
                cost,
            });
        }
        if complete {
            graph.nodes[id] = if attack {
                Node::Or(edges)
            } else {
                Node::And(edges)
            };
        }
        // A partially listed OR or AND stays a frontier. Its child records,
        // if any, cannot contribute to a proof through that vertex.
    }
    graph
}

fn external_stop(control: &Control<'_>) -> Result<(), StopReason> {
    if control
        .stop_flag()
        .is_some_and(|flag| flag.load(Ordering::Relaxed))
    {
        return Err(StopReason::Cancelled);
    }
    if control
        .deadline()
        .is_some_and(|deadline| Instant::now() >= deadline)
    {
        return Err(StopReason::Deadline);
    }
    Ok(())
}

impl Graph {
    fn solve(
        &self,
        optimistic: bool,
        control: &Control<'_>,
    ) -> Result<Vec<Option<u64>>, StopReason> {
        external_stop(control)?;
        let n = self.nodes.len();
        let mut reverse = vec![Vec::new(); n];
        let mut left = vec![0; n];
        let mut max = vec![0; n];
        let mut minimum = vec![None; n];
        let mut settled = vec![false; n];
        let mut heap = BinaryHeap::new();
        for (parent, node) in self.nodes.iter().enumerate() {
            if parent % 1024 == 0 {
                external_stop(control)?;
            }
            match node {
                Node::Mate | Node::Frontier if optimistic || matches!(node, Node::Mate) => {
                    minimum[parent] = Some(0);
                    heap.push(Reverse((0, parent)));
                }
                Node::Or(edges) | Node::And(edges) => {
                    left[parent] = edges.len();
                    for edge in edges {
                        // Distinct labeled edges may have the same target.
                        debug_assert!(edge.cost != 0 || edge.label.from.is_some());
                        reverse[edge.target].push((parent, edge.cost));
                    }
                }
                _ => {}
            }
        }
        let mut pops = 0;
        while let Some(Reverse((distance, child))) = heap.pop() {
            if pops % 1024 == 0 {
                external_stop(control)?;
            }
            pops += 1;
            if settled[child] || minimum[child] != Some(distance) {
                continue;
            }
            settled[child] = true;
            for &(parent, cost) in &reverse[child] {
                if settled[parent] {
                    continue;
                }
                // On supported Rust targets n is bounded by the maximum
                // Vec allocation (isize::MAX bytes). Distances add at most
                // one per earlier settled vertex, so u64 cannot overflow.
                let proposed = distance + u64::from(cost);
                let next = match self.nodes[parent] {
                    Node::And(_) => {
                        left[parent] -= 1;
                        max[parent] = max[parent].max(proposed);
                        (left[parent] == 0).then_some(max[parent])
                    }
                    _ => Some(proposed),
                };
                if let Some(value) = next {
                    if minimum[parent].is_none_or(|old| value < old) {
                        minimum[parent] = Some(value);
                        heap.push(Reverse((value, parent)));
                    }
                }
            }
        }
        Ok(minimum)
    }

    fn observe(&self, control: &Control<'_>) -> Observation {
        let (bounds, stop) = match self.solve(true, control).and_then(|lower| {
            self.solve(false, control).map(|upper| Bounds {
                lower: lower[0],
                upper: upper[0],
            })
        }) {
            Ok(bounds) => (bounds, self.stopped),
            Err(reason) => (
                Bounds {
                    lower: Some(0),
                    upper: None,
                },
                Some(reason),
            ),
        };
        Observation {
            bounds,
            states: self.nodes.len(),
            frontier: self
                .nodes
                .iter()
                .filter(|n| matches!(n, Node::Frontier))
                .count(),
            state_limit: self.state_limit,
            memory_limit: self.memory_limit,
            stopped: stop,
        }
    }
}

// Typed internal evidence; callers cannot pass a computed price into a
// classification, and this engine offers no simultaneous pricing mode.
struct Baseline(Observation);
struct SingleDiscount(Observation);
struct AfterCapture(Observation);

fn classify(
    Baseline(baseline): Baseline,
    SingleDiscount(discount): SingleDiscount,
    AfterCapture(after): AfterCapture,
) -> Classification {
    let Some(k) = baseline.bounds.lower else {
        return Classification::Excluded;
    };
    if baseline.bounds.upper != Some(k) {
        return Classification::Unknown;
    }
    let priced = discount.bounds;
    let q = after.bounds;
    if priced.upper.is_some_and(|upper| upper < k) || q.lower.is_none() {
        return Classification::Excluded;
    }
    // A discount cannot increase the baseline. A lower bound of at
    // least k proves equality even if the frontier upper bound is open.
    if priced.lower.is_some_and(|lower| lower >= k) && q.upper.is_some() {
        Classification::Included
    } else {
        Classification::Unknown
    }
}

/// Evaluates exactly one candidate, with independently scoped queries.
/// No partial or aborted query is interpreted as affirmative evidence of
/// loss. Each call owns its graphs, with only the observations retained.
pub fn evaluate(
    query: &StrictQuery<'_>,
    candidate: Candidate,
    limits: Limits,
    control: &mut Control<'_>,
) -> Result<Evaluation, InvalidCandidate> {
    if !candidates(query).contains(&candidate) {
        return Err(InvalidCandidate);
    }
    let prior: Vec<_> = query.prior.iter().collect();
    let baseline = build(
        query.board,
        query.attacker,
        &prior,
        Mode::Unit,
        limits,
        control,
    )
    .observe(control);
    if baseline.bounds.lower != baseline.bounds.upper || baseline.bounds.lower.is_none() {
        return Ok(Evaluation {
            classification: if baseline.bounds.lower.is_none() {
                Classification::Excluded
            } else {
                Classification::Unknown
            },
            baseline,
            single_discount: None,
            after_capture: None,
        });
    }
    let single = build(
        query.board,
        query.attacker,
        &prior,
        Mode::Single(candidate),
        limits,
        control,
    )
    .observe(control);
    let middle = query.board.apply(candidate.drop);
    let after = middle.apply(candidate.capture);
    let mut continuation = prior;
    continuation.extend([query.board, &middle]);
    let after_capture = build(
        &after,
        query.attacker,
        &continuation,
        Mode::Unit,
        limits,
        control,
    )
    .observe(control);
    Ok(Evaluation {
        classification: classify(
            Baseline(baseline),
            SingleDiscount(single),
            AfterCapture(after_capture),
        ),
        baseline,
        single_discount: Some(single),
        after_capture: Some(after_capture),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(usi: &str) -> Move {
        Move::from_usi(usi).unwrap()
    }

    fn edge(target: usize, cost: u8) -> Edge {
        Edge {
            target,
            label: mv("5e5f"),
            cost,
        }
    }

    // Synchronous strategy-height recurrence, independent of heap ordering,
    // reverse adjacency, and per-edge notification counts.
    fn reference(nodes: &[Node], optimistic: bool) -> Vec<Option<u64>> {
        let leaves = || {
            nodes
                .iter()
                .map(|node| match node {
                    Node::Mate => Some(0),
                    Node::Frontier if optimistic => Some(0),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut values = leaves();
        for _ in 0..nodes.len() {
            let mut next = leaves();
            for (id, node) in nodes.iter().enumerate() {
                let cost = |edge: &Edge| values[edge.target].map(|v| v + u64::from(edge.cost));
                match node {
                    Node::Or(edges) => next[id] = edges.iter().filter_map(cost).min(),
                    Node::And(edges) => {
                        next[id] = edges
                            .iter()
                            .map(cost)
                            .collect::<Option<Vec<_>>>()
                            .and_then(|costs| costs.into_iter().max());
                    }
                    _ => {}
                }
            }
            if values == next {
                break;
            }
            values = next;
        }
        values
    }

    #[test]
    fn heap_matches_strategy_height_recurrence() {
        let control = Control::unlimited();
        let graph = Graph {
            nodes: vec![
                Node::Or(vec![edge(1, 0), edge(2, 1)]),
                Node::And(vec![edge(2, 1), edge(2, 0), edge(3, 0)]),
                Node::Mate,
                Node::Or(vec![edge(4, 0), edge(5, 0)]),
                Node::Or(vec![edge(3, 0), edge(2, 1)]),
                Node::Frontier,
                Node::Or(vec![edge(6, 0)]),
                Node::And(vec![edge(7, 0), edge(2, 0)]),
            ],
            state_limit: false,
            memory_limit: false,
            stopped: None,
        };
        for optimistic in [false, true] {
            let actual = graph.solve(optimistic, &control).unwrap();
            assert_eq!(actual, reference(&graph.nodes, optimistic));
            assert_eq!(&actual[6..], &[None, None]);
        }
        // Node 0 is first queued at 1 by the mate, then at 0 through
        // node 1. Parallel notifications also reach the same AND.
        let graph = Graph {
            nodes: vec![
                Node::Or(vec![edge(2, 1), edge(1, 0)]),
                Node::And(vec![edge(2, 0), edge(2, 0)]),
                Node::Mate,
            ],
            ..graph
        };
        let actual = graph.solve(false, &control).unwrap();
        assert_eq!(actual, reference(&graph.nodes, false));
        assert_eq!(actual, vec![Some(0); 3]);
    }

    #[test]
    fn candidate_labels_match_board_replay_and_after_capture_checks_history() {
        let (board, prior, candidate) = fixture("03", 30);
        let query = StrictQuery {
            board: &board,
            attacker: board.turn.opp(),
            prior: &prior,
        };
        let expected: Vec<_> = legal_moves(&board)
            .into_iter()
            .filter(|drop| drop.from.is_none())
            .flat_map(|drop| {
                let middle = board.apply(drop);
                checking_moves(&middle)
                    .into_iter()
                    .filter(move |capture| capture.from.is_some() && capture.to == drop.to)
                    .map(move |capture| Candidate { drop, capture })
            })
            .collect();
        assert_eq!(candidates(&query), expected);
        assert!(expected.contains(&candidate));
        let graph = build(
            &board,
            query.attacker,
            &prior.iter().collect::<Vec<_>>(),
            Mode::Single(candidate),
            Limits {
                plies: 3,
                ..Limits::default()
            },
            &mut Control::unlimited(),
        );
        let Node::And(replies) = &graph.nodes[0] else {
            panic!("expected complete defender replies");
        };
        assert_eq!(
            replies.iter().map(|edge| edge.label).collect::<Vec<_>>(),
            legal_moves(&board)
        );
        for reply in replies {
            assert_eq!(reply.cost, 1);
            if let Node::Or(attacks) = &graph.nodes[reply.target] {
                assert_eq!(
                    attacks.iter().map(|edge| edge.label).collect::<Vec<_>>(),
                    checking_moves(&board.apply(reply.label))
                );
                for attack in attacks {
                    assert_eq!(
                        attack.cost,
                        u8::from(
                            reply.label != candidate.drop || attack.label != candidate.capture
                        )
                    );
                    if let Node::And(responses) = &graph.nodes[attack.target] {
                        assert!(responses.iter().all(|response| response.cost == 1));
                    }
                }
            }
        }
        let after = board.apply(candidate.drop).apply(candidate.capture);
        let repeated = [after];
        let query = StrictQuery {
            prior: &repeated,
            ..query
        };
        assert!(candidates(&query).contains(&candidate));
        let graph = build(
            &repeated[0],
            query.attacker,
            &[&repeated[0]],
            Mode::Unit,
            Limits::default(),
            &mut Control::unlimited(),
        );
        assert!(matches!(graph.nodes[0], Node::Loss));
        let repeated_middle = [board.apply(candidate.drop)];
        let query = StrictQuery {
            prior: &repeated_middle,
            ..query
        };
        assert!(!candidates(&query).contains(&candidate));
    }

    #[test]
    fn cutoff_distinguishes_unknown_and_completed_candidates() {
        let (board, prior, candidate) = fixture("03", 30);
        let query = StrictQuery {
            board: &board,
            attacker: board.turn.opp(),
            prior: &prior,
        };
        let shortcut = Limits {
            states: NonZeroUsize::MIN,
            ..Limits::default()
        };
        let first = evaluate(&query, candidate, shortcut, &mut Control::unlimited()).unwrap();
        assert_eq!(first.classification, Classification::Unknown);
        assert!(first.baseline.state_limit);
        assert_eq!(first.baseline.frontier, 1);
        let exact_eight = Observation {
            bounds: Bounds {
                lower: Some(8),
                upper: Some(8),
            },
            ..first.baseline
        };
        let finite_after_capture = Observation {
            bounds: Bounds {
                lower: Some(0),
                upper: Some(7),
            },
            ..first.baseline
        };
        assert_eq!(
            classify(
                Baseline(exact_eight),
                SingleDiscount(exact_eight),
                AfterCapture(finite_after_capture)
            ),
            Classification::Included
        );
        assert_eq!(
            classify(
                Baseline(exact_eight),
                SingleDiscount(first.baseline),
                AfterCapture(finite_after_capture)
            ),
            Classification::Unknown
        );
        let other = candidates(&query)
            .into_iter()
            .find(|other| *other != candidate)
            .unwrap();
        let _other_observation =
            evaluate(&query, other, shortcut, &mut Control::unlimited()).unwrap();
        let again = evaluate(&query, candidate, shortcut, &mut Control::unlimited()).unwrap();
        assert_eq!(first, again);
        let dead = std::sync::atomic::AtomicBool::new(true);
        let stopped = evaluate(
            &query,
            candidate,
            Limits::default(),
            &mut Control::new(Some(&dead), None, None),
        )
        .unwrap();
        assert_eq!(stopped.classification, Classification::Unknown);
        assert_eq!(stopped.baseline.stopped, Some(StopReason::Cancelled));
        let memory = evaluate(
            &query,
            candidate,
            Limits {
                graph_bytes: 0,
                ..Limits::default()
            },
            &mut Control::unlimited(),
        )
        .unwrap();
        assert_eq!(memory.classification, Classification::Unknown);
        assert!(memory.baseline.memory_limit);
    }

    #[test]
    fn alternating_queries_keep_candidate_history_and_budget_separate() {
        let (board, prior, candidate) = fixture("03", 30);
        let (_, _, other) = fixture("03", 32);
        let mut repeated = prior.clone();
        repeated.push(board.apply(candidate.drop));
        let original = StrictQuery {
            board: &board,
            attacker: board.turn.opp(),
            prior: &prior,
        };
        let with_revisit = StrictQuery {
            prior: &repeated,
            ..original
        };
        let short = Limits {
            plies: 2,
            ..Limits::default()
        };
        let tiny = Limits {
            states: NonZeroUsize::MIN,
            ..short
        };
        let expected = evaluate(&original, candidate, short, &mut Control::unlimited()).unwrap();
        let mut control = Control::unlimited();
        assert_eq!(
            evaluate(&with_revisit, candidate, short, &mut control),
            Err(InvalidCandidate)
        );
        assert!(
            evaluate(&original, other, tiny, &mut control)
                .unwrap()
                .baseline
                .state_limit
        );
        assert_eq!(
            evaluate(&original, candidate, short, &mut control),
            Ok(expected)
        );
    }

    #[test]
    #[ignore = "boundary corpus measurement across 12 candidates"]
    fn boundary_candidate_observations() {
        for (id, indexes, plies) in [
            ("03", [0, 30, 32], 22),
            ("07", [0, 9, 11], 26),
            ("33", [0, 7, 8], 26),
            ("46", [0, 8, 9], 26),
        ] {
            if std::env::var("REQ002_FIXTURE").is_ok_and(|fixture| fixture != id) {
                continue;
            }
            for index in indexes {
                let (board, prior, candidate) = fixture(id, index);
                let query = StrictQuery {
                    board: &board,
                    attacker: board.turn.opp(),
                    prior: &prior,
                };
                let start = Instant::now();
                let actual = evaluate(
                    &query,
                    candidate,
                    Limits {
                        plies,
                        ..Limits::default()
                    },
                    &mut Control::unlimited(),
                )
                .unwrap();
                eprintln!(
                    "{id}/{index} {:.3}s {actual:?}",
                    start.elapsed().as_secs_f64()
                );
                let prior: Vec<_> = query.prior.iter().collect();
                let graph = build(
                    query.board,
                    query.attacker,
                    &prior,
                    Mode::Unit,
                    Limits {
                        plies,
                        ..Limits::default()
                    },
                    &mut Control::unlimited(),
                );
                assert_eq!(
                    actual.baseline.bounds.lower,
                    reference(&graph.nodes, true)[0]
                );
                assert_eq!(
                    actual.baseline.bounds.upper,
                    reference(&graph.nodes, false)[0]
                );
                if actual.baseline.bounds.lower != actual.baseline.bounds.upper {
                    assert_eq!(actual.classification, Classification::Unknown);
                    assert!(actual.single_discount.is_none());
                } else if actual.baseline.bounds.lower.is_none() {
                    assert_eq!(actual.classification, Classification::Excluded);
                    assert!(actual.single_discount.is_none());
                }
            }
        }
    }

    fn fixture(id: &str, index: usize) -> (Board, Vec<Board>, Candidate) {
        let sfen = match id {
            "03" => "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            "07" => "8k/9/9/9/9/9/9/9/4R1L2 b G 1",
            "33" => "4k4/9/9/9/4R4/4g4/4g4/9/9 b - 1",
            "46" => "9/9/9/9/4k4/9/9/9/4R4 b p 1",
            _ => unreachable!(),
        };
        let (path, drop, capture) = match (id, index) {
            ("03", 0) => ("7e7a+", "G*7e", "7f7e"),
            ("03", 30) => ("7e7b+", "G*7e", "7f7e"),
            ("03", 32) => ("7e7b+", "G*8f", "9g8f"),
            ("07", 0) => ("G*1b,1a1b,5i5b", "G*2b", "5b2b"),
            ("07", 9) => ("G*2a,1a2a,5i5a", "G*3a", "3i3a+"),
            ("07", 11) => ("G*2a,1a2a,5i5a", "G*3a", "5a3a+"),
            ("33", 0) => ("5e5f,5a4a,G*3a,4a3a,5f3f", "G*3b", "3f3b"),
            ("33", 7) => ("5e5f,5a4a,G*3a,4a3a,5f5a", "G*4a", "5a4a+"),
            ("33", 8) => ("5e5f,5a4a,G*3a,4a3a,5f5a+", "G*4a", "5a4a"),
            ("46", 0) => ("5i5g", "P*5f", "5g5f"),
            ("46", 8) => ("5i5g,5e6d,5g6g", "P*6e", "6g6e"),
            ("46", 9) => ("5i5g,5e6d,5g6g", "P*6f", "6g6f"),
            _ => unreachable!(),
        };
        let mut board = Board::from_sfen(sfen).unwrap();
        let mut prior = Vec::new();
        for label in path.split(',') {
            assert!(legal_moves(&board).contains(&mv(label)));
            let next = board.apply(mv(label));
            prior.push(board);
            board = next;
        }
        (
            board,
            prior,
            Candidate {
                drop: mv(drop),
                capture: mv(capture),
            },
        )
    }
}
