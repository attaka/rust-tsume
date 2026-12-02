//! Cycle 9 regression suite for the Req-set DAG verifier.
//! Rewritten after the Cycle 9 adversarial review (F1):
//! the original suite's graphs were all below the
//! 64-decided-entry engagement threshold, so its "DAG"
//! verdicts were walk verdicts. These tests therefore
//! (a) assert ENGAGEMENT (dag_certified + dag_fallback
//! > 0, dag_us > 0) wherever a DAG verdict is claimed,
//! using tiled constructions sized to engage, and
//! (b) keep the small-graph cases labeled as what they
//! are: walk/DAG agreement checks where the DAG may be
//! off. F2: cap-overflow and pop-cap fallback paths are
//! exercised via the test-only overrides.

use rust_tsume::oracle::{Graph, NodeKind};
use rust_tsume::soundness::{
    add_edge_mutations, decode, reference_solve, remove_edge_mutations, DfpnConfig, GMode,
    GVerdict, GraphDfpn, GHI_COUNTEREXAMPLE,
};

fn cfg() -> DfpnConfig {
    DfpnConfig { budget: 50_000, stopgap: false, share: true }
}

/// Tile `copies` disjoint copies of `gadget` under a new
/// And root AT INDEX 0 (the search root). The root is a
/// true Mate iff every copy is, and a true NoMate if any
/// copy is (And disproof needs one child).
fn tiled_and(gadget: &Graph, copies: usize) -> Graph {
    let n = gadget.kinds.len();
    let total = copies * n + 1;
    let mut kinds = Vec::with_capacity(total);
    let mut children: Vec<Vec<usize>> = Vec::with_capacity(total);
    let mut mate_leaf = Vec::with_capacity(total);
    kinds.push(NodeKind::And);
    children.push((0..copies).map(|c| 1 + c * n).collect());
    mate_leaf.push(false);
    for c in 0..copies {
        let off = 1 + c * n;
        for i in 0..n {
            kinds.push(gadget.kinds[i]);
            children.push(gadget.children[i].iter().map(|&x| x + off).collect());
            mate_leaf.push(gadget.mate_leaf[i]);
        }
    }
    Graph { kinds, children, mate_leaf }
}

/// Same tiling with an Or root at index 0: the root is
/// a true NoMate iff every copy is (Or disproof needs
/// all children disproved), which forces the search to
/// process every copy.
fn tiled_or(gadget: &Graph, copies: usize) -> Graph {
    let mut g = tiled_and(gadget, copies);
    g.kinds[0] = NodeKind::Or;
    g
}

fn dag_solve(g: &Graph) -> (GVerdict, u64, u64, u128, u64) {
    let mut s = GraphDfpn::with_mode(g, cfg(), GMode::SccIncrCertified);
    s.set_cert_dag(true);
    let (v, _) = s.solve_root();
    (v, s.dag_certified, s.dag_fallback, s.dag_us, s.dag_overflows)
}

fn walk_solve(g: &Graph) -> GVerdict {
    GraphDfpn::with_mode(g, cfg(), GMode::SccIncrCertified).solve_root().0
}

/// Engagement-sized GHI counterexample: the DAG must
/// actually run and certify, and the verdict is Mate.
#[test]
fn tiled_counterexample_engages_dag() {
    let gadget = decode(GHI_COUNTEREXAMPLE);
    let g = tiled_and(&gadget, 8);
    assert!(reference_solve(&g)[0].is_some(), "tiled root must be a true mate");
    let (v, cert, fb, us, _) = dag_solve(&g);
    assert!(us > 0 && cert + fb > 0, "DAG must engage on the tiled counterexample");
    assert_eq!(v, GVerdict::Mate);
    assert_eq!(walk_solve(&g), GVerdict::Mate);
}

/// Engagement-sized cyclic trap: copies of
/// 0(Or)->1(And)->{0, 2 mate} under an And root. No
/// finite derivation exists for any copy; the DAG must
/// never certify the root as Mate, and must agree with
/// the walk (NoMate).
#[test]
fn tiled_cycle_trap_engages_and_is_rejected() {
    // A longer cycle chain (3 Or/And pairs cycling back
    // to the copy root, with mate-leaf exits that never
    // cover an And's full child set): no finite
    // derivation exists. Verified against the reference.
    let gadget = decode("O>1;A>2,6;O>3;A>4,6;O>5;A>0,6;O!");
    assert!(reference_solve(&gadget)[0].is_none(), "chain trap must be a true no-mate");
    let g = tiled_or(&gadget, 20);
    let (v, cert, fb, us, _) = dag_solve(&g);
    assert!(us > 0 && cert + fb > 0, "DAG must engage on the tiled cycle trap");
    assert_ne!(v, GVerdict::Mate);
    assert_eq!(v, walk_solve(&g));
}

/// F2: antichain-cap overflow degrades to the walk, never
/// to acceptance. With cap=0 the tiled counterexample
/// must overflow and still return the walk's verdict.
#[test]
fn antichain_overflow_falls_back_safely() {
    let gadget = decode(GHI_COUNTEREXAMPLE);
    let g = tiled_and(&gadget, 8);
    let mut s = GraphDfpn::with_mode(&g, cfg(), GMode::SccIncrCertified);
    s.set_cert_dag(true);
    s.set_dag_cap_override(0);
    let (v, _) = s.solve_root();
    assert!(s.dag_overflows > 0, "cap=0 must force overflows on this corpus");
    assert_eq!(v, GVerdict::Mate);
}

/// F2: worklist pop-cap non-convergence falls back to
/// the walk for every target.
#[test]
fn pop_cap_falls_back_safely() {
    let gadget = decode(GHI_COUNTEREXAMPLE);
    let g = tiled_and(&gadget, 8);
    let mut s = GraphDfpn::with_mode(&g, cfg(), GMode::SccIncrCertified);
    s.set_cert_dag(true);
    s.set_dag_pop_cap_override(1);
    let (v, _) = s.solve_root();
    assert_eq!(v, GVerdict::Mate);
}

/// Small-graph agreement checks (the DAG may be below
/// its engagement threshold here; these assert the two
/// verifiers never disagree, which is the property the
/// pre-F1 suite actually measured).
#[test]
fn small_graphs_agree() {
    for enc in [
        "O>1;A>0,2;O!",
        "O>0,1;A>2;O!",
        "O>1,2;A>3,4;A>5,6;O>7,8,0;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
        GHI_COUNTEREXAMPLE,
    ] {
        let g = decode(enc);
        let (dag, _, _, _, _) = dag_solve(&g);
        assert_eq!(dag, walk_solve(g_ref(&g)), "agreement on {enc}");
    }
    fn g_ref(g: &Graph) -> &Graph { g }
}

/// Transitive dependency changes at engagement size:
/// single-edge mutations of the TILED counterexample —
/// the DAG and the walk must agree on every one, with
/// no false verdict against the exact reference.
#[test]
fn tiled_mutations_agree() {
    let gadget = decode(GHI_COUNTEREXAMPLE);
    let base = tiled_and(&gadget, 8);
    let root = 0;
    let mut corpus = add_edge_mutations(&base);
    corpus.extend(remove_edge_mutations(&base));
    let mut engaged = 0u32;
    for g in &corpus {
        let truth = reference_solve(g)[root];
        let (dag, cert, fb, _, _) = dag_solve(g);
        if cert + fb > 0 {
            engaged += 1;
        }
        assert_eq!(dag, walk_solve(g), "DAG/walk disagreement on a tiled mutation");
        match (dag, truth) {
            (GVerdict::NoMate, Some(_)) | (GVerdict::Mate, None) => {
                panic!("false DAG verdict on a tiled mutation")
            }
            _ => {}
        }
    }
    assert!(engaged > 50, "most tiled mutations must engage the DAG: {engaged}");
}
