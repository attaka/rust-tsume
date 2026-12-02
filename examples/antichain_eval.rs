//! C11-2: five-scheme comparison under identical
//! conditions.
//!   A: walk certification, exact keys
//!   B: walk certification, signature-inclusion reuse
//!      (decided entries only)
//!   C: walk certification, Req-inclusion reuse
//!      (persisted Req antichains, T2 test on the path)
//!   D: DAG certification, exact keys
//!   E: DAG certification, Req-inclusion reuse
//! Metrics: FN/FM/Unknown vs the independent reference,
//! visits, arena, stored certificates/sets, inclusion
//! checks (sig-subset for B, Req tests for C/E), cache
//! hit rate ((mat_hits+incl_hits)/sig_calls), wall, RSS
//! (single mode). Modes: "corpora" | "seed17 <variant>"
//! | "adv" (900/900 n=26 family, budget 20k).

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

fn configure(s: &mut GraphDfpn, variant: &str) {
    match variant {
        "A" => {}
        "B" => {
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
        }
        "C" => {
            s.set_cert_req_reuse(true);
        }
        "D" => {
            s.set_cert_dag(true);
        }
        "E" => {
            s.set_cert_dag(true);
            s.set_cert_req_reuse(true);
        }
        _ => {}
    }
}

#[derive(Default)]
struct Agg {
    fn_: u32,
    fm: u32,
    unk: u32,
    visits: u64,
    arena: usize,
    ms: u128,
    hits: u64,
    sigs: u64,
    ichecks: u64,
    rchecks: u64,
    certs: u64,
    sets: u64,
    req_us: u128,
    stale: u64,
    nonconv: u64,
}

fn run(corpus: &[Graph], variant: &str, budget: u64) -> Agg {
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut a = Agg::default();
    for g in corpus {
        let truth = reference_solve(g)[0];
        let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
        configure(&mut s, variant);
        let t = Instant::now();
        let (v, visits) = s.solve_root();
        a.ms += t.elapsed().as_millis();
        a.visits += visits;
        a.arena += s.arena_len();
        a.hits += s.mat_hits + s.incl_hits;
        a.sigs += s.sig_count;
        a.ichecks += s.incl_checks;
        a.rchecks += s.req_checks;
        // Review P5: certificate counts are summed over
        // graphs (each graph contributes its final
        // store size); a max hid the aggregate load.
        a.certs += s.req_certs_stored;
        a.sets += s.req_sets_stored;
        a.req_us += s.req_us;
        a.stale += s.req_stale_skips;
        a.nonconv += s.req_store_nonconverged;
        match (v, truth) {
            (GVerdict::NoMate, Some(_)) => a.fn_ += 1,
            (GVerdict::Mate, None) => a.fm += 1,
            (GVerdict::Unknown, _) => a.unk += 1,
            _ => {}
        }
    }
    a
}

fn line(label: &str, variant: &str, a: &Agg) {
    let rate = if a.sigs > 0 {
        a.hits as f64 / a.sigs as f64
    } else {
        0.0
    };
    println!(
        "{label} {variant}: FN={} FM={} unk={} visits={} arena={} certs={} sets={} sig_checks={} req_checks={} hit_rate={:.3} req_us={} stale={} nonconv={} wall_ms={}",
        a.fn_, a.fm, a.unk, a.visits, a.arena, a.certs, a.sets,
        a.ichecks, a.rchecks, rate, a.req_us, a.stale, a.nonconv, a.ms
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|v| v.as_str()).unwrap_or("corpora");
    if mode == "seed17" {
        let variant = args.get(2).map(|v| v.as_str()).unwrap_or("A");
        let cfg = GenConfig {
            nodes: 26,
            alternating: true,
            forward_edge_permille: 900,
            back_edge_permille: 900,
            mate_leaf_permille: 150,
            duplicate_edges: false,
        };
        let g = vec![gen_graph(17, &cfg)];
        let a = run(&g, variant, 50_000);
        line("seed17", variant, &a);
        println!("seed17 {variant}: vmhwm_kb={}", vmhwm_kb());
        return;
    }
    if mode == "adv" {
        // Adversarial family for antichain blowup: many
        // pairwise-incomparable signatures per gid.
        let cfg = GenConfig {
            nodes: 26,
            alternating: true,
            forward_edge_permille: 900,
            back_edge_permille: 900,
            mate_leaf_permille: 150,
            duplicate_edges: false,
        };
        let corpus: Vec<Graph> = (0..24u64).map(|s| gen_graph(s, &cfg)).collect();
        for variant in ["A", "B", "C", "D", "E"] {
            let a = run(&corpus, variant, 20_000);
            line("adv900/900 n=26 seeds0-23 b20k", variant, &a);
        }
        return;
    }
    if mode == "dense1" || mode == "adv1" {
        // Single-graph cell for per-seed timeout control
        // (E18 completion): the monolithic corpora run
        // stalls on walk-certifier cliff seeds.
        let variant = args.get(2).map(|v| v.as_str()).unwrap_or("A");
        let seed: u64 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(0);
        let cfg = if mode == "dense1" {
            GenConfig {
                nodes: 30,
                alternating: true,
                forward_edge_permille: 250,
                back_edge_permille: 900,
                mate_leaf_permille: 150,
                duplicate_edges: false,
            }
        } else {
            GenConfig {
                nodes: 26,
                alternating: true,
                forward_edge_permille: 900,
                back_edge_permille: 900,
                mate_leaf_permille: 150,
                duplicate_edges: false,
            }
        };
        let g = vec![gen_graph(seed, &cfg)];
        let a = run(&g, variant, 20_000);
        line(mode, variant, &a);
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
    // Seeds 0..30: seed 23 is a cliff instance
    // (772k arena at budget 50k); a 0..15 subset would
    // measure only trivial graphs.
    let dense: Vec<Graph> = (0..30u64).map(|s| gen_graph(s, &dense_cfg)).collect();
    for (label, corpus, budget) in [
        ("GHI 800", &ghi, 50_000u64),
        ("mutations 196", &muts, 50_000),
        ("random n=14 500", &rnd, 50_000),
        ("dense n=30 30 b20k", &dense, 20_000),
    ] {
        for variant in ["A", "B", "C", "D", "E"] {
            let a = run(corpus, variant, budget);
            line(label, variant, &a);
        }
    }
}
