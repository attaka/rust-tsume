//! Three-line comparison harness (shared-API subset only,
//! compiles at 442c46e, Line A, Line B). Identical dev-band
//! corpora and budgets in every tree: GHI family 800,
//! counterexample mutations 196, random n=14 500, dense
//! n=30 (seeds 0..30, fwd 250 / back 900 / leaf 150).
//! Modes: walk, dag (whatever dag_certify means in this
//! tree). Reports per corpus: FN/FM vs reference, Unknown,
//! median/p95/max wall, cert_rec_calls, validations,
//! dag_certified/fallback, dag_us. Hold-out bands are NOT
//! used here.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

fn pct(v: &mut Vec<u128>, q: f64) -> u128 {
    v.sort_unstable();
    v[(((v.len() - 1) as f64) * q) as usize]
}

fn scan(label: &str, corpus: &[Graph]) {
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    for dag in [false, true] {
        let (mut fn_, mut fm, mut unk) = (0u32, 0u32, 0u32);
        let (mut times, mut crc, mut vals, mut dc, mut dfb, mut dus) =
            (Vec::new(), 0u64, 0u64, 0u64, 0u64, 0u128);
        for g in corpus {
            let truth = reference_solve(g)[0];
            let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
            if dag {
                s.set_cert_dag(true);
            }
            let t = Instant::now();
            let (v, _) = s.solve_root();
            times.push(t.elapsed().as_micros());
            crc += s.cert_rec_calls.get();
            vals += s.validations;
            dc += s.dag_certified;
            dfb += s.dag_fallback;
            dus += s.dag_us;
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => fn_ += 1,
                (GVerdict::Mate, None) => fm += 1,
                (GVerdict::Unknown, _) => unk += 1,
                _ => {}
            }
        }
        println!(
            "{label} {}: FN={fn_} FM={fm} unk={unk} med={} p95={} max={} cert_rec={crc} validations={vals} dag_cert={dc} dag_fb={dfb} dag_us={}",
            if dag { "dag " } else { "walk" },
            pct(&mut times.clone(), 0.5),
            pct(&mut times.clone(), 0.95),
            pct(&mut times, 1.0),
            dus / 1000
        );
    }
}

fn main() {
    let ghi: Vec<Graph> = (0..800u64).map(|s| gen_ghi_biased(s, 0)).collect();
    scan("GHI 800", &ghi);
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    scan("mutations 196", &muts);
    let rnd: Vec<Graph> = (0..500u64)
        .map(|s| gen_graph(s, &GenConfig::shogi_like(14)))
        .collect();
    scan("random n=14 500", &rnd);
    let dense_cfg = GenConfig {
        nodes: 30,
        alternating: true,
        forward_edge_permille: 250,
        back_edge_permille: 900,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    let dense: Vec<Graph> = (0..30u64).map(|s| gen_graph(s, &dense_cfg)).collect();
    scan("dense n=30 dev", &dense);
}
