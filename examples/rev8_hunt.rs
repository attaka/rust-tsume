//! Cycle 8 adversarial review harness (rev8): differential
//! hunting over all SccIncrCertified flag combinations
//! against the exact reference, over structured corpora
//! (GHI family, counterexample mutations / permutations /
//! second-order mutations, entry-point failures, the F15
//! regression graph), plus a ground-truth cross-validation
//! section and a claim-6 section.
//!
//! Usage: rev8_hunt <structured|budgets|dense|claim6|truth>

use rust_tsume::oracle::{Graph, NodeKind};
use rust_tsume::soundness::{
    add_edge_mutations, check_distances, decode, encode, gen_ghi_biased, gen_graph,
    reference_solve, remove_edge_mutations, scc_exact_solve, DfpnConfig, GMode, GVerdict,
    GenConfig, GraphDfpn, SplitMix64, GHI_COUNTEREXAMPLE,
};
use std::io::Write;

#[derive(Clone, Copy)]
struct Cfg {
    label: &'static str,
    mode: GMode,
    diff: bool,
    no_exact: bool,
    hd_gate: bool,
    local_scc: bool,
}

const CERT_COMBOS: [Cfg; 8] = [
    Cfg { label: "cert(d---)", mode: GMode::SccIncrCertified, diff: false, no_exact: false, hd_gate: false, local_scc: false },
    Cfg { label: "cert(d+--)", mode: GMode::SccIncrCertified, diff: true, no_exact: false, hd_gate: false, local_scc: false },
    Cfg { label: "cert(d-+-)", mode: GMode::SccIncrCertified, diff: false, no_exact: true, hd_gate: false, local_scc: false },
    Cfg { label: "cert(d++-)", mode: GMode::SccIncrCertified, diff: true, no_exact: true, hd_gate: false, local_scc: false },
    Cfg { label: "cert(d--+)", mode: GMode::SccIncrCertified, diff: false, no_exact: false, hd_gate: true, local_scc: false },
    Cfg { label: "cert(d+-+)", mode: GMode::SccIncrCertified, diff: true, no_exact: false, hd_gate: true, local_scc: false },
    Cfg { label: "cert(d-++)", mode: GMode::SccIncrCertified, diff: false, no_exact: true, hd_gate: true, local_scc: false },
    Cfg { label: "cert(d+++) BEST", mode: GMode::SccIncrCertified, diff: true, no_exact: true, hd_gate: true, local_scc: false },
];

fn solve(g: &Graph, budget: u64, c: &Cfg) -> GVerdict {
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut s = GraphDfpn::with_mode(g, cfg, c.mode);
    s.set_cert_diff(c.diff);
    s.set_cert_no_exact(c.no_exact);
    s.set_cert_hd_gate(c.hd_gate);
    s.set_local_scc(c.local_scc);
    s.solve_root().0
}

/// Relabel nodes 1..n-1 by a random permutation (root fixed).
fn permute(g: &Graph, rng: &mut SplitMix64) -> Graph {
    let n = g.kinds.len();
    if n <= 2 {
        return g.clone();
    }
    let mut rest: Vec<usize> = (1..n).collect();
    for i in (1..rest.len()).rev() {
        let j = rng.below(i + 1);
        rest.swap(i, j);
    }
    let mut new_id = vec![0usize; n];
    for (new, &old) in rest.iter().enumerate() {
        new_id[old] = new + 1;
    }
    let mut kinds = vec![NodeKind::Or; n];
    let mut mate_leaf = vec![false; n];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    for old in 0..n {
        let nw = new_id[old];
        kinds[nw] = g.kinds[old];
        mate_leaf[nw] = g.mate_leaf[old];
        children[nw] = g.children[old].iter().map(|&c| new_id[c]).collect();
    }
    Graph { kinds, children, mate_leaf }
}

fn scan(name: &str, corpus: &[Graph], budget: u64, cfgs: &[Cfg], show: usize) {
    println!("=== {name}: {} graphs, budget {budget} ===", corpus.len());
    std::io::stdout().flush().ok();
    for c in cfgs {
        let (mut fnc, mut fmc, mut unk, mut decided) = (0u64, 0u64, 0u64, 0u64);
        let mut shown = 0usize;
        for g in corpus {
            let truth = reference_solve(g)[0];
            let v = solve(g, budget, c);
            match (v, truth) {
                (GVerdict::NoMate, Some(_)) => {
                    fnc += 1;
                    if shown < show {
                        shown += 1;
                        println!("  FN [{}] {}", c.label, encode(g));
                    }
                }
                (GVerdict::Mate, None) => {
                    fmc += 1;
                    if shown < show {
                        shown += 1;
                        println!("  FM [{}] {}", c.label, encode(g));
                    }
                }
                (GVerdict::Unknown, _) => unk += 1,
                _ => decided += 1,
            }
        }
        println!(
            "  {:>16}: FN={fnc} FM={fmc} unk={unk} decided_ok={decided}",
            c.label
        );
        std::io::stdout().flush().ok();
    }
}

fn ghi_family() -> Vec<Graph> {
    let mut v = Vec::new();
    for pad in 0..=3usize {
        for seed in 0..200u64 {
            v.push(gen_ghi_biased(seed, pad));
        }
    }
    v
}

fn cx_mutations() -> Vec<Graph> {
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut v = add_edge_mutations(&base);
    v.extend(remove_edge_mutations(&base));
    v
}

fn cx_second_order(samples: usize) -> Vec<Graph> {
    let base = decode(GHI_COUNTEREXAMPLE);
    let n = base.kinds.len();
    let mut rng = SplitMix64::new(0xC82E);
    let mut out = Vec::new();
    for _ in 0..samples {
        let mut g = base.clone();
        for _ in 0..2 {
            let u = rng.below(n);
            let c = rng.below(n);
            if !g.children[u].contains(&c) {
                g.children[u].push(c);
            }
        }
        out.push(g);
    }
    out
}

const ENTRY_POINT_FAILURES: [&str; 5] = [
    "O>1,2;A>3,4;A>5,6;O>7,8,0;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
    "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9,0;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
    "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13,0;A;A!",
    "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!>0",
    "O>1,2,0;A>3,4;A>5,6;O>7,8,0;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
];

const F15: &str = "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11,2;A>3;A!;O>13;A;A!";
const FAITH: &str = "O>1,2;A>3,4;A>5,10;O>6,8;O>12;O>7;A>5;A>3,10;A>9;A!;O>11;A!;A";

fn structured() {
    let mut cfgs: Vec<Cfg> = CERT_COMBOS.to_vec();
    cfgs.push(Cfg { label: "oracle-scc", mode: GMode::SccConditioned, diff: false, no_exact: false, hd_gate: false, local_scc: false });
    cfgs.push(Cfg { label: "CTRL-unsafe", mode: GMode::Unsafe, diff: false, no_exact: false, hd_gate: false, local_scc: false });
    cfgs.push(Cfg { label: "CTRL-naive-incr", mode: GMode::SccIncremental, diff: false, no_exact: false, hd_gate: false, local_scc: false });

    scan("GHI family", &ghi_family(), 50_000, &cfgs, 3);
    scan("cx mutations", &cx_mutations(), 50_000, &cfgs, 3);
    scan("cx 2nd-order add mutations (400 sampled)", &cx_second_order(400), 50_000, &cfgs, 3);

    let cx = decode(GHI_COUNTEREXAMPLE);
    let mut rng = SplitMix64::new(0x9E);
    let perms: Vec<Graph> = (0..200).map(|_| permute(&cx, &mut rng)).collect();
    scan("cx permutations", &perms, 50_000, &cfgs, 3);

    let f15 = decode(F15);
    let mut rng = SplitMix64::new(0xF15F);
    let mut f15c = vec![f15.clone()];
    f15c.extend((0..100).map(|_| permute(&f15, &mut rng)));
    scan("F15 graph + permutations", &f15c, 50_000, &cfgs, 3);

    let faith = decode(FAITH);
    let mut rng = SplitMix64::new(0xFA17F);
    let mut fc = vec![faith.clone()];
    fc.extend((0..50).map(|_| permute(&faith, &mut rng)));
    scan("faithfulness witness + permutations", &fc, 50_000, &cfgs, 3);

    let mut epc: Vec<Graph> = ENTRY_POINT_FAILURES.iter().map(|e| decode(e)).collect();
    let mut rng = SplitMix64::new(0xE9);
    for e in ENTRY_POINT_FAILURES {
        let g = decode(e);
        epc.extend((0..11).map(|_| permute(&g, &mut rng)));
    }
    scan("entry-point failures + permutations", &epc, 50_000, &cfgs, 3);

    let mut rng = SplitMix64::new(0x641);
    let mut gp = Vec::new();
    for seed in 0..50u64 {
        for pad in 0..2usize {
            gp.push(permute(&gen_ghi_biased(seed, pad), &mut rng));
        }
    }
    scan("GHI family permutations", &gp, 50_000, &cfgs, 3);
}

fn budgets() {
    let cfgs = [
        CERT_COMBOS[0], // base
        CERT_COMBOS[1], // diff
        CERT_COMBOS[3], // diff+noexact
        CERT_COMBOS[7], // best
    ];
    let mut corpus = cx_mutations();
    let cx = decode(GHI_COUNTEREXAMPLE);
    let mut rng = SplitMix64::new(0xB0D);
    corpus.extend((0..200).map(|_| permute(&cx, &mut rng)));
    for pad in 0..2usize {
        for seed in 0..100u64 {
            corpus.push(gen_ghi_biased(seed, pad));
        }
    }
    for budget in [2_000u64, 200_000] {
        scan("budget-varied structured subset", &corpus, budget, &cfgs, 3);
    }
}

fn dense() {
    let mut cfgs: Vec<Cfg> = CERT_COMBOS.to_vec();
    cfgs.push(Cfg { label: "oracle-scc", mode: GMode::SccConditioned, diff: false, no_exact: false, hd_gate: false, local_scc: false });
    let mut d24 = Vec::new();
    for seed in 0..30u64 {
        d24.push(gen_graph(seed, &GenConfig {
            nodes: 24, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 900, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    scan("dense n=24 back=900", &d24, 50_000, &cfgs, 3);
    let mut d30 = Vec::new();
    for seed in 0..6u64 {
        d30.push(gen_graph(seed, &GenConfig {
            nodes: 30, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    scan("dense n=30 back=800 (seeds 0..6)", &d30, 50_000, &cfgs, 3);
    // Non-alternating kinds + duplicate edges.
    let mut na = Vec::new();
    for seed in 0..150u64 {
        na.push(gen_graph(seed, &GenConfig {
            nodes: 16, alternating: false, forward_edge_permille: 300,
            back_edge_permille: 400, mate_leaf_permille: 120, duplicate_edges: true,
        }));
    }
    scan("nonalternating n=16 dup-edges", &na, 50_000, &cfgs, 3);
    let mut r14 = Vec::new();
    for seed in 0..500u64 {
        r14.push(gen_graph(seed, &GenConfig::shogi_like(14)));
    }
    scan("random shogi-like n=14", &r14, 50_000, &cfgs, 3);
    let mut r20 = Vec::new();
    for seed in 0..200u64 {
        r20.push(gen_graph(seed, &GenConfig::shogi_like(20)));
    }
    scan("random shogi-like n=20", &r20, 50_000, &cfgs, 3);
}

fn claim6() {
    let g = decode(F15);
    println!("reference_solve[0] = {:?}", reference_solve(&g)[0]);
    println!("scc_exact_solve[0] = {:?}", scc_exact_solve(&g)[0]);
    let modes = [
        ("SccConditioned", GMode::SccConditioned),
        ("SccIncremental", GMode::SccIncremental),
        ("Unsafe", GMode::Unsafe),
        ("FullHistory", GMode::FullHistory),
        ("SccIncrDropAll", GMode::SccIncrDropAll),
        ("SccIncrGeneration", GMode::SccIncrGeneration),
    ];
    for (label, mode) in modes {
        let c = Cfg { label, mode, diff: false, no_exact: false, hd_gate: false, local_scc: false };
        println!("{label:>22}: {:?}", solve(&g, 50_000, &c));
    }
    for c in CERT_COMBOS {
        println!("{:>22}: {:?}", c.label, solve(&g, 50_000, &c));
    }
    for c in CERT_COMBOS {
        let mut c2 = c;
        c2.local_scc = true;
        println!("{:>22}+local_scc: {:?}", c.label, solve(&g, 50_000, &c2));
    }
    for budget in [2_000u64, 200_000, 1_000_000] {
        println!("cert-best budget {budget}: {:?}", solve(&g, budget, &CERT_COMBOS[7]));
        println!("cert-base budget {budget}: {:?}", solve(&g, budget, &CERT_COMBOS[0]));
    }
}

fn truth() {
    let mut corpora: Vec<(&str, Vec<Graph>)> = vec![
        ("GHI family", ghi_family()),
        ("cx mutations", cx_mutations()),
        ("cx 2nd-order", cx_second_order(400)),
    ];
    let mut d24 = Vec::new();
    for seed in 0..30u64 {
        d24.push(gen_graph(seed, &GenConfig {
            nodes: 24, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 900, mate_leaf_permille: 100, duplicate_edges: false,
        }));
    }
    corpora.push(("dense n=24", d24));
    for (name, corpus) in &corpora {
        let (mut agree, mut cert_ok, mut bad) = (0u64, 0u64, 0u64);
        for g in corpus {
            let r = reference_solve(g);
            let e = scc_exact_solve(g);
            if r[0] == e[0] {
                agree += 1;
            } else {
                bad += 1;
                if bad <= 3 {
                    println!("  TRUTH DISAGREE {name}: ref={:?} exact={:?} {}", r[0], e[0], encode(g));
                }
            }
            if check_distances(g, &r) {
                cert_ok += 1;
            } else {
                println!("  REFERENCE FAILS check_distances {name}: {}", encode(g));
            }
        }
        println!("{name}: {} graphs, ref==exact on root: {agree}, check_distances(ref) ok: {cert_ok}", corpus.len());
        std::io::stdout().flush().ok();
    }
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_else(|| "structured".into());
    match arg.as_str() {
        "structured" => structured(),
        "budgets" => budgets(),
        "dense" => dense(),
        "claim6" => claim6(),
        "truth" => truth(),
        other => eprintln!("unknown section {other}"),
    }
}
