//! Cycle 5: does the production stopgap survive *stale*
//! history-dependence flags (GHI.md section 3 residual
//! risk)? Compares Stopgap vs StaleStopgap on the standard
//! corpora, counting false verdicts of each.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve, remove_edge_mutations,
    DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn, GHI_COUNTEREXAMPLE,
};

fn tally(name: &str, corpus: &[Graph], mode: GMode) {
    let (mut fm, mut fn_, mut ok, mut unk) = (0u64, 0u64, 0u64, 0u64);
    for g in corpus {
        let truth = reference_solve(g)[0];
        let cfg = DfpnConfig {
            budget: 50_000,
            stopgap: true,
            share: true,
        };
        let (v, _) = GraphDfpn::with_mode(g, cfg, mode).solve_root();
        match (v, truth) {
            (GVerdict::Mate, None) => fm += 1,
            (GVerdict::NoMate, Some(_)) => fn_ += 1,
            (GVerdict::Unknown, _) => unk += 1,
            _ => ok += 1,
        }
    }
    println!(
        "{name} {mode:?}: false_mate={fm} false_nomate={fn_} decided_ok={ok} unknown={unk} (n={})",
        corpus.len()
    );
}

fn main() {
    let nodes = 9;
    let gen_cfgs: Vec<GenConfig> = vec![
        GenConfig {
            nodes,
            alternating: true,
            forward_edge_permille: 300,
            back_edge_permille: 0,
            mate_leaf_permille: 160,
            duplicate_edges: false,
        },
        GenConfig {
            nodes,
            alternating: true,
            forward_edge_permille: 260,
            back_edge_permille: 120,
            mate_leaf_permille: 140,
            duplicate_edges: false,
        },
        GenConfig {
            nodes,
            alternating: true,
            forward_edge_permille: 420,
            back_edge_permille: 160,
            mate_leaf_permille: 120,
            duplicate_edges: false,
        },
        GenConfig {
            nodes,
            alternating: false,
            forward_edge_permille: 300,
            back_edge_permille: 150,
            mate_leaf_permille: 180,
            duplicate_edges: true,
        },
        GenConfig {
            nodes: nodes + 3,
            alternating: true,
            forward_edge_permille: 200,
            back_edge_permille: 300,
            mate_leaf_permille: 100,
            duplicate_edges: false,
        },
    ];
    let mut random_corpus = Vec::new();
    for cfg in &gen_cfgs {
        for seed in 0..300u64 {
            random_corpus.push(gen_graph(seed, cfg));
        }
    }
    let mut ghi_corpus = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi_corpus.push(gen_ghi_biased(seed, pad));
        }
    }
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut mut_corpus = add_edge_mutations(&base);
    mut_corpus.extend(remove_edge_mutations(&base));

    for (name, corpus) in [
        ("random", &random_corpus),
        ("ghi-family", &ghi_corpus),
        ("mutations", &mut_corpus),
    ] {
        tally(name, corpus, GMode::Stopgap);
        tally(name, corpus, GMode::StaleStopgap);
    }
}
