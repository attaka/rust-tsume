//! Counterexample hunter for the soundness testbed.
//!
//! Sweeps generated AND/OR graphs across configurations and
//! df-pn model settings, compares definite verdicts against the
//! independent reference solver, shrinks any mismatch to a
//! 1-minimal graph, and prints it in the compact encoding used
//! by the regression tests.
//!
//! Usage:
//!   cargo run --release --example hunt_soundness -- [--seeds N] [--nodes N]
//!
//! Exit status is 0 even when mismatches are found (they are the
//! object of study); the summary line reports the counts.

use rust_tsume::soundness::{
    compare_graph, encode, gen_graph, graph_stats, reference_solve, shrink, DfpnConfig, GVerdict,
    GenConfig, GraphDfpn, Mismatch,
};
use std::collections::HashMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut seeds: u64 = 400;
    let mut nodes: usize = 9;
    let mut budget: u64 = 50_000;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--seeds" => {
                seeds = args[i + 1].parse().unwrap();
                i += 2;
            }
            "--nodes" => {
                nodes = args[i + 1].parse().unwrap();
                i += 2;
            }
            "--budget" => {
                budget = args[i + 1].parse().unwrap();
                i += 2;
            }
            other => {
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
        }
    }

    let gen_cfgs: Vec<(&str, GenConfig)> = vec![
        (
            "dag",
            GenConfig {
                nodes,
                alternating: true,
                forward_edge_permille: 300,
                back_edge_permille: 0,
                mate_leaf_permille: 160,
                duplicate_edges: false,
            },
        ),
        (
            "cyclic",
            GenConfig {
                nodes,
                alternating: true,
                forward_edge_permille: 260,
                back_edge_permille: 120,
                mate_leaf_permille: 140,
                duplicate_edges: false,
            },
        ),
        (
            "confluent-cyclic",
            GenConfig {
                nodes,
                alternating: true,
                forward_edge_permille: 420,
                back_edge_permille: 160,
                mate_leaf_permille: 120,
                duplicate_edges: false,
            },
        ),
        (
            "free-dup",
            GenConfig {
                nodes,
                alternating: false,
                forward_edge_permille: 300,
                back_edge_permille: 150,
                mate_leaf_permille: 180,
                duplicate_edges: true,
            },
        ),
        (
            "ghi-biased",
            GenConfig {
                nodes: nodes + 3,
                alternating: true,
                forward_edge_permille: 200,
                back_edge_permille: 300,
                mate_leaf_permille: 100,
                duplicate_edges: false,
            },
        ),
    ];
    let dfpn_cfgs: Vec<(&str, DfpnConfig)> = vec![
        (
            "stopgap+share",
            DfpnConfig {
                budget,
                stopgap: true,
                share: true,
            },
        ),
        (
            "unsafe+share",
            DfpnConfig {
                budget,
                stopgap: false,
                share: true,
            },
        ),
        (
            "stopgap+tree",
            DfpnConfig {
                budget,
                stopgap: true,
                share: false,
            },
        ),
    ];

    let mut total = 0usize;
    let mut cyclic = 0usize;
    let mut confluent = 0usize;
    let mut by_kind: HashMap<String, usize> = HashMap::new();
    let mut examples: Vec<String> = Vec::new();
    // Verdict distribution per df-pn config, so a "0 mismatches"
    // result can be checked for vacuity (all-Unknown sweeps prove
    // nothing).
    let mut verdicts: HashMap<String, (usize, usize, usize)> = HashMap::new();
    let mut ref_mates = 0usize;

    for (gname, gcfg) in &gen_cfgs {
        for (dname, dcfg) in &dfpn_cfgs {
            for seed in 0..seeds {
                let g = gen_graph(seed * 31 + 7, gcfg);
                let st = graph_stats(&g);
                total += 1;
                if st.cyclic_nodes > 0 {
                    cyclic += 1;
                }
                if st.confluent_nodes > 0 {
                    confluent += 1;
                }
                {
                    let mut s = GraphDfpn::new(&g, *dcfg);
                    let (v, _) = s.solve_root();
                    let e = verdicts.entry(dname.to_string()).or_default();
                    match v {
                        GVerdict::Mate => e.0 += 1,
                        GVerdict::NoMate => e.1 += 1,
                        GVerdict::Unknown => e.2 += 1,
                    }
                    if reference_solve(&g)[0].is_some() {
                        ref_mates += 1;
                    }
                }
                if let Some(mm) = compare_graph(&g, *dcfg) {
                    let key = format!("{gname}/{dname}/{mm:?}");
                    *by_kind.entry(key.clone()).or_default() += 1;
                    if examples.len() < 12 {
                        let dcfg2 = *dcfg;
                        let mm2 = mm.clone();
                        let small = shrink(&g, move |cand| {
                            compare_graph(cand, dcfg2) == Some(mm2.clone())
                        });
                        examples.push(format!(
                            "{key} seed={seed} shrunk={} (orig {} nodes)",
                            encode(&small),
                            g.kinds.len()
                        ));
                    }
                }
            }
        }
    }

    println!("compared={total} cyclic_graphs={cyclic} confluent_graphs={confluent}");
    println!("reference_mate_roots={ref_mates} (counted once per df-pn config)");
    let mut vkeys: Vec<_> = verdicts.iter().collect();
    vkeys.sort();
    for (k, (m, n, u)) in vkeys {
        println!("  verdicts[{k}]: mate={m} nomate={n} unknown={u}");
    }
    if by_kind.is_empty() {
        println!("mismatches=0");
    } else {
        let total_mm: usize = by_kind.values().sum();
        println!("mismatches={total_mm}");
        let mut keys: Vec<_> = by_kind.iter().collect();
        keys.sort();
        for (k, v) in keys {
            println!("  {k}: {v}");
        }
        for e in &examples {
            println!("  example: {e}");
        }
    }
    let _ = Mismatch::None;
}
