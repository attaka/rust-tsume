//! C11 evaluation: exact-match vs signature-inclusion
//! reuse (subset = sound T1 direction) vs the UNSOUND
//! reverse (positive control). Args: "corpora" | "seed17
//! <budget>". Verdicts are checked against the
//! independent reference solver on every graph.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

fn vmhwm_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(0)
}

#[derive(Default)]
struct Agg {
    fn_: u32,
    fm: u32,
    unk: u32,
    ms: u128,
    arena: usize,
    hits: u64,
    checks: u64,
    ius: u128,
}

fn run(corpus: &[Graph], variant: &str, budget: u64) -> Agg {
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut a = Agg::default();
    for g in corpus {
        let truth = reference_solve(g)[0];
        let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
        s.set_cert_dag(true);
        match variant {
            "incl" => s.set_cert_incl_reuse(true),
            "incl_dec" => {
                s.set_cert_incl_reuse(true);
                s.set_cert_incl_decided_only(true);
            }
            "rev" => s.set_cert_incl_reuse_rev(true),
            _ => {}
        }
        let t = Instant::now();
        let (v, _) = s.solve_root();
        a.ms += t.elapsed().as_millis();
        a.arena += s.arena_len();
        a.hits += s.incl_hits;
        a.checks += s.incl_checks;
        a.ius += s.incl_us;
        match (v, truth) {
            (GVerdict::NoMate, Some(_)) => a.fn_ += 1,
            (GVerdict::Mate, None) => a.fm += 1,
            (GVerdict::Unknown, _) => a.unk += 1,
            _ => {}
        }
    }
    a
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|v| v.as_str()) == Some("seed17") {
        let budget: u64 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(50_000);
        let cfg = GenConfig {
            nodes: 26,
            alternating: true,
            forward_edge_permille: 900,
            back_edge_permille: 900,
            mate_leaf_permille: 150,
            duplicate_edges: false,
        };
        let g = vec![gen_graph(17, &cfg)];
        for variant in ["base", "incl", "incl_dec"] {
            let a = run(&g, variant, budget);
            println!(
                "seed17 {variant}: FN={} FM={} unk={} arena={} hits={} checks={} incl_ms={} wall_ms={} vmhwm_kb={}",
                a.fn_, a.fm, a.unk, a.arena, a.hits, a.checks,
                a.ius / 1000, a.ms, vmhwm_kb()
            );
        }
        return;
    }
    if args.get(1).map(|v| v.as_str()) == Some("holdout") {
        // Fresh band (seeds 200000+), never used in
        // development: base vs incl_dec only.
        let rnd: Vec<Graph> = (200_000..200_500u64)
            .map(|s| gen_graph(s, &GenConfig::shogi_like(14)))
            .collect();
        let dense_cfg = GenConfig {
            nodes: 30,
            alternating: true,
            forward_edge_permille: 250,
            back_edge_permille: 900,
            mate_leaf_permille: 150,
            duplicate_edges: false,
        };
        let dense: Vec<Graph> = (200_000..200_030u64)
            .map(|s| gen_graph(s, &dense_cfg))
            .collect();
        let ghi1: Vec<Graph> = (0..800u64).map(|s| gen_ghi_biased(s, 1)).collect();
        for (label, corpus) in [
            ("fresh random n=14 500", &rnd),
            ("fresh dense n=30 30", &dense),
            ("fresh GHI variant1 800", &ghi1),
        ] {
            for variant in ["base", "incl_dec"] {
                let a = run(corpus, variant, 50_000);
                println!(
                    "{label} {variant}: FN={} FM={} unk={} arena_sum={} hits={} checks={} incl_ms={} wall_ms={}",
                    a.fn_, a.fm, a.unk, a.arena, a.hits, a.checks,
                    a.ius / 1000, a.ms
                );
            }
        }
        return;
    }
    let ghi: Vec<Graph> = (0..800u64).map(|s| gen_ghi_biased(s, 0)).collect();
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    let rnd: Vec<Graph> = (0..500u64)
        .map(|s| gen_graph(s, &GenConfig::shogi_like(14)))
        .collect();
    let dense_cfg = GenConfig {
        nodes: 30,
        alternating: true,
        forward_edge_permille: 250,
        back_edge_permille: 900,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    let dense: Vec<Graph> = (0..30u64).map(|s| gen_graph(s, &dense_cfg)).collect();
    for (label, corpus) in [
        ("GHI 800", &ghi),
        ("mutations 196", &muts),
        ("random n=14 500", &rnd),
        ("dense n=30 dev 30", &dense),
    ] {
        for variant in ["base", "incl", "incl_dec", "rev"] {
            let a = run(corpus, variant, 50_000);
            println!(
                "{label} {variant}: FN={} FM={} unk={} arena_sum={} hits={} checks={} incl_ms={} wall_ms={}",
                a.fn_, a.fm, a.unk, a.arena, a.hits, a.checks,
                a.ius / 1000, a.ms
            );
        }
    }
}
