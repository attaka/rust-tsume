//! Soundness testbed tests (research/soundness-counterexamples).
//!
//! Layer B: the independent reference solver must agree with the
//! existing oracle fixed point, and both must pass the local
//! certificate checks. Layer A/C tests live further down in this
//! file and in `examples/hunt_soundness.rs` runs.

use rust_tsume::oracle::{solve_graph, NodeKind};
use rust_tsume::soundness::{
    check_distances, check_nomate_region, decode, encode, gen_graph, graph_stats, reference_solve,
    GenConfig,
};

fn hand(text: &str) -> rust_tsume::oracle::Graph {
    decode(text)
}

#[test]
fn encode_decode_roundtrip() {
    for text in ["O>1,2;A>3;A!;A>0", "O>1;A!", "O", "O>0", "O>1,1;A>2,2;A!"] {
        let g = hand(text);
        assert_eq!(encode(&g), text, "roundtrip failed for {text}");
    }
}

#[test]
fn reference_matches_hand_computed_graphs() {
    // One-ply mate: Or -> And(mate leaf).
    let g = hand("O>1;A!");
    assert_eq!(reference_solve(&g), vec![Some(1), Some(0)]);
    // Pure cycle: nobody mates.
    let g = hand("O>1;A>0");
    assert_eq!(reference_solve(&g), vec![None, None]);
    // Cycle with an exit to mate: Or chooses the exit. Node 1's
    // own distance is still 2 (its only move returns to the root,
    // from which mate takes 1 more ply) -- being on a cycle does
    // not make a node unmated when every exit from it is forced.
    let g = hand("O>1,2;A>0;A!");
    assert_eq!(reference_solve(&g), vec![Some(1), Some(2), Some(0)]);
    // And must cover every child: one escaping child blocks mate.
    let g = hand("O>1;A>2,3;A!;A>0");
    let d = reference_solve(&g);
    assert_eq!(d[0], None);
    assert!(check_distances(&g, &d));
    assert!(check_nomate_region(&g, &d, 0));
    // Self-loop Or node with a mate exit.
    let g = hand("O>0,1;A!");
    assert_eq!(reference_solve(&g)[0], Some(1));
    // And node with no children and not a mate leaf: escape.
    let g = hand("O>1;A");
    assert_eq!(reference_solve(&g), vec![None, None]);
}

#[test]
fn generator_is_deterministic_and_diverse() {
    let cfg = GenConfig::shogi_like(9);
    let a = gen_graph(42, &cfg);
    let b = gen_graph(42, &cfg);
    assert_eq!(encode(&a), encode(&b), "same seed must reproduce");
    let mut distinct = std::collections::HashSet::new();
    let mut with_cycle = 0;
    let mut with_confluence = 0;
    for seed in 0..200u64 {
        let g = gen_graph(seed, &cfg);
        distinct.insert(encode(&g));
        let st = graph_stats(&g);
        if st.cyclic_nodes > 0 {
            with_cycle += 1;
        }
        if st.confluent_nodes > 0 {
            with_confluence += 1;
        }
        assert_eq!(g.kinds[0], NodeKind::Or);
    }
    assert!(
        distinct.len() > 150,
        "generator lacks diversity: {}",
        distinct.len()
    );
    assert!(with_cycle > 20, "too few cyclic graphs: {with_cycle}");
    assert!(
        with_confluence > 20,
        "too few confluent graphs: {with_confluence}"
    );
}

/// Layer B core: three-way agreement (reference vs oracle BFS vs
/// local certificate) on random small graphs across configurations.
#[test]
fn reference_agrees_with_oracle_on_random_graphs() {
    let mut checked = 0usize;
    let mut mate_roots = 0usize;
    let mut nomate_roots = 0usize;
    for (cfg_idx, cfg) in [
        GenConfig::shogi_like(7),
        GenConfig::shogi_like(10),
        GenConfig {
            nodes: 8,
            alternating: false,
            forward_edge_permille: 320,
            back_edge_permille: 160,
            mate_leaf_permille: 200,
            duplicate_edges: true,
        },
        GenConfig {
            nodes: 12,
            alternating: true,
            forward_edge_permille: 180,
            back_edge_permille: 220,
            mate_leaf_permille: 90,
            duplicate_edges: false,
        },
    ]
    .iter()
    .enumerate()
    {
        for seed in 0..150u64 {
            let g = gen_graph(seed * 7 + cfg_idx as u64 * 1000, cfg);
            let reference = reference_solve(&g);
            let oracle = solve_graph(&g);
            assert_eq!(
                reference,
                oracle,
                "reference/oracle mismatch (cfg {cfg_idx}, seed {seed}): {}",
                encode(&g)
            );
            assert!(
                check_distances(&g, &reference),
                "certificate check failed (cfg {cfg_idx}, seed {seed}): {}",
                encode(&g)
            );
            if reference[0].is_some() {
                mate_roots += 1;
            } else {
                nomate_roots += 1;
                assert!(
                    check_nomate_region(&g, &reference, 0),
                    "nomate region check failed (cfg {cfg_idx}, seed {seed}): {}",
                    encode(&g)
                );
            }
            checked += 1;
        }
    }
    // The comparison is only meaningful if both outcomes occurred
    // in bulk; guard against a vacuous sweep.
    assert_eq!(checked, 600);
    assert!(mate_roots > 50, "too few mate roots: {mate_roots}");
    assert!(nomate_roots > 50, "too few nomate roots: {nomate_roots}");
}

// ---------------------------------------------------------------------------
// Layer A: graph df-pn model vs reference
// ---------------------------------------------------------------------------

use rust_tsume::soundness::{compare_graph, DfpnConfig, GVerdict, GraphDfpn};

fn model_verdict(text: &str, cfg: DfpnConfig) -> GVerdict {
    let g = hand(text);
    GraphDfpn::new(&g, cfg).solve_root().0
}

#[test]
fn graph_dfpn_solves_acyclic_graphs() {
    let cfg = DfpnConfig::production_like(100_000);
    assert_eq!(model_verdict("O>1;A!", cfg), GVerdict::Mate);
    assert_eq!(model_verdict("O>1;A", cfg), GVerdict::NoMate);
    assert_eq!(model_verdict("O>1,2;A>3;A>3;A!", cfg), GVerdict::Mate);
    // And with one escaping child: no mate.
    assert_eq!(model_verdict("O>1;A>2,3;A!;A", cfg), GVerdict::NoMate);
    // Deeper forced mate.
    assert_eq!(model_verdict("O>1;A>2;O>3;A!", cfg), GVerdict::Mate);
}

#[test]
fn graph_dfpn_budget_exhaustion_is_unknown_not_nomate() {
    let cfg = DfpnConfig {
        budget: 0,
        ..DfpnConfig::production_like(0)
    };
    assert_eq!(model_verdict("O>1;A!", cfg), GVerdict::Unknown);
    assert_eq!(model_verdict("O>1;A", cfg), GVerdict::Unknown);
}

#[test]
fn graph_dfpn_agrees_on_random_acyclic_graphs() {
    // DAG-only configurations (no back edges): the model must
    // agree with the reference on every definite verdict.
    let cfg_gen = GenConfig {
        nodes: 9,
        alternating: true,
        forward_edge_permille: 300,
        back_edge_permille: 0,
        mate_leaf_permille: 160,
        duplicate_edges: false,
    };
    let mut definite = 0;
    for seed in 0..200u64 {
        let g = gen_graph(seed, &cfg_gen);
        let mm = compare_graph(&g, DfpnConfig::production_like(200_000));
        assert!(
            mm.is_none(),
            "mismatch on DAG seed {seed}: {} -> {mm:?}",
            encode(&g)
        );
        let mut s = GraphDfpn::new(&g, DfpnConfig::production_like(200_000));
        if s.solve_root().0 != GVerdict::Unknown {
            definite += 1;
        }
    }
    assert!(definite > 100, "too few definite verdicts: {definite}");
}

#[test]
fn ghi_counterexample_unsafe_falsely_disproves_stopgap_recovers() {
    // Hand-built GHI pattern (see SOUNDNESS.md): the root's only
    // mate runs through node 5 (via node 2), but node 5 is first
    // polluted through node 1 -> 3 -> 7, where node 9's move back
    // to node 3 is a repetition on that path only. Reference: the
    // root is a forced mate in 7.
    let g = hand("O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!");
    let reference = reference_solve(&g);
    assert_eq!(reference[0], Some(7), "reference must mate: {}", encode(&g));
    assert!(check_distances(&g, &reference));

    // Unsafe sharing: the polluted disproof of node 5 is trusted
    // on the second path and the root is falsely disproven.
    let unsafe_cfg = DfpnConfig {
        budget: 50_000,
        stopgap: false,
        share: true,
    };
    assert_eq!(
        compare_graph(&g, unsafe_cfg),
        Some(rust_tsume::soundness::Mismatch::FalseNoMate),
        "unsafe model must exhibit the GHI false disproof"
    );
    // Stopgap: history-dependent node 5 is unshared on the second
    // path, re-searched fresh, and the mate is found.
    let stopgap_cfg = DfpnConfig {
        budget: 50_000,
        stopgap: true,
        share: true,
    };
    assert_eq!(compare_graph(&g, stopgap_cfg), None);
    assert_eq!(
        model_verdict(
            "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
            stopgap_cfg
        ),
        GVerdict::Mate
    );
    // Tree search (no sharing) cannot be polluted either.
    let tree_cfg = DfpnConfig {
        budget: 50_000,
        stopgap: true,
        share: false,
    };
    assert_eq!(compare_graph(&g, tree_cfg), None);
}

#[test]
fn shortest_mate_requires_disproof_of_shorter_bounds() {
    // Phase S invariant (Issue #7): for every node of every
    // generated graph, the exact distance d must satisfy
    // mate_within(d) && !mate_within(d-1) componentwise via the
    // bounded predicate, and NoMate nodes must refute all bounds
    // up to 2n. A proof of length d alone never establishes
    // shortest-ness.
    use rust_tsume::soundness::mate_within;
    let cfg = GenConfig::shogi_like(8);
    for seed in 0..60u64 {
        let g = gen_graph(seed, &cfg);
        let dist = reference_solve(&g);
        let n = g.kinds.len() as u32;
        for (v, &dv) in dist.iter().enumerate() {
            match dv {
                Some(d) => {
                    assert!(
                        mate_within(&g, v, d),
                        "seed {seed} node {v}: within({d}) false"
                    );
                    if d > 0 {
                        assert!(
                            !mate_within(&g, v, d - 1),
                            "seed {seed} node {v}: within({}) true but dist={d}",
                            d - 1
                        );
                    }
                }
                None => {
                    assert!(
                        !mate_within(&g, v, 2 * n),
                        "seed {seed} node {v}: NoMate but within(2n) true"
                    );
                }
            }
        }
    }
}
