//! Cycle 8: certification cost study. The Cycle 7 review
//! found Certified matches the oracle in visits/arena but
//! is ~9.3x slower in wall-clock at n=30 density, due to
//! per-merge exact solves and full-arena validation walks.
//! Variants: drop the exact solve (C8-H4), gate validation
//! on history dependence (C8-H5), gate SCC refresh on
//! cycle closure (C8-H6), and all combined. Metrics:
//! verdicts, visits, arena, wall time, validation counts.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

struct Flags {
    label: &'static str,
    no_exact: bool,
    hd_gate: bool,
    local_scc: bool,
}

fn run(flags: &Flags, g: &Graph, budget: u64) -> (GVerdict, u64, usize, u128, [u64; 5]) {
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut solver = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
    solver.set_cert_no_exact(flags.no_exact);
    solver.set_cert_hd_gate(flags.hd_gate);
    solver.set_local_scc(flags.local_scc);
    let t = Instant::now();
    let (v, visits) = solver.solve_root();
    let ms = t.elapsed().as_millis();
    (
        v,
        visits,
        solver.arena_len(),
        ms,
        [
            solver.validations,
            solver.entries_checked,
            solver.exact_solves,
            solver.refresh_full,
            solver.refresh_skipped,
        ],
    )
}

fn scan(name: &str, corpus: &[Graph], budget: u64, variants: &[Flags]) {
    println!("=== {name} ({} graphs, budget {budget}) ===", corpus.len());
    for f in variants {
        let (mut fnc, mut fmc, mut unk) = (0u64, 0u64, 0u64);
        let (mut tv, mut ta, mut tms) = (0u64, 0u64, 0u128);
        let mut tc = [0u64; 5];
        for g in corpus {
            let truth = reference_solve(g)[0];
            let (v, visits, arena, ms, c) = run(f, g, budget);
            tv += visits;
            ta += arena as u64;
            tms += ms;
            for i in 0..5 {
                tc[i] += c[i];
            }
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => fnc += 1,
                (GVerdict::Mate, None) => fmc += 1,
                (GVerdict::Unknown, _) => unk += 1,
                _ => {}
            }
        }
        println!(
            "{:>12}: FN={fnc} FM={fmc} unk={unk} visits={tv} arena={ta} wall={tms}ms valid={} checked={} exact={} refresh={} skipped={}",
            f.label, tc[0], tc[1], tc[2], tc[3], tc[4]
        );
    }
}

fn main() {
    let variants = [
        Flags { label: "base", no_exact: false, hd_gate: false, local_scc: false },
        Flags { label: "no-exact", no_exact: true, hd_gate: false, local_scc: false },
        Flags { label: "hd-gate", no_exact: false, hd_gate: true, local_scc: false },
        Flags { label: "local-scc", no_exact: false, hd_gate: false, local_scc: true },
        Flags { label: "combined", no_exact: true, hd_gate: true, local_scc: true },
    ];
    // Structured corpora.
    let mut ghi = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            ghi.push(gen_ghi_biased(seed, pad));
        }
    }
    scan("GHI family", &ghi, 50_000, &variants);
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    scan("cx mutations", &muts, 50_000, &variants);
    // The review's wall-clock corpus class: n=30, dense.
    let mut dense = Vec::new();
    for seed in 0..30u64 {
        dense.push(gen_graph(seed, &GenConfig {
            nodes: 30, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    scan("dense n=30", &dense, 50_000, &variants);
}
