//! P2 cliff scan: one (n, fwd, back, seed) config per
//! invocation (driven by a shell loop with `timeout`, so
//! a pathological config is killed as a process, never a
//! leaked thread). Prints a single CSV line with the
//! phase-separated counters:
//!   gen_ms, oracle_ms, max_scc, edges,
//!   then per mode (walk, dag): wall_ms, visits, arena,
//!   validations, cert_rec_calls, dag_certified,
//!   dag_fallback, dag_us.
//! Budget is 50k visits for both modes: if a solve dies
//! by timeout, its per-visit cost — not its visit count —
//! is the anomaly, and the surviving counters of the
//! smaller configs show which subsystem grows.

use rust_tsume::soundness::{
    gen_graph, reference_solve, tarjan_scc, DfpnConfig, GMode, GenConfig, GraphDfpn,
};
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n: usize = a[1].parse().unwrap();
    let fwd: u32 = a[2].parse().unwrap();
    let back: u32 = a[3].parse().unwrap();
    let seed: u64 = a[4].parse().unwrap();
    let cfg = GenConfig {
        nodes: n,
        alternating: true,
        forward_edge_permille: fwd,
        back_edge_permille: back,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    let t = Instant::now();
    let g = gen_graph(seed, &cfg);
    let gen_ms = t.elapsed().as_millis();
    let edges: usize = g.children.iter().map(|c| c.len()).sum();
    let comps = tarjan_scc(&g);
    let mut sizes = std::collections::HashMap::new();
    for c in &comps {
        *sizes.entry(*c).or_insert(0usize) += 1;
    }
    let max_scc = sizes.values().copied().max().unwrap_or(0);
    let t = Instant::now();
    let _truth = reference_solve(&g);
    let oracle_ms = t.elapsed().as_millis();
    print!("n={n} fwd={fwd} back={back} seed={seed} gen_ms={gen_ms} oracle_ms={oracle_ms} max_scc={max_scc} edges={edges}");
    let budget: u64 = a.get(5).and_then(|v| v.parse().ok()).unwrap_or(50_000);
    let scfg = DfpnConfig { budget, stopgap: false, share: true };
    let mode = a.get(6).map(|v| v.as_str()).unwrap_or("both");
    let modes: &[bool] = match mode {
        "walk" => &[false],
        "dag" => &[true],
        "oracle" | "oracleonly" => &[],
        _ => &[false, true],
    };
    for &dag in modes {
        let mut s = GraphDfpn::with_mode(&g, scfg, GMode::SccIncrCertified);
        if dag {
            s.set_cert_dag(true);
        }
        let t = Instant::now();
        let (_v, visits) = s.solve_root();
        let wall_ms = t.elapsed().as_millis();
        print!(
            " | {} wall_ms={} visits={} arena={} validations={} cert_rec={} dag_cert={} dag_fb={} dag_us={}",
            if dag { "dag" } else { "walk" },
            wall_ms,
            visits,
            s.arena_len(),
            s.validations,
            s.cert_rec_calls.get(),
            s.dag_certified,
            s.dag_fallback,
            s.dag_us / 1000
        );
    }
    if mode == "oracle" || mode == "oracleonly" {
        let mut s = GraphDfpn::with_mode(&g, scfg, GMode::SccConditioned);
        let t = Instant::now();
        let (_v, visits) = s.solve_root();
        print!(
            " | oracle-mode wall_ms={} visits={} arena={} cert_rec={} steps={} max_parents={}",
            t.elapsed().as_millis(),
            visits,
            s.arena_len(),
            s.cert_rec_calls.get(),
            s.steps(),
            s.max_parents()
        );
    }
    println!();
}
