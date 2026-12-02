//! N1 experiment: single-Req certified disproof persistence vs the
//! baseline graph_model, on a shared-bounds ladder workload.
//! See docs/research/muse/N1_DESIGN.md section 7 for the protocol
//! and the pre-registered success criteria S1-S3.

use rust_tsume::oracle::Graph;
use rust_tsume::shortest::graph_model::{
    solve_graph_within, GraphSharedBounds, GraphVerdict,
};
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, mate_within, reference_solve,
    remove_edge_mutations, GenConfig, GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

#[derive(Default, Clone, Copy)]
struct Agg {
    queries: u64,
    fn_: u64,
    fm: u64,
    unk: u64,
    visits: u64,
    repairs: u64,
    hits: u64,
    conv: u64,
    intra: u64,
    inter: u64,
    extract_nodes: u64,
    check_nodes: u64,
    find_calls: u64,
    find_scanned: u64,
    stored: u64,
    cert_words: usize,
    ms: u128,
}

fn run_once(graphs: &[Graph], roots_wanted: usize, certs_on: bool) -> Agg {
    let mut agg = Agg::default();
    for g in graphs {
        let truth = reference_solve(g);
        let n = g.kinds.len();
        let mut roots = vec![0usize];
        for r in 1..n {
            if roots.len() >= roots_wanted {
                break;
            }
            if r % 3 == 0 {
                roots.push(r);
            }
        }
        let mut bounds = GraphSharedBounds::for_graph(g);
        bounds.set_certs_enabled(certs_on);
        // Minimization-style ladder: depths descending, shared bounds.
        for &root in &roots {
            for &d in &[55u32, 34, 21, 13, 8, 5, 3] {
                if d as usize > 2 * n + 2 {
                    continue;
                }
                let out = solve_graph_within(g, root, d, &mut bounds, 50_000);
                agg.queries += 1;
                agg.visits += out.visits;
                agg.repairs += out.ghi_repairs;
                agg.hits += out.cert_hits;
                agg.conv += out.cert_conversions;
                agg.intra += out.intra_hits;
                agg.inter += out.inter_hits;
                agg.extract_nodes += out.extract_nodes;
                agg.check_nodes += out.check_nodes;
                agg.find_calls += out.find_calls;
                agg.find_scanned += out.find_scanned;
                agg.stored += out.certs_stored as u64;
                match out.verdict {
                    GraphVerdict::Proven(p) => match truth[root] {
                        None => agg.fm += 1,
                        Some(dist) => {
                            if dist > p || !mate_within(g, root, d) {
                                agg.fm += 1;
                            }
                        }
                    },
                    GraphVerdict::DisprovenWithin { .. } => {
                        if mate_within(g, root, d) {
                            agg.fn_ += 1;
                        }
                    }
                    GraphVerdict::Unknown => agg.unk += 1,
                }
            }
        }
        agg.cert_words += bounds.cert_words();
    }
    agg
}

fn run_corpus(name: &str, graphs: &[Graph], roots_wanted: usize, certs_on: bool) -> Agg {
    // Counters are deterministic across repetitions; wall time is the
    // median of 3 runs (S4 accounting, N1_DESIGN.md section 6c).
    let mut times = Vec::new();
    let mut agg = Agg::default();
    for rep in 0..3 {
        let t0 = Instant::now();
        let a = run_once(graphs, roots_wanted, certs_on);
        times.push(t0.elapsed().as_millis());
        if rep == 0 {
            agg = a;
        }
    }
    times.sort_unstable();
    agg.ms = times[1];
    println!(
        "{name} certs={certs_on}: queries={} FN={} FM={} unk={} visits={} repairs={} hits={} conv={} intra={} inter={} extract={} check={} find_calls={} find_scanned={} stored={} cert_words={} ms_med={}",
        agg.queries, agg.fn_, agg.fm, agg.unk, agg.visits, agg.repairs, agg.hits, agg.conv,
        agg.intra, agg.inter, agg.extract_nodes, agg.check_nodes, agg.find_calls,
        agg.find_scanned, agg.stored, agg.cert_words, agg.ms
    );
    agg
}

fn dense_cfg(n: usize) -> GenConfig {
    GenConfig {
        nodes: n,
        alternating: true,
        forward_edge_permille: 300,
        back_edge_permille: 800,
        mate_leaf_permille: 100,
        duplicate_edges: false,
    }
}

fn main() {
    let mut tot_b = Agg::default();
    let mut tot_n = Agg::default();
    let mut run = |name: &str, graphs: &[Graph], roots: usize, tb: &mut Agg, tn: &mut Agg| {
        let b = run_corpus(name, graphs, roots, false);
        let n1 = run_corpus(name, graphs, roots, true);
        tb.queries += b.queries;
        tb.visits += b.visits;
        tb.repairs += b.repairs;
        tb.fn_ += b.fn_;
        tb.fm += b.fm;
        tb.unk += b.unk;
        tb.ms += b.ms;
        tn.queries += n1.queries;
        tn.visits += n1.visits;
        tn.repairs += n1.repairs;
        tn.fn_ += n1.fn_;
        tn.fm += n1.fm;
        tn.unk += n1.unk;
        tn.ms += n1.ms;
        tn.hits += n1.hits;
        tn.conv += n1.conv;
        tn.intra += n1.intra;
        tn.inter += n1.inter;
        tn.extract_nodes += n1.extract_nodes;
        tn.check_nodes += n1.check_nodes;
        tn.find_calls += n1.find_calls;
        tn.find_scanned += n1.find_scanned;
        tn.stored += n1.stored;
        tn.cert_words += n1.cert_words;
    };

    // GHI family
    let mut ghi = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi.push(gen_ghi_biased(seed, pad));
        }
    }
    run("ghi800", &ghi, 1, &mut tot_b, &mut tot_n);

    // Mutations of the counterexample
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    run("mutations196", &muts, 1, &mut tot_b, &mut tot_n);

    // Random shogi-like n=14 (dev band)
    let rand14: Vec<Graph> = (0..200u64)
        .map(|s| gen_graph(s, &GenConfig::shogi_like(14)))
        .collect();
    run("random14-dev", &rand14, 2, &mut tot_b, &mut tot_n);

    // Dense n=30 (dev band)
    let dense30: Vec<Graph> = (0..30u64).map(|s| gen_graph(s, &dense_cfg(30))).collect();
    run("dense30-dev", &dense30, 1, &mut tot_b, &mut tot_n);

    // HOLD-OUT band (never used in development)
    let ho14: Vec<Graph> = (700_000..700_100u64)
        .map(|s| gen_graph(s, &GenConfig::shogi_like(14)))
        .collect();
    run("random14-HOLDOUT", &ho14, 2, &mut tot_b, &mut tot_n);
    let ho20: Vec<Graph> = (700_000..700_050u64)
        .map(|s| gen_graph(s, &GenConfig::shogi_like(20)))
        .collect();
    run("random20-HOLDOUT", &ho20, 1, &mut tot_b, &mut tot_n);
    let hod30: Vec<Graph> = (700_000..700_015u64)
        .map(|s| gen_graph(s, &dense_cfg(30)))
        .collect();
    run("dense30-HOLDOUT", &hod30, 1, &mut tot_b, &mut tot_n);

    println!(
        "TOTAL baseline: queries={} FN={} FM={} unk={} visits={} repairs={}",
        tot_b.queries, tot_b.fn_, tot_b.fm, tot_b.unk, tot_b.visits, tot_b.repairs
    );
    println!(
        "TOTAL n1      : queries={} FN={} FM={} unk={} visits={} repairs={} hits={} conv={} intra={} inter={} extract={} check={} find_calls={} find_scanned={} stored={} cert_words={}",
        tot_n.queries, tot_n.fn_, tot_n.fm, tot_n.unk, tot_n.visits, tot_n.repairs, tot_n.hits,
        tot_n.conv, tot_n.intra, tot_n.inter, tot_n.extract_nodes, tot_n.check_nodes,
        tot_n.find_calls, tot_n.find_scanned, tot_n.stored, tot_n.cert_words
    );
    println!(
        "S4 net: total ms baseline={} n1={} ({:+.1}%), visits {:+.1}% -> {}",
        tot_b.ms,
        tot_n.ms,
        100.0 * (tot_n.ms as f64 - tot_b.ms as f64) / tot_b.ms.max(1) as f64,
        100.0 * (tot_n.visits as f64 - tot_b.visits as f64) / tot_b.visits.max(1) as f64,
        if tot_n.ms <= tot_b.ms && tot_n.visits <= tot_b.visits {
            "S4 PASS"
        } else {
            "S4 FAIL"
        }
    );
    if tot_b.repairs > 0 {
        println!(
            "repairs change: {:+.1}%",
            100.0 * (tot_n.repairs as f64 - tot_b.repairs as f64) / tot_b.repairs as f64
        );
    }
    if tot_b.visits > 0 {
        println!(
            "visits change: {:+.1}%",
            100.0 * (tot_n.visits as f64 - tot_b.visits as f64) / tot_b.visits as f64
        );
    }
}
