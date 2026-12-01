//! Cycle 6: is naive incremental SCC conditioning sound on
//! partially expanded graphs? Compares SccIncremental
//! (discovered-subgraph SCCs, no invalidation on merges)
//! against the exact reference and the complete-graph
//! SccConditioned baseline.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, encode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn, GHI_COUNTEREXAMPLE,
};

fn verdict(g: &Graph, mode: GMode) -> GVerdict {
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: mode == GMode::Stopgap,
        share: true,
    };
    GraphDfpn::with_mode(g, cfg, mode).solve_root().0
}

fn scan(name: &str, corpus: &[Graph]) {
    let (mut fn_inc, mut fm_inc, mut fn_full, mut unk_inc) = (0u64, 0u64, 0u64, 0u64);
    let mut examples: Vec<String> = Vec::new();
    for g in corpus {
        let truth = reference_solve(g)[0];
        let vi = verdict(g, GMode::SccIncremental);
        match (vi, truth) {
            (GVerdict::NoMate, Some(_)) => {
                fn_inc += 1;
                if examples.len() < 3 {
                    examples.push(encode(g));
                }
            }
            (GVerdict::Mate, None) => fm_inc += 1,
            (GVerdict::Unknown, _) => unk_inc += 1,
            _ => {}
        }
        if verdict(g, GMode::SccConditioned) == GVerdict::NoMate && truth.is_some() {
            fn_full += 1;
        }
    }
    println!(
        "{name} (n={}): incremental false_nomate={fn_inc} false_mate={fm_inc} unknown={unk_inc}; full-graph scc false_nomate={fn_full}",
        corpus.len()
    );
    for e in examples {
        println!("  FN example: {e}");
    }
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
    scan("random sweep", &random_corpus);

    let mut ghi_corpus = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi_corpus.push(gen_ghi_biased(seed, pad));
        }
    }
    scan("biased GHI family", &ghi_corpus);

    let base = decode(GHI_COUNTEREXAMPLE);
    let mut mut_corpus = add_edge_mutations(&base);
    mut_corpus.extend(remove_edge_mutations(&base));
    scan("mutations", &mut_corpus);
}
