//! Cycle 9-3: three-way comparison (walk verifier vs DAG
//! verifier vs exact reference) + performance under the
//! Cycle 8 re-baseline conditions.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

fn pct(sorted: &[u128], p: f64) -> u128 {
    if sorted.is_empty() { return 0; }
    let i = ((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1);
    sorted[i.min(sorted.len() - 1)]
}

fn scan(name: &str, corpus: &[Graph]) {
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    let (mut o_unk, mut b_unk, mut d_unk) = (0u64, 0u64, 0u64);
    let (mut b_fn, mut b_fm, mut d_fn, mut d_fm, mut disagree) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut dag_cert, mut dag_fb, mut dag_us, mut dag_mx, mut dag_ov) = (0u64, 0u64, 0u128, 0usize, 0u64);
    let (mut ot, mut bt, mut dt) = (Vec::new(), Vec::new(), Vec::new());
    for g in corpus {
        let truth = reference_solve(g)[0];
        let t = Instant::now();
        let (ov, _) = GraphDfpn::with_mode(g, cfg, GMode::SccConditioned).solve_root();
        ot.push(t.elapsed().as_micros());
        let t = Instant::now();
        let (bv, _) = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified).solve_root();
        bt.push(t.elapsed().as_micros());
        let t = Instant::now();
        let mut ds = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
        ds.set_cert_dag(true);
        ds.set_cert_no_exact(true);
        ds.set_cert_hd_gate(true);
        let (dv, _) = ds.solve_root();
        dt.push(t.elapsed().as_micros());
        dag_cert += ds.dag_certified; dag_fb += ds.dag_fallback;
        dag_us += ds.dag_us; dag_mx = dag_mx.max(ds.dag_max_antichain); dag_ov += ds.dag_overflows;
        if ov == GVerdict::Unknown { o_unk += 1; }
        if bv == GVerdict::Unknown { b_unk += 1; }
        if dv == GVerdict::Unknown { d_unk += 1; }
        if bv != dv { disagree += 1; }
        match (bv, truth) {
            (GVerdict::NoMate, Some(_)) => b_fn += 1,
            (GVerdict::Mate, None) => b_fm += 1,
            _ => {}
        }
        match (dv, truth) {
            (GVerdict::NoMate, Some(_)) => d_fn += 1,
            (GVerdict::Mate, None) => d_fm += 1,
            _ => {}
        }
    }
    ot.sort_unstable(); bt.sort_unstable(); dt.sort_unstable();
    println!(
        "{name}: unk oracle={o_unk} walk={b_unk} dag={d_unk} | FN/FM walk={b_fn}/{b_fm} dag={d_fn}/{d_fm} disagree={disagree} | dag_certified={dag_cert} fallback={dag_fb} dag_ms={} max_antichain={dag_mx} overflows={dag_ov}",
        dag_us / 1000
    );
    println!(
        "   time us med/p95/max: oracle {}/{}  walk {}/{}  dag {}/{}",
        format!("{}/{}", pct(&ot, 0.5), pct(&ot, 0.95)),
        ot.last().copied().unwrap_or(0),
        format!("{}/{}", pct(&bt, 0.5), pct(&bt, 0.95)),
        bt.last().copied().unwrap_or(0),
        format!("{}/{}", pct(&dt, 0.5), pct(&dt, 0.95)),
        dt.last().copied().unwrap_or(0),
    );
}

fn main() {
    let mut ghi = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi.push(gen_ghi_biased(seed, pad));
        }
    }
    scan("GHI 800", &ghi);
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    scan("mutations 196", &muts);
    let mut rand = Vec::new();
    for seed in 0..500u64 {
        rand.push(gen_graph(seed, &GenConfig::shogi_like(14)));
    }
    scan("random n=14 500", &rand);
    let mut dense = Vec::new();
    for seed in 0..30u64 {
        dense.push(gen_graph(seed, &GenConfig {
            nodes: 30, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    scan("dense n=30 30", &dense);
}
