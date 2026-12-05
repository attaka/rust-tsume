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

// ---------------------------------------------------------------------------
// Negative tests for the certificate checkers themselves
// (PR #8 review: a verifier that accepts corrupted certificates
// is worthless; both P1 holes below were real bugs in the first
// version of the checkers, found by external review).
// ---------------------------------------------------------------------------

#[test]
fn checker_rejects_inflated_or_distance_with_shorter_child() {
    // Node 0 (Or) has two mate children: node 1 is a mate leaf
    // (distance 0) and node 2 is a chain of distance 2
    // (And over Or over mate leaf). The true
    // distance of node 0 is 1 (the minimum). A corrupted
    // certificate claiming 3 matches child 2 at d-1 = 2, which
    // the original `any` check accepted.
    let g = decode("O>1,2;A!;A>3;O>4;A!");
    let truth = reference_solve(&g);
    assert_eq!(truth[0], Some(1));
    assert!(check_distances(&g, &truth));
    let mut corrupted = truth.clone();
    corrupted[0] = Some(3);
    assert!(
        !check_distances(&g, &corrupted),
        "inflated Or distance must be rejected"
    );
}

#[test]
fn checker_rejects_mate_leaf_inside_nomate_region() {
    // Root (Or) leads directly to a mate leaf: the position is
    // mate in 1, so an all-None certificate claiming an
    // avoidance region must be rejected. The original region
    // check never tested mate_leaf and accepted this.
    let g = decode("O>1;A!");
    let truth = reference_solve(&g);
    assert_eq!(truth[0], Some(1));
    let lying: Vec<Option<u32>> = vec![None, None];
    assert!(
        !check_nomate_region(&g, &lying, 0),
        "mate leaf inside a claimed NoMate region must be rejected"
    );
    // And the honest region check on a genuine NoMate graph
    // still passes.
    let g2 = decode("O>1;A>2;A");
    let truth2 = reference_solve(&g2);
    assert_eq!(truth2[0], None);
    assert!(check_nomate_region(&g2, &truth2, 0));
}

#[test]
fn checker_rejects_other_corruptions() {
    let g = decode("O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!");
    let truth = reference_solve(&g);
    assert!(check_distances(&g, &truth));
    // Deflate the root distance.
    let mut c = truth.clone();
    c[0] = Some(5);
    assert!(!check_distances(&g, &c), "deflated root must be rejected");
    // Erase a mate distance the root depends on.
    let mut c = truth.clone();
    c[5] = None;
    assert!(
        !check_distances(&g, &c),
        "erased key distance must be rejected"
    );
    // Claim a mate leaf has a nonzero distance.
    let mut c = truth.clone();
    c[10] = Some(2);
    assert!(!check_distances(&g, &c), "mate leaf distance must be 0");
    // Claim an And node's distance while one child is None.
    let g2 = decode("O>1;A>2,3;O!;A");
    let mut c2 = vec![Some(2), Some(1), Some(0), None];
    assert!(
        !check_distances(&g2, &c2),
        "And distance with a None child must be rejected"
    );
    c2[3] = Some(0);
    // node 3 is a non-mate terminal And: claiming a distance for
    // it is also invalid (its true distance is None via the
    // parent escape)... node 1 (And) requires ALL children in;
    // node 3 cannot be in. Keep the rejection expectation:
    assert!(!check_distances(&g2, &c2));
}

// ---------------------------------------------------------------------------
// Cycle 1: exhaustive enumeration + mutation testing of the
// certificate checkers themselves (C1-H1 / C1-H2).
// ---------------------------------------------------------------------------

use rust_tsume::soundness::{accepted_assignments, single_mutations};

#[test]
fn exhaustive_assignments_unique_on_small_graphs() {
    // Handcrafted small graphs, including cycles and a
    // miniature pollution-free GHI shape.
    let hand = [
        "O>1;A!",
        "O>1,2;A!;A>3;O>4;A!",
        "O>1;A>0",
        "O>1;A>2;O>1",
        "O>1,2;A>3;A>3;A",
        "O>1;A>2,3;O!;A",
    ];
    for s in hand {
        let g = decode(s);
        let truth = reference_solve(&g);
        let accepted = accepted_assignments(&g, 2 * g.kinds.len() as u32);
        assert_eq!(
            accepted,
            vec![truth],
            "graph {s}: accepted set must be exactly the truth"
        );
    }
    // Generated graphs, n = 4 and n = 5.
    for (nodes, seeds) in [(4usize, 12u64), (5, 4)] {
        let cfg = GenConfig::shogi_like(nodes);
        for seed in 0..seeds {
            let g = gen_graph(seed, &cfg);
            let truth = reference_solve(&g);
            let accepted = accepted_assignments(&g, 2 * nodes as u32);
            assert_eq!(
                accepted,
                vec![truth],
                "generated n={nodes} seed={seed}: accepted set must be exactly the truth"
            );
        }
    }
}

#[test]
fn nomate_region_soundness_core_on_small_graphs() {
    // Refined C1-H2 (FAILURES.md F5): check_nomate_region
    // certifies the region it visits, not the whole assignment.
    // Exhaustively enumerate assignments on small graphs and
    // require the soundness core: acceptance implies the root
    // is truly NoMate. Completeness: the true assignment is
    // accepted exactly when the root is NoMate.
    let cfg = GenConfig::shogi_like(4);
    for seed in 0..12u64 {
        let g = gen_graph(seed, &cfg);
        let truth = reference_solve(&g);
        let n = g.kinds.len();
        let max_val = 2 * n as u32;
        let base = (max_val + 2) as u64;
        let total = base.pow(n as u32);
        let mut dist = vec![None; n];
        for code in 0..total {
            let mut x = code;
            for cell in dist.iter_mut() {
                let digit = (x % base) as u32;
                *cell = if digit == 0 { None } else { Some(digit - 1) };
                x /= base;
            }
            if check_nomate_region(&g, &dist, 0) {
                assert_eq!(
                    truth[0], None,
                    "seed {seed}: region accepted over a mate root with {dist:?}"
                );
            }
        }
        assert_eq!(
            check_nomate_region(&g, &truth, 0),
            truth[0].is_none(),
            "seed {seed}: completeness of the region checker on the truth"
        );
    }
}

#[test]
fn nomate_region_ignores_entries_outside_the_region() {
    // Specification pin (F5): on `O>3;A;O;A` the root reaches
    // only node 3. An assignment that lies about the
    // unreachable node 1 is still a valid *region* certificate
    // for the root. Callers needing a global certificate must
    // pair the region check with check_distances, which does
    // reject this assignment.
    let g = decode("O>3;A;O;A");
    let truth = reference_solve(&g);
    assert_eq!(truth, vec![None, None, None, None]);
    let annotated = vec![None, Some(0), None, None];
    assert!(check_nomate_region(&g, &annotated, 0));
    assert!(!check_distances(&g, &annotated));
}

#[test]
fn single_mutations_of_true_certificates_are_rejected() {
    let cfg = GenConfig::shogi_like(8);
    let mut checked = 0usize;
    for seed in 0..100u64 {
        let g = gen_graph(seed, &cfg);
        let truth = reference_solve(&g);
        let max_val = 2 * g.kinds.len() as u32;
        for m in single_mutations(&truth, max_val) {
            assert!(
                !check_distances(&g, &m),
                "seed {seed}: mutated certificate accepted: {m:?} vs truth {truth:?}"
            );
            checked += 1;
        }
    }
    assert!(checked > 5_000, "mutation corpus too small: {checked}");
}

#[test]
fn nomate_region_decides_existence_not_greedy_choice() {
    // Cycle 1 adversarial review (F6): on `A>1,2;O>3;A;O` with
    // dist [None, None, None, Some(5)], a closed region exists
    // (root And chooses the childless node 2), but the old
    // greedy checker committed to the first None child (node
    // 1), whose Or-expansion reaches the Some(5) node, and
    // wrongly rejected. The GFP checker must accept.
    let g = decode("A>1,2;O>3;A;O");
    let dist = vec![None, None, None, Some(5)];
    assert!(check_nomate_region(&g, &dist, 0));
    // And it must still reject when no region exists: make
    // node 2 a mate leaf, removing the only escape.
    let g2 = decode("A>1,2;O>3;A!;O");
    assert!(!check_nomate_region(&g2, &dist, 0));
    // Malformed inputs are rejected, never panic (F7).
    assert!(!check_nomate_region(&g, &[None], 0));
    assert!(!check_nomate_region(&g, &dist, 99));
    let bad = decode("O>5");
    assert!(!check_distances(&bad, &[None]));
    assert!(!check_nomate_region(&bad, &[None], 0));
}

// ---------------------------------------------------------------------------
// Cycle 2: structural GHI generation (biased generator v3).
// ---------------------------------------------------------------------------

use rust_tsume::soundness::{gen_ghi_biased, Mismatch, GHI_COUNTEREXAMPLE};

#[test]
fn biased_ghi_generator_reproduces_pollution_by_construction() {
    // Terminal-decoy variants: the polluter branch is a true
    // dead end, the root depends on the critical And, and the
    // unsafe model must falsely disprove every instance —
    // while the stopgap model must never do so.
    for pad in 0..=3usize {
        for seed in (0..20u64).step_by(2) {
            let g = gen_ghi_biased(seed, pad);
            assert!(
                reference_solve(&g)[0].is_some(),
                "pad {pad} seed {seed}: must be mate"
            );
            assert_eq!(
                compare_graph(
                    &g,
                    DfpnConfig {
                        budget: 50_000,
                        stopgap: false,
                        share: true
                    }
                ),
                Some(Mismatch::FalseNoMate),
                "pad {pad} seed {seed}: unsafe model must fall for the pollution"
            );
            assert_ne!(
                compare_graph(
                    &g,
                    DfpnConfig {
                        budget: 50_000,
                        stopgap: true,
                        share: true
                    }
                ),
                Some(Mismatch::FalseNoMate),
                "pad {pad} seed {seed}: stopgap must never falsely disprove"
            );
        }
    }
    // Cycle-decoy variants: the polluter branch becomes
    // genuinely mate, the root no longer depends solely on
    // the critical And, and the unsafe model stays correct.
    for pad in 0..=3usize {
        for seed in (1..20u64).step_by(2) {
            let g = gen_ghi_biased(seed, pad);
            assert!(reference_solve(&g)[0].is_some());
            assert_ne!(
                compare_graph(
                    &g,
                    DfpnConfig {
                        budget: 50_000,
                        stopgap: false,
                        share: true
                    }
                ),
                Some(Mismatch::FalseNoMate),
                "pad {pad} seed {seed}: cycle decoy must not produce FalseNoMate"
            );
        }
    }
}

#[test]
fn ghi_counterexample_robustness_profile() {
    use rust_tsume::soundness::{add_edge_mutations, duplicate_node, remove_edge_mutations};
    let base = decode(GHI_COUNTEREXAMPLE);
    // Edge additions mostly preserve the counterexample;
    // deletions mostly destroy it (measured profile, Cycle 2).
    let adds = add_edge_mutations(&base);
    let add_fn = adds
        .iter()
        .filter(|g| {
            reference_solve(g)[0].is_some()
                && compare_graph(
                    g,
                    DfpnConfig {
                        budget: 50_000,
                        stopgap: false,
                        share: true,
                    },
                ) == Some(Mismatch::FalseNoMate)
        })
        .count();
    assert!(
        add_fn >= 80,
        "add-edge FalseNoMate count {add_fn} below measured profile (~102)"
    );
    // Duplicating the repetition target (node 3) separates
    // the histories and destroys the counterexample;
    // duplicating the polluted node (5) alone does not —
    // the pollution relocates to the still-shared node 9.
    let dup3 = duplicate_node(&base, 3).expect("node 3 has 2 parents");
    assert_ne!(
        compare_graph(
            &dup3,
            DfpnConfig {
                budget: 50_000,
                stopgap: false,
                share: true
            }
        ),
        Some(Mismatch::FalseNoMate)
    );
    let dup5 = duplicate_node(&base, 5).expect("node 5 has 2 parents");
    assert_eq!(
        compare_graph(
            &dup5,
            DfpnConfig {
                budget: 50_000,
                stopgap: false,
                share: true
            }
        ),
        Some(Mismatch::FalseNoMate),
        "pollution must relocate to node 9 when only node 5 is duplicated"
    );
    let _ = remove_edge_mutations(&base);
}

// ---------------------------------------------------------------------------
// Cycle 3: SCC machinery (correctness gate for recovery work).
// ---------------------------------------------------------------------------

use rust_tsume::soundness::{scc_exact_solve, tarjan_scc};

#[test]
fn scc_exact_solve_matches_reference_everywhere() {
    use rust_tsume::soundness::GenConfig;
    let cfgs = [
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 300,
            back_edge_permille: 0,
            mate_leaf_permille: 160,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 260,
            back_edge_permille: 120,
            mate_leaf_permille: 140,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 420,
            back_edge_permille: 160,
            mate_leaf_permille: 120,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: false,
            forward_edge_permille: 300,
            back_edge_permille: 150,
            mate_leaf_permille: 180,
            duplicate_edges: true,
        },
        GenConfig {
            nodes: 12,
            alternating: true,
            forward_edge_permille: 200,
            back_edge_permille: 300,
            mate_leaf_permille: 100,
            duplicate_edges: false,
        },
    ];
    for (ci, cfg) in cfgs.iter().enumerate() {
        for seed in 0..400u64 {
            let g = gen_graph(seed, cfg);
            assert_eq!(
                scc_exact_solve(&g),
                reference_solve(&g),
                "cfg {ci} seed {seed}: SCC exact solver disagrees with reference"
            );
        }
    }
    // Biased GHI family too.
    for pad in 0..=3usize {
        for seed in 0..20u64 {
            let g = gen_ghi_biased(seed, pad);
            assert_eq!(scc_exact_solve(&g), reference_solve(&g));
        }
    }
}

#[test]
fn tarjan_scc_groups_cycle_members() {
    let g = decode(GHI_COUNTEREXAMPLE);
    let comp = tarjan_scc(&g);
    // 3, 5, 7, 9 form the cycle of the counterexample.
    assert_eq!(comp[3], comp[5]);
    assert_eq!(comp[5], comp[7]);
    assert_eq!(comp[7], comp[9]);
    // Node 10 (mate leaf) is its own component.
    assert_ne!(comp[10], comp[3]);
}

// ---------------------------------------------------------------------------
// Cycle 3: disproof-recovery strategies.
// ---------------------------------------------------------------------------

use rust_tsume::soundness::GMode;

fn verdict_of(g: &rust_tsume::oracle::Graph, mode: GMode) -> GVerdict {
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: mode == GMode::Stopgap,
        share: true,
    };
    GraphDfpn::with_mode(g, cfg, mode).solve_root().0
}

#[test]
fn scc_conditioned_sharing_is_exact_on_corpora() {
    // Random sweep (5 configs x 200 seeds): the SCC-keyed
    // cache must reproduce the exact verdict on every graph
    // within budget — no false verdicts, no unknowns.
    let cfgs = [
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 300,
            back_edge_permille: 0,
            mate_leaf_permille: 160,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 260,
            back_edge_permille: 120,
            mate_leaf_permille: 140,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 420,
            back_edge_permille: 160,
            mate_leaf_permille: 120,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: false,
            forward_edge_permille: 300,
            back_edge_permille: 150,
            mate_leaf_permille: 180,
            duplicate_edges: true,
        },
        GenConfig {
            nodes: 12,
            alternating: true,
            forward_edge_permille: 200,
            back_edge_permille: 300,
            mate_leaf_permille: 100,
            duplicate_edges: false,
        },
    ];
    for (ci, cfg) in cfgs.iter().enumerate() {
        for seed in 0..200u64 {
            let g = gen_graph(seed, cfg);
            let truth = reference_solve(&g)[0];
            let v = verdict_of(&g, GMode::SccConditioned);
            match truth {
                Some(_) => assert_eq!(v, GVerdict::Mate, "cfg {ci} seed {seed}: must confirm mate"),
                None => assert_eq!(
                    v,
                    GVerdict::NoMate,
                    "cfg {ci} seed {seed}: must confirm nomate"
                ),
            }
        }
    }
    // Biased GHI family: unsafe sharing falsely disproves
    // half of these; SCC conditioning must decide all.
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            let g = gen_ghi_biased(seed, pad);
            assert_eq!(verdict_of(&g, GMode::SccConditioned), GVerdict::Mate);
        }
    }
    // Mutations of the counterexample.
    use rust_tsume::soundness::{add_edge_mutations, remove_edge_mutations};
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut corpus = add_edge_mutations(&base);
    corpus.extend(remove_edge_mutations(&base));
    for g in &corpus {
        let truth = reference_solve(g)[0];
        let v = verdict_of(g, GMode::SccConditioned);
        match truth {
            Some(_) => assert_eq!(v, GVerdict::Mate),
            None => assert_eq!(v, GVerdict::NoMate),
        }
    }
}

#[test]
fn pessimistic_mode_never_falsely_decides() {
    // Soundness of the pessimistic pricing: verdicts may be
    // Unknown, but never wrong, on the random sweep.
    let cfg = GenConfig {
        nodes: 9,
        alternating: true,
        forward_edge_permille: 260,
        back_edge_permille: 120,
        mate_leaf_permille: 140,
        duplicate_edges: false,
    };
    for seed in 0..300u64 {
        let g = gen_graph(seed, &cfg);
        let truth = reference_solve(&g)[0];
        match (verdict_of(&g, GMode::Pessimistic), truth) {
            (GVerdict::Mate, None) => panic!("seed {seed}: false mate"),
            (GVerdict::NoMate, Some(_)) => panic!("seed {seed}: false nomate"),
            _ => {}
        }
    }
}

#[test]
fn false_nomate_can_kill_two_mate_root_branches() {
    // Adversarial review of Cycle 2 (F10): the original
    // classification claimed all alternative root branches
    // are truly non-mate. These three single-edge additions
    // to biased graphs have BOTH root children truly mate,
    // yet the unsafe model falsely disproves the root: one
    // pollution cone poisons both branches jointly. The
    // stopgap model stays correct on all three.
    let cases = [
        "O>1,2;A>3,4;A>5,13;O>6,8;O>12,7;O>7;A>5;A>3;A>9;A!;O>11;A!;A;O>14;A>15;O>16;A>10",
        "O>1,2;A>3,4;A>5,13;O>6,8;O>12,5;O>7;A>5;A>3;A>9;A!;O>11;A!;A;O>14;A>15;O>16;A>17;O>18;A>10",
        "O>1,2;A>3,4;A>5,13;O>6,8;O>12,7;O>7;A>5;A>3;A>9;A!;O>11;A!;A;O>14;A>15;O>16;A>17;O>18;A>10",
    ];
    for enc in cases {
        let g = decode(enc);
        let truth = reference_solve(&g);
        assert!(
            truth[0].is_some() && truth[1].is_some() && truth[2].is_some(),
            "{enc}: both root children must be truly mate"
        );
        assert_eq!(
            compare_graph(
                &g,
                DfpnConfig {
                    budget: 50_000,
                    stopgap: false,
                    share: true
                }
            ),
            Some(Mismatch::FalseNoMate),
            "{enc}: unsafe model must falsely disprove"
        );
        assert_eq!(
            compare_graph(
                &g,
                DfpnConfig {
                    budget: 50_000,
                    stopgap: true,
                    share: true
                }
            ),
            None,
            "{enc}: stopgap model must stay correct"
        );
    }
}

#[test]
fn scc_conditioned_known_completeness_ceiling() {
    // Adversarial review of Cycle 3 (F11): soundness held on
    // ~72k graphs, but this dense non-alternating graph
    // (20 nodes, duplicate edges) is a hard completeness
    // ceiling for the model: the search freezes at the
    // model's step cap (visits 146,557) and no budget
    // increase decides it. The verdict is Unknown — never
    // wrong — on a truly-NoMate root. If a future model
    // change decides this graph, update this test and F11
    // deliberately; do not let the change pass silently.
    let enc = "O>0,3,8,12,14,18;A>0,1,2,5,5,15;O>2,4,5,6,10,17;O>0,1,2,9,10,13,13,19;O>2,3,4,9,11,15,17,17;A>3,7,10;O>0,1,3,4,5,6,17,18,18;O>1,2,3,5,6,7,14,15,16;O>0,1,2,3,4,7,8,9,11,12,13,19;O>0,1,2,3,4,6,8,9,11,13,18;O>0,3,7,8,17;A>1,2,4,5,7,8,9,10,11,19;O>1,4,5,7,9,10,11,12,18;A>0,1,5,6,10,13,14,16,18;A>1,2,4,5,9,10,11,12,19;O>0,1,2,3,4,5,9,10,11,12,14,15;O>5,6,7,10,13,15,16;O>1,3,6,9,12,13,14,15,17;O>1,2,3,4,6,7,8,9,10,12,13,14,15,16,18;O>0,3,4,5,6,7,8,12,13,14,15,17,18,19";
    let g = decode(enc);
    assert_eq!(reference_solve(&g)[0], None, "root must be truly NoMate");
    let cfg = DfpnConfig {
        budget: 1_000_000,
        stopgap: false,
        share: true,
    };
    let (v, visits) = GraphDfpn::with_mode(&g, cfg, GMode::SccConditioned).solve_root();
    assert_eq!(v, GVerdict::Unknown);
    assert_eq!(
        visits, 147_138,
        "step-cap freeze point (F11, updated after fixing children[0] duplicate scan)"
    );
}

// ---------------------------------------------------------------------------
// Cycle 5: stale history-dependence flags (GHI.md section 3).
// ---------------------------------------------------------------------------

#[test]
fn stale_stopgap_collapses_to_unsafe_on_structured_corpora() {
    // With aggregation-time re-propagation of the
    // history_dependent flag removed (StaleStopgap), the
    // stopgap's protection collapses entirely on the
    // structured corpora: exactly the unsafe model's
    // failure counts (400 FalseNoMate on the GHI family,
    // 104 on the mutation corpus). The base counterexample
    // is decided wrongly too.
    let base = decode(GHI_COUNTEREXAMPLE);
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: true,
        share: true,
    };
    assert_eq!(
        GraphDfpn::with_mode(&base, cfg, GMode::StaleStopgap)
            .solve_root()
            .0,
        GVerdict::NoMate,
        "stale stopgap must falsely disprove the counterexample"
    );
    assert_eq!(
        GraphDfpn::with_mode(&base, cfg, GMode::Stopgap)
            .solve_root()
            .0,
        GVerdict::Mate,
        "fresh stopgap must stay correct"
    );
    let mut fn_count = 0u32;
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            let g = gen_ghi_biased(seed, pad);
            if GraphDfpn::with_mode(&g, cfg, GMode::StaleStopgap)
                .solve_root()
                .0
                == GVerdict::NoMate
            {
                fn_count += 1;
            }
        }
    }
    assert_eq!(
        fn_count, 400,
        "stale stopgap must match the unsafe failure count"
    );
}

// ---------------------------------------------------------------------------
// PR #8 review follow-up: Graph shape consistency guard.
// ---------------------------------------------------------------------------

use rust_tsume::soundness::graph_shape_ok;

fn malformed(children_len: usize, mate_leaf_len: usize) -> rust_tsume::oracle::Graph {
    let mut g = decode("O>1;A!");
    g.children.truncate(children_len);
    while g.children.len() < children_len {
        g.children.push(vec![]);
    }
    g.mate_leaf.truncate(mate_leaf_len);
    while g.mate_leaf.len() < mate_leaf_len {
        g.mate_leaf.push(false);
    }
    g
}

#[test]
fn malformed_graph_shapes_are_rejected_not_panicked() {
    // children shorter than kinds.
    let g = malformed(1, 2);
    assert!(!graph_shape_ok(&g));
    assert!(!check_distances(&g, &[Some(1), Some(0)]));
    assert!(!check_nomate_region(&g, &[None, None], 0));
    assert_eq!(reference_solve(&g), vec![None, None]);
    assert_eq!(scc_exact_solve(&g), vec![None, None]);
    let _ = tarjan_scc(&g); // must not panic
    let cfg = DfpnConfig {
        budget: 1_000,
        stopgap: true,
        share: true,
    };
    assert_eq!(
        GraphDfpn::with_mode(&g, cfg, GMode::SccConditioned)
            .solve_root()
            .0,
        GVerdict::Unknown
    );
    // mate_leaf shorter than kinds.
    let g = malformed(2, 1);
    assert!(!graph_shape_ok(&g));
    assert!(!check_distances(&g, &[Some(1), Some(0)]));
    assert_eq!(reference_solve(&g), vec![None, None]);
    // children longer than kinds.
    let g = malformed(3, 2);
    assert!(!graph_shape_ok(&g));
    assert!(!check_distances(&g, &[Some(1), Some(0)]));
    // Well-formed graphs pass.
    let g = decode("O>1;A!");
    assert!(graph_shape_ok(&g));
    assert!(check_distances(&g, &[Some(1), Some(0)]));
}

// ---------------------------------------------------------------------------
// Cycle 6: incremental SCC conditioning on partial graphs.
// ---------------------------------------------------------------------------

#[test]
fn incremental_scc_conditioning_is_unsound_on_partial_graphs() {
    // C6-H1: with SCCs computed over the discovered subgraph
    // only and no invalidation on merges, the biased GHI
    // family collapses to the unsafe failure profile: every
    // terminal-decoy variant (even seeds) is falsely
    // disproved, because the polluted node is cached under
    // an empty signature before its SCC forms, and the same
    // empty signature is computed again later from a
    // genuinely disjoint path (empty-signature collision
    // across a merge).
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: false,
        share: true,
    };
    let mut fn_count = 0u32;
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            let g = gen_ghi_biased(seed, pad);
            let v = GraphDfpn::with_mode(&g, cfg, GMode::SccIncremental)
                .solve_root()
                .0;
            if v == GVerdict::NoMate {
                fn_count += 1;
            }
            // The complete-graph variant must stay correct.
            assert_eq!(
                GraphDfpn::with_mode(&g, cfg, GMode::SccConditioned)
                    .solve_root()
                    .0,
                GVerdict::Mate,
                "pad {pad} seed {seed}: full-graph SCC must stay correct"
            );
        }
    }
    assert_eq!(
        fn_count, 400,
        "incremental variant must reproduce the unsafe count"
    );
}

use rust_tsume::soundness::mate_within;

#[test]
fn mate_within_rejects_malformed_input_without_panicking() {
    let g = decode("O>1;A!");
    // Out-of-range node id.
    assert!(!mate_within(&g, 99, 3));
    // Well-formed input still answers.
    assert!(mate_within(&g, 0, 1));
    assert!(!mate_within(&g, 0, 0));
    // Malformed shape (children truncated).
    let mut bad = decode("O>1;A!");
    bad.children.truncate(1);
    assert!(!mate_within(&bad, 0, 3));
    assert!(!mate_within(&bad, 1, 3));
}

// ---------------------------------------------------------------------------
// Cycle 7: invalidation strategies on partially expanded graphs.
// ---------------------------------------------------------------------------

use rust_tsume::soundness::{add_edge_mutations, remove_edge_mutations};

#[test]
fn certified_reuse_matches_full_graph_scc_on_ghi_family() {
    // Certificate-based selective reuse restores complete-
    // graph behavior on the structured family: no false
    // verdicts and no Unknowns, where the naive incremental
    // variant produces 400 FalseNoMate and plain generation
    // masking produces 800 Unknown.
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: false,
        share: true,
    };
    let (mut fnc, mut unk) = (0u32, 0u32);
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            let g = gen_ghi_biased(seed, pad);
            let truth = reference_solve(&g)[0];
            let v = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified)
                .solve_root()
                .0;
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) | (GVerdict::Mate, None) => fnc += 1,
                (GVerdict::Unknown, _) => unk += 1,
                _ => {}
            }
        }
    }
    assert_eq!(fnc, 0);
    assert_eq!(unk, 0);
}

#[test]
fn incremental_strategies_are_sound_on_mutations() {
    // All four Cycle 7 strategies must produce zero false
    // verdicts on the counterexample mutation corpus (the
    // naive variant produces 100 FalseNoMate there).
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut corpus = add_edge_mutations(&base);
    corpus.extend(remove_edge_mutations(&base));
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: false,
        share: true,
    };
    for mode in [
        GMode::FullHistory,
        GMode::SccIncrDropAll,
        GMode::SccIncrGeneration,
        GMode::SccIncrCertified,
    ] {
        for g in &corpus {
            let truth = reference_solve(g)[0];
            let v = GraphDfpn::with_mode(g, cfg, mode).solve_root().0;
            assert!(
                !matches!(
                    (v, truth),
                    (GVerdict::NoMate, Some(_)) | (GVerdict::Mate, None)
                ),
                "{mode:?} produced a false verdict on {}",
                encode(g)
            );
        }
    }
}
