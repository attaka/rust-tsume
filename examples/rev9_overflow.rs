//! Rev9 overflow probe: wide, highly-connected graphs
//! designed to make Req antichains grow (many alternative
//! ancestor-requirement sets per entry). Checks:
//! - dag_overflows actually fires (the cap is exercised),
//! - verdicts with dag on still equal walk-only verdicts
//!   and never contradict the exact reference.

use rust_tsume::soundness::{
    gen_graph, reference_solve, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
};

fn main() {
    let budget: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(50_000);
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let gen = GenConfig {
        nodes: 30,
        alternating: true,
        forward_edge_permille: 300,
        back_edge_permille: 800,
        mate_leaf_permille: 100,
        duplicate_edges: false,
    };
    let (mut engaged, mut overflow_graphs, mut bad) = (0usize, 0usize, 0usize);
    let mut total_ov = 0u64;
    for seed in 0..30u64 {
        let g = gen_graph(seed, &gen);
        let truth = reference_solve(&g)[0];
        let (wv, _) = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified).solve_root();
        let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
        s.set_cert_dag(true);
        s.set_cert_no_exact(true);
        let (dv, _) = s.solve_root();
        if s.dag_us > 0 {
            engaged += 1;
        }
        if s.dag_overflows > 0 {
            overflow_graphs += 1;
            total_ov += s.dag_overflows;
        }
        let false_v = matches!(
            (dv, truth),
            (GVerdict::Mate, None) | (GVerdict::NoMate, Some(_))
        );
        if dv != wv || false_v {
            bad += 1;
            println!(
                "seed={seed} BAD walk={wv:?} dag={dv:?} truth={truth:?} overflows={} max_antichain={}",
                s.dag_overflows, s.dag_max_antichain
            );
        } else {
            println!(
                "seed={seed} ok verdict={dv:?} engaged={} overflows={} max_antichain={} dag_certified={}",
                s.dag_us > 0,
                s.dag_overflows,
                s.dag_max_antichain,
                s.dag_certified
            );
        }
    }
    println!(
        "== overflow probe: engaged={engaged}/30 overflow_graphs={overflow_graphs} total_overflows={total_ov} bad={bad}"
    );
}
