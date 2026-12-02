//! C11-5 evaluation harness: certification-failure-driven
//! adaptive sharing (C11_5_DESIGN.md).
//!   V0: walk certification, exact keys (baseline A)
//!   V1: walk certification, incl_dec reuse, no bans
//!   V2: V1 + permanent bans (+ validation-time unlink)
//!   V3: V1 + expiring bans (child-link fingerprint)
//!   V4: V1 + minimal bans (first target per entry)
//!   V5: V1 + simple fallback (first attributed failure
//!       disables inclusion reuse for the rest of the run)
//! Modes:
//!   repro           the 3 pinned completeness-loss
//!                   reproducers (budget 50k)
//!   seed17          the E19 seed-17 graph (budget 50k)
//!   corpora         E18 conditions: GHI 800, mutations
//!                   196, random n=14 500 (budget 50k),
//!                   dense n=30 30 (budget 20k)
//! Metrics: FN/FM/Unknown vs the independent reference,
//! visits, wall, and the C11-5 counters (bans recorded,
//! ban rejects, ban expiries, unlinks, fallback firings).

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, BanMode, DfpnConfig, GMode, GVerdict, GenConfig,
    GraphDfpn, GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

const REPRO: [&str; 3] = [
    "O>1,2;O>3,4,5;A>6,7;O>7;O>7,8;A>9;A>9;O>10;O>11;A>12;A>0;O>2;A>8,5",
    "O>1,2,3;A>4;O>4,5,6;O>0;O>0,5,7;A>2,6,8;O>9;A>4,6;A>5;O>8",
    "O>1,2,3;O>4;O>0;A>5,4;O>0,6,3;A>7,3;O>7;A>7,3",
];

fn configure(s: &mut GraphDfpn, variant: &str) {
    match variant {
        "V0" => {}
        "V1" => {
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
        }
        "V2" => {
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_cert_ban_mode(BanMode::Permanent);
        }
        "V3" => {
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_cert_ban_mode(BanMode::Expiring);
        }
        "V4" => {
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_cert_ban_mode(BanMode::Minimal);
        }
        "V5" => {
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_cert_ban_mode(BanMode::Fallback);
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
    ms: u128,
    incl_hits: u64,
    bans: u64,
    rejects: u64,
    expired: u64,
    unlinks: u64,
    fallback: u64,
    blamed_graphs: u32,
    unblamed_graphs: u32,
}

fn run(corpus: &[Graph], variant: &str, budget: u64) -> Agg {
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut a = Agg::default();
    for g in corpus {
        let truth = reference_solve(g)[0];
        let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
        configure(&mut s, variant);
        if variant != "V0" && variant != "V1" {
            s.set_cert_blame_trace(true);
        }
        let t = Instant::now();
        let (v, visits) = s.solve_root();
        a.ms += t.elapsed().as_millis();
        a.visits += visits;
        a.incl_hits += s.incl_hits;
        a.bans += s.ban_count() as u64;
        a.rejects += s.ban_rejects;
        a.expired += s.ban_expired;
        a.unlinks += s.ban_unlinks;
        a.fallback += s.fallback_fired;
        if !s.blame_events.is_empty() {
            a.blamed_graphs += 1;
        }
        if !s.unblamed_failures.is_empty() {
            a.unblamed_graphs += 1;
        }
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
    println!(
        "{label} {variant}: FN={} FM={} unk={} visits={} incl_hits={} bans={} rejects={} expired={} unlinks={} fallback={} blamed_graphs={} unblamed_graphs={} wall_ms={}",
        a.fn_, a.fm, a.unk, a.visits, a.incl_hits, a.bans, a.rejects,
        a.expired, a.unlinks, a.fallback, a.blamed_graphs,
        a.unblamed_graphs, a.ms
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|v| v.as_str()).unwrap_or("repro");
    match mode {
        "repro" => {
            let corpus: Vec<Graph> = REPRO.iter().map(|e| decode(e)).collect();
            for (i, g) in corpus.iter().enumerate() {
                println!("reproducer {}: truth={:?}", i + 1, reference_solve(g)[0]);
                let one = vec![g.clone()];
                for variant in ["V0", "V1", "V2", "V3", "V4", "V5"] {
                    let a = run(&one, variant, 50_000);
                    line(&format!("repro{}", i + 1), variant, &a);
                }
            }
        }
        "seed17" => {
            let cfg = GenConfig {
                nodes: 26,
                alternating: true,
                forward_edge_permille: 900,
                back_edge_permille: 900,
                mate_leaf_permille: 150,
                duplicate_edges: false,
            };
            let corpus = vec![gen_graph(17, &cfg)];
            println!("seed17: truth={:?}", reference_solve(&corpus[0])[0]);
            for variant in ["V0", "V1", "V2", "V3", "V4", "V5"] {
                let a = run(&corpus, variant, 50_000);
                line("seed17", variant, &a);
            }
        }
        "seed17dag" => {
            // Context check: the design's seed-17 premise
            // (incl_dec decides in ~6,758 visits) does not
            // reproduce under walk certification (V0 alone
            // exceeds a 900 s cap). Test whether it was a
            // DAG-certification figure.
            let cfg = GenConfig {
                nodes: 26,
                alternating: true,
                forward_edge_permille: 900,
                back_edge_permille: 900,
                mate_leaf_permille: 150,
                duplicate_edges: false,
            };
            let g = gen_graph(17, &cfg);
            println!("seed17dag: truth={:?}", reference_solve(&g)[0]);
            let dcfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
            for (label, incl) in [("dag+exact", false), ("dag+incl_dec", true)] {
                let mut s = GraphDfpn::with_mode(&g, dcfg, GMode::SccIncrCertified);
                s.set_cert_dag(true);
                if incl {
                    s.set_cert_incl_reuse(true);
                    s.set_cert_incl_decided_only(true);
                }
                let t = Instant::now();
                let (v, visits) = s.solve_root();
                println!(
                    "seed17 {label}: verdict={v:?} visits={visits} incl_hits={} wall_ms={}",
                    s.incl_hits,
                    t.elapsed().as_millis()
                );
            }
        }
        "reprodag" => {
            // The 3 reproducers under DAG certification:
            // does the incl_dec completeness loss (and the
            // ban response) survive the stronger certifier?
            let corpus: Vec<Graph> = REPRO.iter().map(|e| decode(e)).collect();
            for (i, g) in corpus.iter().enumerate() {
                for (label, ban) in [
                    ("DV1", BanMode::Off),
                    ("DV2", BanMode::Permanent),
                    ("DV3", BanMode::Expiring),
                    ("DV4", BanMode::Minimal),
                    ("DV5", BanMode::Fallback),
                ] {
                    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
                    let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
                    s.set_cert_dag(true);
                    s.set_cert_incl_reuse(true);
                    s.set_cert_incl_decided_only(true);
                    s.set_cert_ban_mode(ban);
                    s.set_cert_blame_trace(true);
                    let t = Instant::now();
                    let (v, visits) = s.solve_root();
                    println!(
                        "reprodag{} {}: verdict={:?} visits={} incl_hits={} bans={} rejects={} unlinks={} fallback={} wall_ms={}",
                        i + 1,
                        label,
                        v,
                        visits,
                        s.incl_hits,
                        s.ban_count(),
                        s.ban_rejects,
                        s.ban_unlinks,
                        s.fallback_fired,
                        t.elapsed().as_millis()
                    );
                }
            }
            // seed17 under DAG with ban variants (H1's
            // seed-17 clause is a DAG figure: incl_dec
            // decides in 6,758 visits).
            let cfg17 = GenConfig {
                nodes: 26,
                alternating: true,
                forward_edge_permille: 900,
                back_edge_permille: 900,
                mate_leaf_permille: 150,
                duplicate_edges: false,
            };
            let g17 = gen_graph(17, &cfg17);
            for (label, ban) in [
                ("DV1", BanMode::Off),
                ("DV2", BanMode::Permanent),
                ("DV3", BanMode::Expiring),
                ("DV4", BanMode::Minimal),
                ("DV5", BanMode::Fallback),
            ] {
                let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
                let mut s = GraphDfpn::with_mode(&g17, cfg, GMode::SccIncrCertified);
                s.set_cert_dag(true);
                s.set_cert_incl_reuse(true);
                s.set_cert_incl_decided_only(true);
                s.set_cert_ban_mode(ban);
                s.set_cert_blame_trace(true);
                let t = Instant::now();
                let (v, visits) = s.solve_root();
                println!(
                    "seed17dag {}: verdict={:?} visits={} incl_hits={} bans={} rejects={} expired={} unlinks={} fallback={} wall_ms={}",
                    label,
                    v,
                    visits,
                    s.incl_hits,
                    s.ban_count(),
                    s.ban_rejects,
                    s.ban_expired,
                    s.ban_unlinks,
                    s.fallback_fired,
                    t.elapsed().as_millis()
                );
            }
        }
        "corpora" => {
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
            for (label, corpus, budget) in [
                ("GHI 800", &ghi, 50_000u64),
                ("mutations 196", &muts, 50_000),
                ("random n=14 500", &rnd, 50_000),
                ("dense n=30 30 b20k", &dense, 20_000),
            ] {
                for variant in ["V0", "V1", "V2", "V3", "V4", "V5"] {
                    let a = run(corpus, variant, budget);
                    line(label, variant, &a);
                }
            }
        }
        "holdout" => {
            // Frozen BEFORE any ban variant runs on them:
            // GHI seeds 800..1200 are outside every
            // development corpus (E18 used 0..800).
            // Candidates: V0 decides, V1 (incl_dec) is
            // Unknown — unknown completeness-loss cases.
            let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
            let mut seeds: Vec<u64> = Vec::new();
            for seed in 800..1200u64 {
                let g = gen_ghi_biased(seed, 0);
                let mut s0 = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
                let (v0, _) = s0.solve_root();
                if v0 == GVerdict::Unknown {
                    continue;
                }
                let mut s1 = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
                s1.set_cert_incl_reuse(true);
                s1.set_cert_incl_decided_only(true);
                let (v1, _) = s1.solve_root();
                if v1 == GVerdict::Unknown {
                    seeds.push(seed);
                }
            }
            println!("holdout candidates (GHI seeds, frozen): {seeds:?}");
            let corpus: Vec<Graph> = seeds.iter().map(|&s| gen_ghi_biased(s, 0)).collect();
            for variant in ["V0", "V1", "V2", "V3", "V4", "V5"] {
                let a = run(&corpus, variant, 50_000);
                line("holdout", variant, &a);
            }
        }
        _ => {
            eprintln!("unknown mode: {mode}");
            std::process::exit(2);
        }
    }
}
