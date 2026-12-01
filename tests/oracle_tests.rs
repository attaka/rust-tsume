//! Tests for the least-fixed-point oracle (Phase 0-B): abstract
//! AND/OR graphs first (cycles, confluence, escapes), then shogi
//! positions, then agreement with df-pn in ProofOnly mode.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::oracle::{
    oracle_solve, solve_graph, solve_graph_reference, solve_graph_with_frontier, Graph, NodeKind,
    OracleVerdict,
};

fn graph(kinds: &[NodeKind], children: &[&[usize]], leaves: &[bool]) -> Graph {
    Graph {
        kinds: kinds.to_vec(),
        children: children.iter().map(|c| c.to_vec()).collect(),
        mate_leaf: leaves.to_vec(),
    }
}

#[test]
fn abstract_pure_cycle_is_not_mate() {
    // OR 0 -> AND 1 -> OR 0: nothing is ever forced, W stays empty.
    let g = graph(
        &[NodeKind::Or, NodeKind::And],
        &[&[1], &[0]],
        &[false, false],
    );
    let d = solve_graph(&g);
    assert_eq!(d, vec![None, None]);
}

#[test]
fn abstract_confluence_shares_distances() {
    // AND root 0 with OR children 1, 2, both pointing at the same
    // mated leaf 3: the shared leaf's distance reaches both parents.
    let g = graph(
        &[NodeKind::And, NodeKind::Or, NodeKind::Or, NodeKind::And],
        &[&[1, 2], &[3], &[3], &[]],
        &[false, false, false, true],
    );
    let d = solve_graph(&g);
    assert_eq!(d[3], Some(0));
    assert_eq!(d[1], Some(1));
    assert_eq!(d[2], Some(1));
    assert_eq!(d[0], Some(2));
}

#[test]
fn abstract_cycle_with_escape_stays_open() {
    // AND 0 defends via leaf 1 (mate) or OR 2, which cycles back to
    // 0. The cycle never enters W, so 0 is not mate -- but OR 3,
    // which can choose the direct line 4 -> 1, is mate in 2.
    let g = graph(
        &[
            NodeKind::And,
            NodeKind::And,
            NodeKind::Or,
            NodeKind::Or,
            NodeKind::And,
        ],
        &[&[1, 2], &[], &[0], &[4], &[1]],
        &[false, true, false, false, false],
    );
    let d = solve_graph(&g);
    assert_eq!(d[0], None, "defender escapes into the cycle");
    assert_eq!(d[2], None);
    assert_eq!(d[4], Some(1));
    assert_eq!(d[3], Some(2));
}

/// The review counterexample (2026-12-01): a root reachable by a
/// long path (5 plies) that the sweep order resolves first, and a
/// short path (3 plies) that resolves one level per sweep. The
/// first version of solve_graph froze the first distance it set
/// and reported 5; the relaxation must end at 3, in any node order.
fn long_short_graph() -> (Graph, usize) {
    // 0: AND mate leaf (dist 0)
    // 1: AND -> [0]      (1)   long chain, cascades in one sweep
    // 2: OR  -> [1]      (2)
    // 3: AND -> [2]      (3)
    // 4: OR  -> [3]      (4)
    // 5: OR  -> [6]      (2)   short chain, child index above parent
    // 6: AND -> [0]      (1)
    // 7: OR  -> [4, 5]   root: min(5, 3) = 3
    let g = graph(
        &[
            NodeKind::And,
            NodeKind::And,
            NodeKind::Or,
            NodeKind::And,
            NodeKind::Or,
            NodeKind::Or,
            NodeKind::And,
            NodeKind::Or,
        ],
        &[&[], &[0], &[1], &[2], &[3], &[6], &[0], &[4, 5]],
        &[true, false, false, false, false, false, false, false],
    );
    (g, 7)
}

#[test]
fn abstract_shortest_distance_wins_over_discovery_order() {
    let (g, root) = long_short_graph();
    let d = solve_graph(&g);
    assert_eq!(d[root], Some(3), "short path must replace the long one");
    assert_eq!(d[4], Some(4));
    assert_eq!(d[5], Some(2));
}

#[test]
fn abstract_distances_are_node_order_invariant() {
    let (g, root) = long_short_graph();
    let base = solve_graph(&g);
    let n = g.kinds.len();
    // Deterministic LCG shuffles of the node indices.
    let mut state = 0x9E3779B97F4A7C15u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    for _ in 0..40 {
        let mut perm: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            let j = next() % (i + 1);
            perm.swap(i, j);
        }
        // perm[new_index] = old_index
        let mut inv = vec![0usize; n];
        for (new, &old) in perm.iter().enumerate() {
            inv[old] = new;
        }
        let g2 = Graph {
            kinds: perm.iter().map(|&o| g.kinds[o]).collect(),
            children: perm
                .iter()
                .map(|&o| g.children[o].iter().map(|&c| inv[c]).collect())
                .collect(),
            mate_leaf: perm.iter().map(|&o| g.mate_leaf[o]).collect(),
        };
        let d2 = solve_graph(&g2);
        assert_eq!(
            d2[inv[root]],
            Some(3),
            "root distance changed under permutation {perm:?}"
        );
        let mut sorted1: Vec<Option<u32>> = base.clone();
        let mut sorted2 = d2.clone();
        sorted1.sort();
        sorted2.sort();
        assert_eq!(
            sorted1, sorted2,
            "distance multiset changed under permutation {perm:?}"
        );
    }
}

#[test]
fn oracle_mate_in_one_both_colours() {
    let (v, _) = oracle_solve(
        &Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap(),
        100_000,
    );
    assert_eq!(v, OracleVerdict::Mate(1));
    let (v, _) = oracle_solve(
        &Board::from_sfen("1r7/9/9/9/9/9/p8/9/K8 w g 1").unwrap(),
        100_000,
    );
    assert_eq!(v, OracleVerdict::Mate(1));
}

#[test]
fn oracle_lone_gold_is_no_mate() {
    let (v, _) = oracle_solve(
        &Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap(),
        100_000,
    );
    assert_eq!(v, OracleVerdict::NoMate);
}

#[test]
fn ghi_stopgap_turns_cyclic_disproof_unknown() {
    // Case study for GHI.md: lone rook vs lone king is exactly
    // no-mate (the oracle closes the 6,966-position graph), but
    // df-pn's disproof runs through repetition leaves and shared
    // nodes, so the root ends history-dependent and the Phase 0-B
    // stopgap reports Unknown rather than the (here correct)
    // NoMate. Closing this gap is the full GHI design's job.
    let sfen = "9/9/9/9/4k4/9/9/9/4R4 b - 1";
    let b = Board::from_sfen(sfen).unwrap();
    let (ov, _) = oracle_solve(&b, 200_000);
    assert_eq!(ov, OracleVerdict::NoMate);
    assert!(matches!(dfpn_proof_only(sfen), DfpnResult::Unknown { .. }));
}

fn dfpn_proof_only(sfen: &str) -> DfpnResult {
    let b = Board::from_sfen(sfen).unwrap();
    let mut s = DfpnSolver::new(20_000_000);
    s.set_proof_only(true);
    s.solve(&b)
}

#[test]
fn dfpn_agrees_with_oracle_on_small_positions() {
    // Every position small enough for the oracle to close must get
    // the same verdict from df-pn (ProofOnly). This is the
    // differential test the GHI design is validated against.
    let positions = [
        "8k/9/8P/9/9/9/9/9/7R1 b G 1", // mate in 1
        "1r7/9/9/9/9/9/p8/9/K8 w g 1", // mate in 1, white
        "9/9/9/9/4k4/9/9/9/9 b G 1",   // lone gold: no mate
        "9/9/9/9/4k4/9/9/9/4R4 b - 1", // lone rook: cycles exist
                                       // Wide-branching positions (e.g. rook + bishop vs a roaming
                                       // king) exceed the oracle's enumeration cap even at shallow
                                       // depth; the oracle is a small-graph instrument by design.
    ];
    for sfen in positions {
        let b = Board::from_sfen(sfen).unwrap();
        let (ov, n) = oracle_solve(&b, 200_000);
        assert_ne!(ov, OracleVerdict::Unknown, "oracle capped on {sfen} ({n})");
        let dv = dfpn_proof_only(sfen);
        match ov {
            OracleVerdict::Mate(d) => match dv {
                DfpnResult::Mate { pv, .. } => assert_eq!(
                    pv.len() as u32,
                    d,
                    "mate distance differs on {sfen}: oracle {d}, dfpn {}",
                    pv.len()
                ),
                other => panic!("oracle says mate in {d} on {sfen}, dfpn says {other:?}"),
            },
            OracleVerdict::NoMate => assert!(
                !matches!(dv, DfpnResult::Mate { .. }),
                "oracle says no mate on {sfen}, dfpn says {dv:?}"
            ),
            OracleVerdict::Unknown => unreachable!(),
        }
    }
}

#[test]
fn oracle_v2_matches_reference_on_random_cyclic_confluent_graphs() {
    let mut state = 0x5EED_CAFE_BABE_1234u64;
    let mut next_u64 = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        state
    };

    for trial in 0..500 {
        let n = 5 + (next_u64() % 76) as usize;
        let mut kinds = Vec::with_capacity(n);
        let mut mate_leaf = vec![false; n];
        let mut children = Vec::with_capacity(n);

        for slot in &mut mate_leaf {
            let is_and = (next_u64() & 1) == 0;
            kinds.push(if is_and { NodeKind::And } else { NodeKind::Or });
            if is_and && (next_u64() % 6 == 0) {
                *slot = true;
            }
        }
        // Ensure at least one mate leaf on most trials.
        if !mate_leaf.iter().any(|&m| m) && trial % 5 != 0 {
            kinds[0] = NodeKind::And;
            mate_leaf[0] = true;
        }
        for &is_leaf in &mate_leaf {
            if is_leaf {
                children.push(Vec::new());
                continue;
            }
            let deg = (next_u64() % 5) as usize;
            let mut cs = Vec::with_capacity(deg);
            for _ in 0..deg {
                // Intentionally allow cycles, self-loops, confluence, and duplicate edges.
                cs.push((next_u64() as usize) % n);
            }
            children.push(cs);
        }

        let g = Graph {
            kinds,
            children,
            mate_leaf,
        };
        let got = solve_graph(&g);
        let expected = solve_graph_reference(&g);
        assert_eq!(
            got, expected,
            "oracle v2 mismatch on random graph trial {trial}"
        );
    }
}

#[test]
fn oracle_v2_frontier_handling_and_duplicate_edges_are_sound() {
    // Node 0: OR -> [1, 2]
    // Node 1: AND -> [3, 4] (3 is mate_leaf, 4 is frontier: unproven)
    // Node 2: AND -> [3, 3, 5] (duplicate edges to 3 + dead-end AND node 5)
    // Node 3: AND (mate_leaf = true)
    // Node 4: OR (frontier = true -> must stay None)
    // Node 5: AND (dead-end, mate_leaf = false)
    let g = graph(
        &[
            NodeKind::Or,
            NodeKind::And,
            NodeKind::And,
            NodeKind::And,
            NodeKind::Or,
            NodeKind::And,
        ],
        &[&[1, 2], &[3, 4], &[3, 3, 5], &[], &[], &[]],
        &[false, false, false, true, false, false],
    );
    let frontier = [false, false, false, false, true, false];
    let d_frontier = solve_graph_with_frontier(&g, &frontier);
    assert_eq!(d_frontier[3], Some(0));
    assert_eq!(d_frontier[4], None, "frontier node must stay unproven");
    assert_eq!(
        d_frontier[1], None,
        "AND parent of frontier must stay unproven"
    );
    assert_eq!(
        d_frontier[2], None,
        "AND parent of dead-end must stay unproven"
    );
    assert_eq!(d_frontier[0], None);

    // Self-loop AND [0, 3] and duplicate OR [3, 3]
    let g_loop = graph(
        &[NodeKind::And, NodeKind::Or, NodeKind::And, NodeKind::And],
        &[&[0, 3], &[3, 3], &[0, 3], &[]],
        &[false, false, false, true],
    );
    assert_eq!(solve_graph(&g_loop), solve_graph_reference(&g_loop));
    assert_eq!(solve_graph(&g_loop), vec![None, Some(1), None, Some(0)]);
}

#[test]
fn oracle_v2_scales_linearly_on_large_cyclic_graph() {
    // 20,000-node cyclic + confluent alternating AND/OR graph ending at mate leaf 0.
    // Even nodes are OR with edges to i-1 and a cycle to (i+2)%n; odd nodes are AND -> [i-1].
    let n = 20_000usize;
    let mut kinds = Vec::with_capacity(n);
    let mut children = Vec::with_capacity(n);
    let mut mate_leaf = vec![false; n];
    mate_leaf[0] = true;
    for i in 0..n {
        if i == 0 {
            kinds.push(NodeKind::And);
            children.push(Vec::new());
        } else if i % 2 == 1 {
            kinds.push(NodeKind::And);
            children.push(vec![i - 1]);
        } else {
            kinds.push(NodeKind::Or);
            // Alternate cycle/confluence edge without wrapping directly to 0.
            let back = if i + 2 < n { i + 2 } else { n - 2 };
            children.push(vec![i - 1, back]);
        }
    }
    let g = Graph {
        kinds,
        children,
        mate_leaf,
    };
    let d = solve_graph(&g);
    assert_eq!(d[0], Some(0));
    assert_eq!(d[n - 1], Some((n - 1) as u32));
}
