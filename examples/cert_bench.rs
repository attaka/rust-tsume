//! Cycle 8 benchmark under the owner's measurement
//! protocol: per-graph wall time (median/P95/P99/max),
//! verdicts, visits, arena (memory proxy), cache hit
//! rate, validation counters. Modes: complete-graph SCC
//! oracle, Certified base (canonical-diff re-baseline),
//! Certified + differential validation, + no-exact,
//! and the combined best configuration.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

#[derive(Clone, Copy)]
struct Cfg {
    label: &'static str,
    mode: GMode,
    no_exact: bool,
    hd_gate: bool,
    diff: bool,
}

fn pct(sorted: &[u128], p: f64) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let i = ((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1);
    sorted[i.min(sorted.len() - 1)]
}

fn scan(name: &str, corpus: &[Graph], budget: u64, cfgs: &[Cfg]) {
    println!("=== {name} ({} graphs, budget {budget}) ===", corpus.len());
    for c in cfgs {
        let (mut fnc, mut fmc, mut unk) = (0u64, 0u64, 0u64);
        let (mut tv, mut ta, mut tamax) = (0u64, 0u64, 0usize);
        let (mut hits, mut news) = (0u64, 0u64);
        let (mut valid, mut checked, mut skipped, mut exact) = (0u64, 0u64, 0u64, 0u64);
        let mut times: Vec<u128> = Vec::with_capacity(corpus.len());
        for g in corpus {
            let truth = reference_solve(g)[0];
            let cfg = DfpnConfig { budget, stopgap: false, share: true };
            let mut solver = GraphDfpn::with_mode(g, cfg, c.mode);
            solver.set_cert_no_exact(c.no_exact);
            solver.set_cert_hd_gate(c.hd_gate);
            solver.set_cert_diff(c.diff);
            let t = Instant::now();
            let (v, visits) = solver.solve_root();
            times.push(t.elapsed().as_micros());
            tv += visits;
            ta += solver.arena_len() as u64;
            tamax = tamax.max(solver.arena_len());
            hits += solver.mat_hits;
            news += solver.mat_news;
            valid += solver.validations;
            checked += solver.entries_checked;
            skipped += solver.entries_skipped_diff;
            exact += solver.exact_solves;
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => fnc += 1,
                (GVerdict::Mate, None) => fmc += 1,
                (GVerdict::Unknown, _) => unk += 1,
                _ => {}
            }
        }
        times.sort_unstable();
        let hit_rate = if hits + news > 0 {
            hits as f64 / (hits + news) as f64
        } else {
            0.0
        };
        println!(
            "{:>16}: FN={fnc} FM={fmc} unk={unk} visits={tv} arena={ta} arena_max={tamax} hit={hit_rate:.3}",
            c.label
        );
        println!(
            "{:>16}  time_us med={} p95={} p99={} max={} | valid={valid} checked={checked} skipped={skipped} exact={exact}",
            "",
            pct(&times, 0.5),
            pct(&times, 0.95),
            pct(&times, 0.99),
            times.last().copied().unwrap_or(0)
        );
    }
}

fn main() {
    let cfgs = [
        Cfg { label: "oracle-scc", mode: GMode::SccConditioned, no_exact: false, hd_gate: false, diff: false },
        Cfg { label: "cert-base", mode: GMode::SccIncrCertified, no_exact: false, hd_gate: false, diff: false },
        Cfg { label: "cert-diff", mode: GMode::SccIncrCertified, no_exact: false, hd_gate: false, diff: true },
        Cfg { label: "cert-diff-noex", mode: GMode::SccIncrCertified, no_exact: true, hd_gate: false, diff: true },
        Cfg { label: "cert-best", mode: GMode::SccIncrCertified, no_exact: true, hd_gate: true, diff: true },
    ];
    let mut ghi = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi.push(gen_ghi_biased(seed, pad));
        }
    }
    scan("GHI family", &ghi, 50_000, &cfgs);
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    scan("cx mutations", &muts, 50_000, &cfgs);
    let mut rand = Vec::new();
    for seed in 0..500u64 {
        rand.push(gen_graph(seed, &GenConfig::shogi_like(14)));
    }
    scan("random n=14", &rand, 50_000, &cfgs);
    let mut dense = Vec::new();
    for seed in 0..30u64 {
        dense.push(gen_graph(seed, &GenConfig {
            nodes: 30, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    scan("dense n=30", &dense, 50_000, &cfgs);
}
