//! Rev9: two-cluster antichain-growth attempt.
//! Root (And) joins two independent cyclic clusters plus
//! a long decided chain (threshold filler). Each cluster
//! is a copy of the GHI counterexample (its entries carry
//! multi-set requirement antichains); the cross product
//! at the root's "all" combination is where CAP/CROSS_CAP
//! would fire if anywhere. Reports overflow counters and
//! walk-vs-dag verdict agreement.

use rust_tsume::oracle::{Graph, NodeKind};
use rust_tsume::soundness::{
    decode, reference_solve, DfpnConfig, GMode, GVerdict, GraphDfpn, GHI_COUNTEREXAMPLE,
};

fn build() -> Graph {
    let cx = decode(GHI_COUNTEREXAMPLE);
    let n = cx.kinds.len();
    let chain_len = 90usize;
    let total = 1 + 2 * n + chain_len + 1;
    let mut kinds = vec![NodeKind::Or; total];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); total];
    let mut mate_leaf = vec![false; total];
    // Root 0: And over [cluster1 root, cluster2 root, chain head].
    kinds[0] = NodeKind::And;
    let c1 = 1usize;
    let c2 = 1 + n;
    let chain = 1 + 2 * n;
    children[0] = vec![c1, c2, chain];
    for (ci, off) in [(0usize, c1), (1usize, c2)] {
        let _ = ci;
        for i in 0..n {
            kinds[off + i] = cx.kinds[i];
            mate_leaf[off + i] = cx.mate_leaf[i];
            children[off + i] = cx.children[i].iter().map(|&x| x + off).collect();
        }
    }
    // Alternating chain ending in a mate leaf (all decided).
    for i in 0..chain_len {
        let v = chain + i;
        kinds[v] = if i % 2 == 0 { NodeKind::Or } else { NodeKind::And };
        children[v] = vec![v + 1];
    }
    let last = chain + chain_len;
    kinds[last] = NodeKind::And;
    mate_leaf[last] = true;
    Graph { kinds, children, mate_leaf }
}

fn main() {
    let g = build();
    let truth = reference_solve(&g)[0];
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    let (wv, _) = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified).solve_root();
    let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
    s.set_cert_dag(true);
    s.set_cert_no_exact(true);
    let (dv, _) = s.solve_root();
    println!(
        "truth={truth:?} walk={wv:?} dag={dv:?} engaged={} dag_certified={} overflows={} max_antichain={} arena={}",
        s.dag_us > 0,
        s.dag_certified,
        s.dag_overflows,
        s.dag_max_antichain,
        s.arena_len()
    );
    let false_v = matches!(
        (dv, truth),
        (GVerdict::Mate, None) | (GVerdict::NoMate, Some(_))
    );
    println!("agree={} false={}", dv == wv, false_v);
}
