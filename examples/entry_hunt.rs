//! Cycle 8: adversarial hunt for entry-point signature
//! failures (C8-H1). Corpora: counterexample mutations,
//! GHI-family children-order permutations, and biased
//! mutations around the GHI family. Any FalseNoMate or
//! FalseMate for GMode::SccEntryPoint is printed with its
//! graph encoding.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, encode, gen_ghi_biased, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};

fn verdict(mode: GMode, g: &Graph) -> GVerdict {
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    GraphDfpn::with_mode(g, cfg, mode).solve_root().0
}

fn check(tag: &str, g: &Graph, bad: &mut u64, total: &mut u64) {
    *total += 1;
    let truth = reference_solve(g)[0];
    let v = verdict(GMode::SccEntryPoint, g);
    let is_bad = matches!(
        (v, truth),
        (GVerdict::NoMate, Some(_)) | (GVerdict::Mate, None)
    );
    if is_bad {
        *bad += 1;
        if *bad <= 5 {
            println!("ENTRY-POINT FAILURE [{tag}] verdict={v:?} truth={truth:?}");
            println!("  {}", encode(g));
        }
    }
}

fn shuffled(g: &Graph, mut state: u64) -> Graph {
    let mut out = g.clone();
    for kids in out.children.iter_mut() {
        for i in (1..kids.len()).rev() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let j = ((state >> 33) as usize) % (i + 1);
            kids.swap(i, j);
        }
    }
    out
}

fn main() {
    let (mut bad, mut total) = (0u64, 0u64);
    // Counterexample mutations: every single-edge addition
    // and removal of the GHI counterexample, then mutations
    // of those mutations (second-order, sampled).
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut first: Vec<Graph> = add_edge_mutations(&base);
    first.extend(remove_edge_mutations(&base));
    for g in &first {
        check("cx-mutation", g, &mut bad, &mut total);
    }
    println!("cx mutations done: bad={bad} total={total}");
    let mut second = 0u64;
    for (i, g) in first.iter().enumerate() {
        if i % 3 != 0 {
            continue;
        }
        for g2 in add_edge_mutations(g).iter().take(4) {
            check("cx-mutation-2nd", g2, &mut bad, &mut total);
            second += 1;
        }
        for g2 in remove_edge_mutations(g).iter().take(4) {
            check("cx-mutation-2nd", g2, &mut bad, &mut total);
            second += 1;
        }
    }
    println!("second-order mutations done: n={second} bad={bad} total={total}");
    // GHI family with shuffled children order.
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            let g = gen_ghi_biased(seed, pad);
            for s in 0..6u64 {
                let g2 = shuffled(&g, seed * 31 + s * 7 + 1);
                check("ghi-permuted", &g2, &mut bad, &mut total);
            }
        }
    }
    println!("ghi permutations done: bad={bad} total={total}");
    println!("FINAL: entry-point failures={bad} of {total}");
}
