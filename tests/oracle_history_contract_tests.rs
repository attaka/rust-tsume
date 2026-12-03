//! Regression tests pinning the separation of contract A and contract B
//! for the first-move-fixed query (PR #108, P1; decided 2026-12-03).
//!
//! The two contracts are *different mathematical queries*; neither may be
//! substituted for the other.
//!
//! * **Contract A (positional query)** — the production behaviour of
//!   [`rust_tsume::full_domain::first_move_uniqueness_fresh_root`]: each
//!   child of the root is evaluated as a fresh root (empty history) in
//!   the positional reachability game, whose value is the least fixed
//!   point `W` over position keys. On the abstract graph this is exactly
//!   [`rust_tsume::oracle::solve_graph`].
//! * **Contract B (history query)** — the first move is fixed *before*
//!   play, with the original root already visited: the
//!   first-repetition-failure game with pre-visited set `{root}`. Per the
//!   audit (`docs/research/codex/oracle-history-audit.md`) this is
//!   modelled by replacing the original root with a non-mating absorbing
//!   state and solving the transformed graph positionally.
//!
//! Contract B is implemented in production code at two levels, and this
//! file exercises the graph level: [`rust_tsume::oracle::solve_graph_root_visited`]
//! performs the absorbing-state transformation itself, so the B
//! expectations below are reproduced by production code (they were
//! originally fixed by PR #125 with a test-local reference model; that
//! reference has been replaced by the production query, with the
//! expected values unchanged). The board-level production query
//! (`oracle_solve_as_root_visited` /
//! `first_move_uniqueness_root_visited`), which applies the same
//! transformation during shogi-graph enumeration, is covered by
//! `tests/contract_b_tests.rs`.
//!
//! Both counterexamples below are abstract AND/OR graphs. At the graph
//! level the A/B values are determined by the fixed-point computation
//! itself (finite, exhaustive). They make **no** claim about legal shogi
//! positions: whether A and B ever differ on a real shogi position is an
//! open question, tracked by a separate research issue.
//!
//! Under complete (exhaustive) evaluation the classification of the
//! root's first moves mirrors `first_move_uniqueness_fresh_root`:
//! 0 mating children ⇒ `NoMate`, exactly 1 ⇒ `Unique`, ≥ 2 ⇒ `Multiple`.
//! `Unknown` cannot arise here because the abstract evaluation has no
//! resource cap.

use rust_tsume::full_domain::FirstMoveUniqueness;
use rust_tsume::oracle::{solve_graph, solve_graph_root_visited, Graph, NodeKind};

/// Classify the root's first moves from per-child mate flags, mirroring
/// `first_move_uniqueness_fresh_root` under complete evaluation.
fn classify(mating: &[bool]) -> FirstMoveUniqueness {
    match mating.iter().filter(|&&m| m).count() {
        0 => FirstMoveUniqueness::NoMate,
        1 => FirstMoveUniqueness::Unique,
        _ => FirstMoveUniqueness::Multiple,
    }
}

/// Contract A: evaluate every child of `root` as a fresh root in the
/// graph as-is, using the production least-fixed-point solver.
fn contract_a(graph: &Graph, root: usize) -> (Vec<Option<u32>>, FirstMoveUniqueness) {
    let dist = solve_graph(graph);
    let mating: Vec<bool> = graph.children[root]
        .iter()
        .map(|&c| dist[c].is_some())
        .collect();
    (dist, classify(&mating))
}

/// Contract B: evaluate the root's children in the production
/// root-visited query ([`solve_graph_root_visited`]), which replaces
/// the original root by a non-mating absorbing state and solves the
/// transformed graph positionally. The candidate set is read from the
/// *original* graph, before the transformation discards the root's
/// children.
fn contract_b(graph: &Graph, root: usize) -> (Vec<Option<u32>>, FirstMoveUniqueness) {
    let candidates = graph.children[root].clone();
    let dist = solve_graph_root_visited(graph, root);
    let mating: Vec<bool> = candidates.iter().map(|&c| dist[c].is_some()).collect();
    (dist, classify(&mating))
}

/// The original counterexample from the PR #113 audit.
///
/// ```text
///        r (OR, root)
///       / \
///   m (mate) d (AND)
///              |
///              r        <- d's only child is the root itself
/// ```
///
/// Contract A: from `d` (fresh root), `d→r→m` mates, so both first
/// moves of `r` mate ⇒ `Multiple`.
/// Contract B: with `r` pre-visited, the defender's move `d→r` is a
/// first-repetition failure, so only `r→m` mates ⇒ `Unique`.
#[test]
fn contract_ab_original_counterexample() {
    // Node ids: 0 = r (root, OR), 1 = m (mate terminal), 2 = d (AND).
    let graph = Graph {
        kinds: vec![NodeKind::Or, NodeKind::And, NodeKind::And],
        children: vec![vec![1, 2], vec![], vec![0]],
        mate_leaf: vec![false, true, false],
    };
    let (dist_a, class_a) = contract_a(&graph, 0);
    assert_eq!(dist_a[2], Some(2), "contract A: d mates via d->r->m");
    assert_eq!(class_a, FirstMoveUniqueness::Multiple);

    let (dist_b, class_b) = contract_b(&graph, 0);
    assert_eq!(dist_b[2], None, "contract B: d fails via d->r repetition");
    assert_eq!(class_b, FirstMoveUniqueness::Unique);
}

/// The x-branch counterexample added by the Codex review (2026-12-03).
///
/// ```text
///        r (OR, root)
///       / \
///   m (mate) d (AND)
///           / \
///          r   x (OR)
///              |
///              m
/// ```
///
/// `d` has a winning reply `d→x→m` that never passes through the root,
/// yet the contracts still diverge: under contract B the defender at
/// `d` *chooses* `d→r`, the first-repetition failure. This pins the
/// corrected characterisation (the earlier "all forced lines pass
/// through the root" formulation was too strong): A-child-wins and
/// B-child-loses iff every A-winning strategy from the child contains
/// a defender path that reaches the original root — here every winning
/// strategy from `d` must also cover the AND branch `d→r`.
///
/// Contract A: `d` mates (both replies covered) ⇒ `Multiple`.
/// Contract B: `d` fails (defender selects `d→r`) ⇒ `Unique`.
#[test]
fn contract_ab_x_branch_counterexample() {
    // Node ids: 0 = r (root, OR), 1 = m (mate terminal), 2 = d (AND),
    // 3 = x (OR).
    let graph = Graph {
        kinds: vec![NodeKind::Or, NodeKind::And, NodeKind::And, NodeKind::Or],
        children: vec![vec![1, 2], vec![], vec![0, 3], vec![1]],
        mate_leaf: vec![false, true, false, false],
    };
    let (dist_a, class_a) = contract_a(&graph, 0);
    assert_eq!(dist_a[3], Some(1), "contract A: x mates via x->m");
    assert_eq!(dist_a[2], Some(2), "contract A: d mates (r and x covered)");
    assert_eq!(class_a, FirstMoveUniqueness::Multiple);

    let (dist_b, class_b) = contract_b(&graph, 0);
    assert_eq!(
        dist_b[3],
        Some(1),
        "contract B: x still mates; the root-avoiding reply is unaffected"
    );
    assert_eq!(
        dist_b[2], None,
        "contract B: defender at d selects d->r, a first-repetition failure"
    );
    assert_eq!(class_b, FirstMoveUniqueness::Unique);
}

/// Control: with no path from any child back to the root, the two
/// contracts agree. This guards against the B specification
/// manufacturing differences where the graph has no root return.
#[test]
fn contract_ab_agree_without_root_return() {
    // 0 = r (OR, root), 1 = m (mate terminal), 2 = d (AND),
    // 3 = dead-end AND leaf (defender escape, not a mate leaf).
    let graph = Graph {
        kinds: vec![NodeKind::Or, NodeKind::And, NodeKind::And, NodeKind::And],
        children: vec![vec![1, 2], vec![], vec![3], vec![]],
        mate_leaf: vec![false, true, false, false],
    };
    let (_, class_a) = contract_a(&graph, 0);
    let (_, class_b) = contract_b(&graph, 0);
    assert_eq!(class_a, FirstMoveUniqueness::Unique);
    assert_eq!(class_b, FirstMoveUniqueness::Unique);
}
