//! Cycle 7: invalidation strategies for incremental SCC
//! conditioning on partially expanded graphs. Compares the
//! naive variant against full-history caching (safety
//! baseline), drop-all on merge, per-node generations, and
//! certificate-based selective reuse. Metrics include
//! visits and arena size (memory proxy), per the owner's
//! requirement that Cycle 7 weigh compute and memory, not
//! only soundness.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve, remove_edge_mutations,
    DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn, GHI_COUNTEREXAMPLE,
};

const MODES: [(&str, GMode); 7] = [
    ("unsafe", GMode::Unsafe),
    ("naive-incr", GMode::SccIncremental),
    ("full-history", GMode::FullHistory),
    ("drop-all", GMode::SccIncrDropAll),
    ("generation", GMode::SccIncrGeneration),
    ("certified", GMode::SccIncrCertified),
    ("full-graph-scc", GMode::SccConditioned),
];

fn run(mode: GMode, g: &Graph) -> (GVerdict, u64, usize, u64, u64, u64) {
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: false,
        share: true,
    };
    let mut solver = GraphDfpn::with_mode(g, cfg, mode);
    let (v, visits) = solver.solve_root();
    (
        v,
        visits,
        solver.arena_len(),
        solver.merge_events,
        solver.invalidations,
        solver.resets,
    )
}

fn scan(name: &str, corpus: &[Graph]) {
    println!("=== {name} ({} graphs) ===", corpus.len());
    for (label, mode) in MODES {
        let (mut fnc, mut fmc, mut unk) = (0u64, 0u64, 0u64);
        let (mut tv, mut ta, mut tm, mut ti, mut tr) = (0u64, 0u64, 0u64, 0u64, 0u64);
        for g in corpus {
            let truth = reference_solve(g)[0];
            let (v, visits, arena, merges, inv, resets) = run(mode, g);
            tv += visits;
            ta += arena as u64;
            tm += merges;
            ti += inv;
            tr += resets;
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => fnc += 1,
                (GVerdict::Mate, None) => fmc += 1,
                (GVerdict::Unknown, _) => unk += 1,
                _ => {}
            }
        }
        println!(
            "{label:>15}: FN={fnc} FM={fmc} unknown={unk} visits={tv} arena={ta} merges={tm} invalidations={ti} resets={tr}"
        );
    }
}

fn main() {
    let gen_cfgs: Vec<GenConfig> = vec![
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 300,
            back_edge_permille: 0,
            mate_leaf_permille: 160,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 260,
            back_edge_permille: 120,
            mate_leaf_permille: 140,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: true,
            forward_edge_permille: 420,
            back_edge_permille: 160,
            mate_leaf_permille: 120,
            duplicate_edges: false,
        },
        GenConfig {
            nodes: 9,
            alternating: false,
            forward_edge_permille: 300,
            back_edge_permille: 150,
            mate_leaf_permille: 180,
            duplicate_edges: true,
        },
        GenConfig {
            nodes: 12,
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
