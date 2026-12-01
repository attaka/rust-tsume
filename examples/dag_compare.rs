//! Cycle 9: three-way comparison of certification strategies.
//! Modes over the same corpora: complete-graph SCC oracle,
//! walk-based Certified (base and cert-best flags), and
//! Req-set DAG certification (cert-best + dag; and dag with
//! the exact-solve gate retained). Reports verdict errors
//! vs reference_solve, Unknown counts, per-graph wall
//! median/p95/p99/max, and the certification counters
//! (cert_rec_calls, dag_certified/fallback/overflows).
//! Hold-out corpora (seeds 100000+/200000+, altered
//! parameters) are validation-only: never tuned against.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

#[derive(Clone, Copy)]
struct Mode {
    label: &'static str,
    gmode: GMode,
    diff: bool,
    no_exact: bool,
    hd_gate: bool,
    dag: bool,
    wl: bool,
    topen: bool,
}

const MODES: &[Mode] = &[
    Mode { label: "oracle", gmode: GMode::SccConditioned, diff: false, no_exact: false, hd_gate: false, dag: false, wl: false, topen: false },
    Mode { label: "walk-base", gmode: GMode::SccIncrCertified, diff: false, no_exact: false, hd_gate: false, dag: false, wl: false, topen: false },
    Mode { label: "walk-best", gmode: GMode::SccIncrCertified, diff: true, no_exact: true, hd_gate: true, dag: false, wl: false, topen: false },
    Mode { label: "dag-best", gmode: GMode::SccIncrCertified, diff: true, no_exact: true, hd_gate: true, dag: true, wl: false, topen: false },
    Mode { label: "dag-exact", gmode: GMode::SccIncrCertified, diff: false, no_exact: false, hd_gate: true, dag: true, wl: false, topen: false },
    Mode { label: "dag-wl", gmode: GMode::SccIncrCertified, diff: true, no_exact: true, hd_gate: true, dag: true, wl: true, topen: false },
    Mode { label: "dag-full", gmode: GMode::SccIncrCertified, diff: true, no_exact: true, hd_gate: true, dag: true, wl: true, topen: true },
];

struct Agg {
    fnc: u64,
    fmc: u64,
    unk: u64,
    visits: u64,
    arena: u64,
    walls: Vec<u128>,
    walk_calls: u64,
    checked: u64,
    dag_cert: u64,
    dag_fb: u64,
    dag_ovf: u64,
    dag_max_ac: usize,
    dag_us: u128,
    validate_us: u128,
}

impl Agg {
    fn new() -> Self {
        Agg {
            fnc: 0, fmc: 0, unk: 0, visits: 0, arena: 0, walls: Vec::new(),
            walk_calls: 0, checked: 0, dag_cert: 0, dag_fb: 0, dag_ovf: 0,
            dag_max_ac: 0, dag_us: 0, validate_us: 0,
        }
    }
}

fn pct(sorted: &[u128], p: f64) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let i = ((sorted.len() as f64 * p) as usize).min(sorted.len() - 1);
    sorted[i]
}

struct Stats {
    walk_calls: u64,
    checked: u64,
    dag_cert: u64,
    dag_fb: u64,
    dag_ovf: u64,
    dag_max_ac: usize,
    dag_us: u128,
    validate_us: u128,
}

fn run(m: &Mode, g: &Graph, budget: u64) -> (GVerdict, u64, usize, u128, Stats) {
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut solver = GraphDfpn::with_mode(g, cfg, m.gmode);
    solver.set_cert_diff(m.diff);
    solver.set_cert_no_exact(m.no_exact);
    solver.set_cert_hd_gate(m.hd_gate);
    solver.set_cert_dag(m.dag);
    solver.set_cert_dag_worklist(m.wl);
    solver.set_cert_dag_term_open(m.topen);
    let t = Instant::now();
    let (v, visits) = solver.solve_root();
    let us = t.elapsed().as_micros();
    let arena = solver.arena_len();
    let s = Stats {
        walk_calls: solver.cert_rec_calls.get(),
        checked: solver.entries_checked,
        dag_cert: solver.dag_certified,
        dag_fb: solver.dag_fallback,
        dag_ovf: solver.dag_overflows,
        dag_max_ac: solver.dag_max_antichain,
        dag_us: solver.dag_us,
        validate_us: solver.validate_us,
    };
    (v, visits, arena, us, s)
}

fn scan(name: &str, corpus: &[Graph], labels: &[&str], budget: u64) {
    println!("=== {name} ({} graphs, budget {budget}) ===", corpus.len());
    let truths: Vec<Option<u32>> =
        corpus.iter().map(|g| reference_solve(g)[0]).collect();
    // Per-mode verdict vectors for divergence detection.
    let mut verdicts: Vec<Vec<GVerdict>> = Vec::new();
    for m in MODES {
        let mut a = Agg::new();
        let mut vs = Vec::with_capacity(corpus.len());
        for (g, truth) in corpus.iter().zip(&truths) {
            let (v, visits, arena, us, s) = run(m, g, budget);
            vs.push(v);
            a.visits += visits;
            a.arena += arena as u64;
            a.walls.push(us);
            a.walk_calls += s.walk_calls;
            a.checked += s.checked;
            a.dag_cert += s.dag_cert;
            a.dag_fb += s.dag_fb;
            a.dag_ovf += s.dag_ovf;
            a.dag_max_ac = a.dag_max_ac.max(s.dag_max_ac);
            a.dag_us += s.dag_us;
            a.validate_us += s.validate_us;
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => a.fnc += 1,
                (GVerdict::Mate, None) => a.fmc += 1,
                (GVerdict::Unknown, _) => a.unk += 1,
                _ => {}
            }
        }
        verdicts.push(vs);
        a.walls.sort_unstable();
        let total: u128 = a.walls.iter().sum();
        println!(
            "{:>10}: FN={} FM={} unk={} visits={} arena={} wall_tot={}us med={} p95={} p99={} max={} walk_calls={} checked={} dag_cert={} dag_fb={} dag_ovf={} dag_max_ac={} dag_us={} validate_us={}",
            m.label, a.fnc, a.fmc, a.unk, a.visits, a.arena, total,
            pct(&a.walls, 0.5), pct(&a.walls, 0.95), pct(&a.walls, 0.99),
            a.walls.last().copied().unwrap_or(0), a.walk_calls, a.checked,
            a.dag_cert, a.dag_fb, a.dag_ovf, a.dag_max_ac, a.dag_us, a.validate_us
        );
    }
    // Divergence: walk-best (idx 2) vs dag-best (idx 3) and
    // vs dag-exact (idx 4), per graph.
    for (other, oname) in [(3usize, "dag-best"), (4usize, "dag-exact"), (5usize, "dag-wl"), (6usize, "dag-full")] {
        let mut div = 0u64;
        for (i, (a, b)) in verdicts[2].iter().zip(&verdicts[other]).enumerate() {
            if a != b {
                div += 1;
                if div <= 10 {
                    println!(
                        "DIVERGENCE {} vs walk-best: graph {} ({}) walk-best={a:?} {oname}={b:?} truth={:?}",
                        oname,
                        labels.get(i).copied().unwrap_or("?"),
                        name,
                        truths[i]
                    );
                }
            }
        }
        println!("divergences walk-best vs {oname}: {div}");
    }
}

fn dense(seed0: u64, n: u64, fwd: u32, back: u32, leaf: u32) -> Vec<Graph> {
    (seed0..seed0 + n)
        .map(|seed| {
            gen_graph(seed, &GenConfig {
                nodes: 30,
                alternating: true,
                forward_edge_permille: fwd,
                back_edge_permille: back,
                mate_leaf_permille: leaf,
                duplicate_edges: false,
            })
        })
        .collect()
}

fn main() {
    let which: Vec<String> = std::env::args().skip(1).collect();
    let want = |s: &str| which.is_empty() || which.iter().any(|w| w == s);
    if want("ghi") {
        let mut ghi = Vec::new();
        let mut labels = Vec::new();
        for pad in 0..=3usize {
            for seed in 0..200u64 {
                ghi.push(gen_ghi_biased(seed, pad));
                labels.push(Box::leak(format!("ghi pad={pad} seed={seed}").into_boxed_str()) as &str);
            }
        }
        scan("GHI family", &ghi, &labels, 50_000);
    }
    if want("mut") {
        let base = decode(GHI_COUNTEREXAMPLE);
        let mut muts = add_edge_mutations(&base);
        let n_add = muts.len();
        muts.extend(remove_edge_mutations(&base));
        let labels: Vec<&str> = (0..muts.len())
            .map(|i| if i < n_add { "add-edge" } else { "remove-edge" })
            .collect();
        scan("cx mutations", &muts, &labels, 50_000);
    }
    if want("rand14") {
        let mut rand = Vec::new();
        let mut labels = Vec::new();
        for seed in 0..500u64 {
            rand.push(gen_graph(seed, &GenConfig::shogi_like(14)));
            labels.push(Box::leak(format!("rand14 seed={seed}").into_boxed_str()) as &str);
        }
        scan("random n=14", &rand, &labels, 50_000);
    }
    if want("dense") {
        let labels: Vec<&str> =
            (0..30).map(|i| Box::leak(format!("dense seed={i}").into_boxed_str()) as &str).collect();
        scan("dense n=30 DEV", &dense(0, 30, 300, 800, 100), &labels, 50_000);
    }
    if want("fresh") {
        let labels: Vec<&str> = (0..30)
            .map(|i| Box::leak(format!("fresh-dense seed={}", 300_000 + i).into_boxed_str()) as &str)
            .collect();
        scan("dense n=30 FRESH", &dense(300_000, 30, 350, 700, 120), &labels, 50_000);
        let mut rand = Vec::new();
        let mut labels2 = Vec::new();
        for seed in 400_000..400_300u64 {
            rand.push(gen_graph(seed, &GenConfig::shogi_like(20)));
            labels2.push(Box::leak(format!("fresh-rand20 seed={seed}").into_boxed_str()) as &str);
        }
        scan("random n=20 FRESH", &rand, &labels2, 50_000);
    }
    if want("holdout") {
        let labels: Vec<&str> = (0..30)
            .map(|i| Box::leak(format!("holdout-dense seed={}", 100_000 + i).into_boxed_str()) as &str)
            .collect();
        scan("dense n=30 HOLDOUT", &dense(100_000, 30, 250, 900, 150), &labels, 50_000);
        let mut rand = Vec::new();
        let mut labels2 = Vec::new();
        for seed in 200_000..200_300u64 {
            rand.push(gen_graph(seed, &GenConfig::shogi_like(20)));
            labels2.push(Box::leak(format!("holdout-rand20 seed={seed}").into_boxed_str()) as &str);
        }
        scan("random n=20 HOLDOUT", &rand, &labels2, 50_000);
    }
}
