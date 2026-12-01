//! Cycle 1 scale run: exhaustive certificate enumeration and
//! mutation sweeps for the certificate checkers.
//!
//! Usage: cert_hunt [--exh-seeds N] [--mut-seeds N]
//! Prints summary counts only; any unexpected acceptance is
//! printed in full and counted.

use rust_tsume::soundness::{
    accepted_assignments, check_distances, check_nomate_region, gen_graph, reference_solve,
    single_mutations, GenConfig,
};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut exh_seeds: u64 = 30;
    let mut mut_seeds: u64 = 500;
    let mut i = 1;
    while i + 1 < args.len() {
        match args[i].as_str() {
            "--exh-seeds" => exh_seeds = args[i + 1].parse().unwrap(),
            "--mut-seeds" => mut_seeds = args[i + 1].parse().unwrap(),
            other => {
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
        }
        i += 2;
    }

    // Exhaustive: n = 5, accepted set must be exactly {truth}.
    let cfg5 = GenConfig::shogi_like(5);
    let mut exh_bad = 0usize;
    for seed in 0..exh_seeds {
        let g = gen_graph(seed, &cfg5);
        let truth = reference_solve(&g);
        let accepted = accepted_assignments(&g, 10);
        if accepted != vec![truth] {
            exh_bad += 1;
            println!("EXH-BAD seed={seed} accepted={accepted:?}");
        }
    }
    println!(
        "exhaustive n=5: graphs={exh_seeds} bad={exh_bad} assignments_per_graph={}",
        12u64.pow(5)
    );

    // Mutations: n = 9, every single-node mutation of the truth
    // must be rejected by check_distances; region checker must
    // never accept a mutated certificate over a mate root.
    let cfg9 = GenConfig::shogi_like(9);
    let mut mut_total = 0usize;
    let mut mut_bad = 0usize;
    let mut region_bad = 0usize;
    for seed in 0..mut_seeds {
        let g = gen_graph(seed, &cfg9);
        let truth = reference_solve(&g);
        for m in single_mutations(&truth, 18) {
            mut_total += 1;
            if check_distances(&g, &m) {
                mut_bad += 1;
                println!("MUT-BAD seed={seed} accepted={m:?}");
            }
            if truth[0].is_some() && check_nomate_region(&g, &m, 0) {
                region_bad += 1;
                println!("REGION-BAD seed={seed} accepted={m:?}");
            }
        }
    }
    println!(
        "mutations n=9: graphs={mut_seeds} mutations={mut_total} accepted_bad={mut_bad} region_bad={region_bad}"
    );
}
