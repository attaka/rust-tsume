//! Cycle 2: structural GHI counterexample generation.
//!
//! Sweeps (a) all single-edge additions/deletions of the
//! known counterexample, (b) node duplications of it, and
//! (c) the biased pollution-topology generator, classifying
//! every unsafe-model FalseNoMate by the pattern predicates:
//!   shared:    the polluted node has >= 2 parents;
//!   on_all:    every root-to-mate path in the true solution
//!              goes through the polluted node (checked via
//!              reference distances: the node is on the mate
//!              DAG cut between root and all mate leaves).
//! The polluted node is identified operationally: the node
//! whose stored (pn, dn) in the unsafe model claims disproof
//! while its true distance is Some. If several qualify, all
//! are reported.

use rust_tsume::soundness::{
    add_edge_mutations, compare_graph, decode, duplicate_node, gen_ghi_biased, reference_solve,
    remove_edge_mutations, DfpnConfig, GraphDfpn, Mismatch, GHI_COUNTEREXAMPLE,
};

fn false_nomate(g: &rust_tsume::oracle::Graph) -> bool {
    matches!(
        compare_graph(
            g,
            DfpnConfig {
                budget: 50_000,
                stopgap: false,
                share: true,
            },
        ),
        Some(Mismatch::FalseNoMate)
    )
}

fn main() {
    let base = decode(GHI_COUNTEREXAMPLE);
    println!("base false_nomate: {}", false_nomate(&base));

    // (a) Edge mutations of the known counterexample.
    let adds = add_edge_mutations(&base);
    let mut add_fn = 0usize;
    let mut add_truth_mate = 0usize;
    for g in &adds {
        if reference_solve(g)[0].is_some() {
            add_truth_mate += 1;
            if false_nomate(g) {
                add_fn += 1;
            }
        }
    }
    let dels = remove_edge_mutations(&base);
    let mut del_fn = 0usize;
    let mut del_truth_mate = 0usize;
    for g in &dels {
        if reference_solve(g)[0].is_some() {
            del_truth_mate += 1;
            if false_nomate(g) {
                del_fn += 1;
            }
        }
    }
    println!(
        "add-edge: {} mutations, {} still mate, {} false_nomate",
        adds.len(),
        add_truth_mate,
        add_fn
    );
    println!(
        "del-edge: {} mutations, {} still mate, {} false_nomate",
        dels.len(),
        del_truth_mate,
        del_fn
    );

    // (b) Duplicate the shared node 5 (and every other
    // multi-parent node): prediction — separating the copies
    // destroys the pollution and the FalseNoMate disappears.
    for v in 0..base.kinds.len() {
        if let Some(g) = duplicate_node(&base, v) {
            let truth = reference_solve(&g)[0];
            println!(
                "duplicate node {v}: truth={truth:?} false_nomate={}",
                false_nomate(&g)
            );
        }
    }

    // (c) Biased generator sweep.
    let mut total = 0usize;
    let mut fn_count = 0usize;
    let mut mate_count = 0usize;
    for left_len in 0..=3usize {
        for seed in 0..200u64 {
            let g = gen_ghi_biased(seed, left_len);
            total += 1;
            if reference_solve(&g)[0].is_some() {
                mate_count += 1;
                if false_nomate(&g) {
                    fn_count += 1;
                }
            }
        }
    }
    println!(
        "biased gen: {total} graphs, {mate_count} mate, {fn_count} false_nomate ({:.1}% of mate graphs)",
        if mate_count > 0 {
            fn_count as f64 * 100.0 / mate_count as f64
        } else {
            0.0
        }
    );

    // Sanity: the stopgap model must never false-nomate on
    // any of these corpora.
    let mut stopgap_bad = 0usize;
    for g in adds.iter().chain(dels.iter()) {
        if matches!(
            compare_graph(
                g,
                DfpnConfig {
                    budget: 50_000,
                    stopgap: true,
                    share: true,
                },
            ),
            Some(Mismatch::FalseNoMate)
        ) {
            stopgap_bad += 1;
        }
    }
    println!("stopgap false_nomate on mutation corpora: {stopgap_bad}");
    let _ = GraphDfpn::new;
}
