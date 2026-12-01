//! Cycle 8: history-signature compression study.
//! Corpora with large SCCs (dense back edges) plus the GHI
//! family as a small-SCC control. Modes: unbounded SCC
//! signatures, bounded signatures with full-history
//! fallback (k = 2, 4, 8), entry-point-only signatures,
//! and full-history keys.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    gen_ghi_biased, gen_graph, reference_solve, tarjan_scc, DfpnConfig, GMode, GVerdict,
    GenConfig, GraphDfpn,
};

fn max_scc(g: &Graph) -> usize {
    let scc = tarjan_scc(g);
    let mut counts = std::collections::HashMap::new();
    for &c in &scc {
        *counts.entry(c).or_insert(0usize) += 1;
    }
    counts.values().copied().max().unwrap_or(0)
}

fn run(mode: GMode, bound: usize, g: &Graph) -> (GVerdict, u64, usize, usize, f64) {
    let cfg = DfpnConfig { budget: 200_000, stopgap: false, share: true };
    let mut solver = GraphDfpn::with_mode(g, cfg, mode);
    if bound > 0 {
        solver.set_sig_bound(bound);
    }
    let (v, visits) = solver.solve_root();
    let mean = if solver.sig_count > 0 {
        solver.sig_total as f64 / solver.sig_count as f64
    } else {
        0.0
    };
    (v, visits, solver.arena_len(), solver.sig_max, mean)
}

fn scan(name: &str, corpus: &[Graph]) {
    let maxscc = corpus.iter().map(max_scc).max().unwrap_or(0);
    let meanscc = corpus.iter().map(max_scc).sum::<usize>() as f64 / corpus.len() as f64;
    println!("=== {name} ({} graphs, max SCC {maxscc}, mean max-SCC {meanscc:.1}) ===", corpus.len());
    for (label, mode, bound) in [
        ("scc-unbounded", GMode::SccConditioned, 0usize),
        ("scc-bound2", GMode::SccConditioned, 2),
        ("scc-bound4", GMode::SccConditioned, 4),
        ("scc-bound8", GMode::SccConditioned, 8),
        ("entry-point", GMode::SccEntryPoint, 0),
        ("full-history", GMode::FullHistory, 0),
    ] {
        let (mut fnc, mut fmc, mut unk) = (0u64, 0u64, 0u64);
        let (mut tv, mut ta, mut tmax) = (0u64, 0u64, 0usize);
        let mut tmean = 0f64;
        for g in corpus {
            let truth = reference_solve(g)[0];
            let (v, visits, arena, smax, smean) = run(mode, bound, g);
            tv += visits;
            ta += arena as u64;
            tmax = tmax.max(smax);
            tmean += smean;
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => fnc += 1,
                (GVerdict::Mate, None) => fmc += 1,
                (GVerdict::Unknown, _) => unk += 1,
                _ => {}
            }
        }
        println!(
            "{label:>15}: FN={fnc} FM={fmc} unknown={unk} visits={tv} arena={ta} sig_max={tmax} sig_mean={:.2}",
            tmean / corpus.len() as f64
        );
    }
}

fn main() {
    // Giant-SCC corpora: dense back edges.
    let mut big30 = Vec::new();
    for seed in 0..200u64 {
        big30.push(gen_graph(seed, &GenConfig {
            nodes: 30, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 500, mate_leaf_permille: 120, duplicate_edges: false,
        }));
    }
    scan("large-SCC n=30", &big30);

    let mut big60 = Vec::new();
    for seed in 0..100u64 {
        big60.push(gen_graph(seed, &GenConfig {
            nodes: 60, alternating: true, forward_edge_permille: 250,
            back_edge_permille: 500, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    scan("large-SCC n=60", &big60);

    // Small-SCC control: GHI family (SCC size 4).
    let mut ghi = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi.push(gen_ghi_biased(seed, pad));
        }
    }
    scan("GHI family (small SCC)", &ghi);
}
