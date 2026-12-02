//! Cycle 8 re-baseline (owner directive item 2): ALL modes
//! under identical conditions AFTER the F15 canonical
//! diff fix. Pre-fix numbers live in E7/E8-partial and
//! must not be mixed with these. Metrics per mode/corpus:
//! verdicts vs the exact reference, visits, arena,
//! cache hit rate, per-graph wall time median/P95/P99/max.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

fn pct(sorted: &[u128], p: f64) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let i = ((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1);
    sorted[i.min(sorted.len() - 1)]
}

fn scan(name: &str, corpus: &[Graph], modes: &[(GMode, &str, u8)]) {
    println!("=== {name} ({}) ===", corpus.len());
    for (mode, label, variant) in modes {
        let (mut fnc, mut fmc, mut unk) = (0u64, 0u64, 0u64);
        let (mut tv, mut ta, mut hits, mut news) = (0u64, 0u64, 0u64, 0u64);
        let mut times: Vec<u128> = Vec::with_capacity(corpus.len());
        for g in corpus {
            let truth = reference_solve(g)[0];
            let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
            let mut s = GraphDfpn::with_mode(g, cfg, *mode);
            if *variant == 1 {
                s.set_cert_diff(true);
                s.set_cert_no_exact(true);
                s.set_cert_hd_gate(true);
            }
            let t = Instant::now();
            let (v, visits) = s.solve_root();
            times.push(t.elapsed().as_micros());
            tv += visits;
            ta += s.arena_len() as u64;
            hits += s.mat_hits;
            news += s.mat_news;
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => fnc += 1,
                (GVerdict::Mate, None) => fmc += 1,
                (GVerdict::Unknown, _) => unk += 1,
                _ => {}
            }
        }
        times.sort_unstable();
        let hr = if hits + news > 0 { hits as f64 / (hits + news) as f64 } else { 0.0 };
        println!(
            "{label:>18}: FN={fnc} FM={fmc} unk={unk} visits={tv} arena={ta} hit={hr:.3} med={} p95={} p99={} max={} us",
            pct(&times, 0.5), pct(&times, 0.95), pct(&times, 0.99), times.last().copied().unwrap_or(0)
        );
    }
}

fn main() {
    let modes: Vec<(GMode, &str, u8)> = vec![
        (GMode::Unsafe, "unsafe", 0),
        (GMode::Stopgap, "stopgap", 0),
        (GMode::FullHistory, "full-history", 0),
        (GMode::SccConditioned, "oracle-scc", 0),
        (GMode::SccIncremental, "naive-incr", 0),
        (GMode::SccIncrDropAll, "dropall", 0),
        (GMode::SccIncrGeneration, "generation", 0),
        (GMode::SccIncrCertified, "cert-base", 0),
        (GMode::SccIncrCertified, "cert-best", 1),
    ];
    let mut ghi = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi.push(gen_ghi_biased(seed, pad));
        }
    }
    scan("GHI family", &ghi, &modes);
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    scan("cx mutations", &muts, &modes);
    let mut rand = Vec::new();
    for seed in 0..500u64 {
        rand.push(gen_graph(seed, &GenConfig::shogi_like(14)));
    }
    scan("random n=14", &rand, &modes);
    let mut dense = Vec::new();
    for seed in 0..30u64 {
        dense.push(gen_graph(seed, &GenConfig {
            nodes: 30, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    scan("dense n=30", &dense, &modes);
}
