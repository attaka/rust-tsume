//! N1 regression tests: single-Req certified disproof persistence.
//! See docs/research/muse/N1_DESIGN.md.

use rust_tsume::oracle::{Graph, NodeKind};
use rust_tsume::shortest::graph_model::{
    check_cert_tree, solve_graph_within, CertTree, GraphSharedBounds, GraphVerdict,
};
use rust_tsume::shortest::MateLen;
use rust_tsume::soundness::{decode, mate_within, GHI_COUNTEREXAMPLE};

fn ladder(bounds_on: bool) -> (u64, u64, usize, u64) {
    let g = decode(GHI_COUNTEREXAMPLE);
    let mut bounds = GraphSharedBounds::for_graph(&g);
    bounds.set_certs_enabled(bounds_on);
    let (mut hits, mut stored, mut repairs) = (0u64, 0usize, 0u64);
    for &d in &[21u32, 13, 8, 5, 3] {
        let out = solve_graph_within(&g, 0, d, &mut bounds, 50_000);
        hits += out.cert_hits;
        stored += out.certs_stored;
        repairs += out.ghi_repairs;
        // Soundness on every rung, against the independent reference.
        match out.verdict {
            GraphVerdict::Proven(p) => {
                assert!(mate_within(&g, 0, d), "false mate at d={d}");
                assert!(p <= d);
            }
            GraphVerdict::DisprovenWithin { .. } => {
                assert!(!mate_within(&g, 0, d), "FALSE NOMATE at d={d}");
            }
            GraphVerdict::Unknown => {}
        }
    }
    (hits, stored as u64, bounds.cert_len(), repairs)
}

#[test]
fn n1_stays_sound_on_ghi_counterexample() {
    // Soundness on every rung; the GHI ladder itself has no detach
    // events, so demand-driven admission stores nothing here.
    let _ = ladder(true);
}

#[test]
fn n1_certs_engage_where_detaches_occur() {
    use rust_tsume::soundness::{gen_graph, GenConfig};
    let (mut stored, mut reuse) = (0usize, 0u64);
    for seed in 0..40u64 {
        let g = gen_graph(seed, &GenConfig::shogi_like(14));
        let mut bounds = GraphSharedBounds::for_graph(&g);
        bounds.set_certs_enabled(true);
        for &d in &[21u32, 13, 8, 5, 3] {
            let out = solve_graph_within(&g, 0, d, &mut bounds, 50_000);
            stored += out.certs_stored;
            reuse += out.cert_hits + out.cert_conversions;
            match out.verdict {
                GraphVerdict::Proven(_) => assert!(mate_within(&g, 0, d)),
                GraphVerdict::DisprovenWithin { .. } => {
                    assert!(!mate_within(&g, 0, d), "FALSE NOMATE seed={seed} d={d}")
                }
                GraphVerdict::Unknown => {}
            }
        }
    }
    // Engagement must be asserted, not assumed (F17 lesson).
    assert!(stored > 0, "no certificates stored on detach-bearing corpus");
    assert!(reuse > 0, "certificates stored but never reused or converted");
}

#[test]
fn n1_disabled_is_baseline() {
    let (hits, stored, cert_len, _) = ladder(false);
    assert_eq!(hits, 0);
    assert_eq!(stored, 0);
    assert_eq!(cert_len, 0);
}

/// Positive control: a repetition leaf whose target is an external
/// ancestor is genuine ONLY under a Req set containing that target.
/// Shrinking Req below the derivation's true deps must be rejected.
#[test]
fn checker_rejects_shrunken_req() {
    // Graph: 5 = And -> [7]; 7 = Or -> [3]; 3 = Or -> [] (unused shape).
    let mut kinds = vec![NodeKind::And; 8];
    kinds[7] = NodeKind::Or;
    kinds[3] = NodeKind::Or;
    let mut children = vec![Vec::new(); 8];
    children[5] = vec![7];
    children[7] = vec![3];
    let g = Graph {
        kinds,
        children,
        mate_leaf: vec![false; 8],
    };
    let bounds = GraphSharedBounds::for_graph(&g);
    let tree = CertTree::And {
        gid: 5,
        child: Box::new((
            7,
            CertTree::Or {
                gid: 7,
                children: vec![(3, CertTree::Rep(3))],
            },
        )),
    };
    let horizon = MateLen::from_plies(2);
    assert!(
        check_cert_tree(&g, &bounds, &tree, 5, horizon, &[3]),
        "full Req must be accepted"
    );
    assert!(
        !check_cert_tree(&g, &bounds, &tree, 5, horizon, &[]),
        "shrunken Req must be rejected (positive control)"
    );
    assert!(
        !check_cert_tree(&g, &bounds, &tree, 5, horizon, &[4]),
        "wrong Req member must be rejected"
    );
}

/// Adversarial-review regression (2026-12-02): the standalone checker
/// must reject a repetition leaf pointing at a mate_leaf, even though
/// the extraction pipeline can never emit one. Cases are the
/// reviewer's Part A counterexamples ("O>1;A!" is mate in 0 at
/// node 1... root 0 mates via child 1).
#[test]
fn checker_rejects_rep_leaf_on_mate_leaf() {
    let g = decode("O>1;A!");
    assert!(mate_within(&g, 0, 1));
    let bounds = GraphSharedBounds::for_graph(&g);
    assert!(
        !check_cert_tree(&g, &bounds, &CertTree::Rep(1), 1, MateLen::from_plies(3), &[1]),
        "Rep leaf on a mate_leaf must be rejected"
    );
    let g2 = decode("O>1,2;A!;A");
    let bounds2 = GraphSharedBounds::for_graph(&g2);
    let forged = CertTree::Or {
        gid: 0,
        children: vec![(1, CertTree::Rep(1)), (2, CertTree::Empty)],
    };
    assert!(
        !check_cert_tree(&g2, &bounds2, &forged, 0, MateLen::from_plies(1), &[1]),
        "forged Or[Rep(mate), Empty] cert must be rejected"
    );
}

/// Tamper control: a stored cert whose tree is edited after admission
/// (children set no longer covering an Or node's children) must fail
/// the checker — certificates are only trusted through the checker.
#[test]
fn checker_rejects_incomplete_or_coverage() {
    let mut kinds = vec![NodeKind::And; 8];
    kinds[7] = NodeKind::Or;
    let mut children = vec![Vec::new(); 8];
    children[5] = vec![7];
    children[7] = vec![3, 4];
    children[3] = vec![];
    children[4] = vec![];
    let g = Graph {
        kinds,
        children,
        mate_leaf: vec![false; 8],
    };
    let bounds = GraphSharedBounds::for_graph(&g);
    // Or node 7 has TWO graph children but the tree covers only one.
    let tree = CertTree::And {
        gid: 5,
        child: Box::new((
            7,
            CertTree::Or {
                gid: 7,
                children: vec![(3, CertTree::Empty)],
            },
        )),
    };
    assert!(!check_cert_tree(
        &g,
        &bounds,
        &tree,
        5,
        MateLen::from_plies(2),
        &[]
    ));
}
