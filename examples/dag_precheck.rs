//! Cycle 9-2: pre-implementation measurement for DAG
//! certification. For the existing walk-based verifier,
//! measure: total walk steps (cert_rec calls), distinct
//! arena entries touched per validation round, leaf
//! outcome classification, and the fraction of
//! certifications that are walk-independent. The ratio
//! distinct/steps bounds the saving a bottom-up DAG
//! evaluation could achieve.

use rust_tsume::soundness::{
    gen_ghi_biased, gen_graph, DfpnConfig, GMode, GenConfig, GraphDfpn,
};

fn report(label: &str, s: &GraphDfpn) {
    let calls = s.cert_rec_calls.get();
    let distinct = s.walk_distinct_total.get();
    println!(
        "{label}: validations={} checked={} walk_calls={} distinct_touched={} share_potential={:.4} leaves genuine={} rep_walk={} rep_sig={} rep_fail={} certs_independent={}",
        s.validations,
        s.entries_checked,
        calls,
        distinct,
        if calls > 0 { 1.0 - distinct as f64 / calls as f64 } else { 0.0 },
        s.leaf_genuine.get(),
        s.leaf_rep_walk.get(),
        s.leaf_rep_sig.get(),
        s.leaf_rep_fail.get(),
        s.certs_independent.get(),
    );
}

fn main() {
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    for seed in [13u64, 17, 23] {
        let g = gen_graph(seed, &GenConfig {
            nodes: 30, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
        });
        let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
        let _ = s.solve_root();
        report(&format!("dense seed={seed}"), &s);
    }
    // GHI family aggregate (100 graphs).
    let g0 = gen_ghi_biased(0, 0);
    let mut agg = GraphDfpn::with_mode(&g0, cfg, GMode::SccIncrCertified);
    let _ = agg.solve_root();
    let mut tot = (
        agg.validations, agg.entries_checked, agg.cert_rec_calls.get(),
        agg.walk_distinct_total.get(), agg.leaf_genuine.get(), agg.leaf_rep_walk.get(),
        agg.leaf_rep_sig.get(), agg.leaf_rep_fail.get(), agg.certs_independent.get(),
    );
    for seed in 1..100u64 {
        let g = gen_ghi_biased(seed, (seed % 4) as usize);
        let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
        let _ = s.solve_root();
        tot.0 += s.validations; tot.1 += s.entries_checked;
        tot.2 += s.cert_rec_calls.get(); tot.3 += s.walk_distinct_total.get();
        tot.4 += s.leaf_genuine.get(); tot.5 += s.leaf_rep_walk.get();
        tot.6 += s.leaf_rep_sig.get(); tot.7 += s.leaf_rep_fail.get();
        tot.8 += s.certs_independent.get();
    }
    println!(
        "ghi x100: validations={} checked={} walk_calls={} distinct_touched={} share_potential={:.4} leaves genuine={} rep_walk={} rep_sig={} rep_fail={} certs_independent={}",
        tot.0, tot.1, tot.2, tot.3,
        if tot.2 > 0 { 1.0 - tot.3 as f64 / tot.2 as f64 } else { 0.0 },
        tot.4, tot.5, tot.6, tot.7, tot.8,
    );
}
