//! Cycle 8 follow-up: the decisive corpus for the
//! entry-point hypothesis (C8-H1) — the GHI family, whose
//! pollution topology random corpora lack — plus the
//! missing n=60 full-history line from the interrupted run.
use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    gen_ghi_biased, gen_graph, reference_solve, DfpnConfig, GMode, GVerdict, GenConfig,
    GraphDfpn,
};

fn run(mode: GMode, bound: usize, g: &Graph) -> (GVerdict, u64, usize) {
    let cfg = DfpnConfig { budget: 200_000, stopgap: false, share: true };
    let mut solver = GraphDfpn::with_mode(g, cfg, mode);
    if bound > 0 {
        solver.set_sig_bound(bound);
    }
    let (v, visits) = solver.solve_root();
    (v, visits, solver.arena_len())
}

fn scan(name: &str, corpus: &[Graph], modes: &[(&str, GMode, usize)]) {
    println!("=== {name} ({}) ===", corpus.len());
    for (label, mode, bound) in modes {
        let (mut fnc, mut fmc, mut unk) = (0u64, 0u64, 0u64);
        let (mut tv, mut ta) = (0u64, 0u64);
        for g in corpus {
            let truth = reference_solve(g)[0];
            let (v, visits, arena) = run(*mode, *bound, g);
            tv += visits;
            ta += arena as u64;
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => fnc += 1,
                (GVerdict::Mate, None) => fmc += 1,
                (GVerdict::Unknown, _) => unk += 1,
                _ => {}
            }
        }
        println!("{label:>15}: FN={fnc} FM={fmc} unknown={unk} visits={tv} arena={ta}");
    }
}

fn main() {
    let mut ghi = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi.push(gen_ghi_biased(seed, pad));
        }
    }
    scan("GHI family", &ghi, &[
        ("scc-unbounded", GMode::SccConditioned, 0),
        ("entry-point", GMode::SccEntryPoint, 0),
        ("scc-bound2", GMode::SccConditioned, 2),
        ("full-history", GMode::FullHistory, 0),
    ]);
    let mut big60 = Vec::new();
    for seed in 0..100u64 {
        big60.push(gen_graph(seed, &GenConfig {
            nodes: 60, alternating: true, forward_edge_permille: 250,
            back_edge_permille: 500, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    scan("large-SCC n=60", &big60, &[("full-history", GMode::FullHistory, 0)]);
}
