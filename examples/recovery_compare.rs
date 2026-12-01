//! Cycle 3: disproof-recovery strategy comparison.
//!
//! For each corpus graph and each strategy (GMode), run the
//! graph df-pn model and tally verdicts against the exact
//! reference. The headline numbers are false verdicts (must
//! be zero for a sound strategy) and the NoMate confirmation
//! rate among truly-NoMate roots (the stopgap baseline loses
//! ~68% of these on cyclic corpora).

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve, remove_edge_mutations,
    DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn, GHI_COUNTEREXAMPLE,
};

#[derive(Default, Clone, Copy)]
struct Tally {
    graphs: u64,
    true_mate: u64,
    true_nomate: u64,
    mate_confirmed: u64,
    nomate_confirmed: u64,
    false_mate: u64,
    false_nomate: u64,
    unknown_on_mate: u64,
    unknown_on_nomate: u64,
    visits: u64,
}

fn run(corpus: &[Graph], mode: GMode) -> Tally {
    let mut t = Tally::default();
    for g in corpus {
        t.graphs += 1;
        let truth = reference_solve(g)[0];
        match truth {
            Some(_) => t.true_mate += 1,
            None => t.true_nomate += 1,
        }
        let cfg = DfpnConfig {
            budget: 50_000,
            stopgap: mode == GMode::Stopgap,
            share: true,
        };
        let mut solver = GraphDfpn::with_mode(g, cfg, mode);
        let (verdict, visits) = solver.solve_root();
        t.visits += visits;
        match (verdict, truth) {
            (GVerdict::Mate, Some(_)) => t.mate_confirmed += 1,
            (GVerdict::Mate, None) => t.false_mate += 1,
            (GVerdict::NoMate, None) => t.nomate_confirmed += 1,
            (GVerdict::NoMate, Some(_)) => t.false_nomate += 1,
            (GVerdict::Unknown, Some(_)) => t.unknown_on_mate += 1,
            (GVerdict::Unknown, None) => t.unknown_on_nomate += 1,
        }
    }
    t
}

fn report(name: &str, corpus: &[Graph]) {
    println!("== corpus {name}: {} graphs ==", corpus.len());
    for mode in [
        GMode::Stopgap,
        GMode::Unsafe,
        GMode::Pessimistic,
        GMode::SccConditioned,
    ] {
        let t = run(corpus, mode);
        let pct = |a: u64, b: u64| {
            if b == 0 {
                100.0
            } else {
                100.0 * a as f64 / b as f64
            }
        };
        println!(
            "{mode:?}: mate {}/{} ({:.1}%), nomate {}/{} ({:.1}%), FALSE mate={} nomate={}, unknown(mate={}, nomate={}), visits={}",
            t.mate_confirmed,
            t.true_mate,
            pct(t.mate_confirmed, t.true_mate),
            t.nomate_confirmed,
            t.true_nomate,
            pct(t.nomate_confirmed, t.true_nomate),
            t.false_mate,
            t.false_nomate,
            t.unknown_on_mate,
            t.unknown_on_nomate,
            t.visits,
        );
    }
}

fn main() {
    // Random sweep: same five generator configs as the
    // soundness hunt, 300 seeds each.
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
    report("random sweep (5 configs x 300 seeds)", &random_corpus);

    let mut ghi_corpus = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi_corpus.push(gen_ghi_biased(seed, pad));
        }
    }
    report("biased GHI family (4 pads x 200 seeds)", &ghi_corpus);

    let base = decode(GHI_COUNTEREXAMPLE);
    let mut mut_corpus = add_edge_mutations(&base);
    mut_corpus.extend(remove_edge_mutations(&base));
    report("mutations of the GHI counterexample", &mut_corpus);
}
