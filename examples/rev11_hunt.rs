//! Adversarial review hunt for Cycle 11 signature-
//! inclusion reuse (claims 1-3). Independent of
//! incl_eval: verdicts checked against reference_solve,
//! completeness diffed against the baseline config on
//! the SAME graph and budget, and any false verdict is
//! shrunk with the crate shrinker under the same config.
//!
//! Subcommands: main | budgets | trust | interact

use rust_tsume::oracle::{Graph, NodeKind};
use rust_tsume::soundness::{
    add_edge_mutations, decode, encode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, shrink, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cfg {
    Base,
    Incl,
    InclDec,
    InclDecWalk,
    InclDecNx,
    InclDecHd,
    InclDecTrust,
    InclTrust,
    InclTrustNv,
    Rev,
    RevTrust,
    RevTrustNv,
    InclDecSb2,
    InclDecLocal,
    InclTrustNx,
}

impl Cfg {
    fn name(self) -> &'static str {
        match self {
            Cfg::Base => "base",
            Cfg::Incl => "incl",
            Cfg::InclDec => "incl_dec",
            Cfg::InclDecWalk => "incl_dec_walk",
            Cfg::InclDecNx => "incl_dec_nx",
            Cfg::InclDecHd => "incl_dec_hd",
            Cfg::InclDecTrust => "incl_dec_trust",
            Cfg::InclTrust => "incl_trust",
            Cfg::InclTrustNv => "incl_trust_nv",
            Cfg::Rev => "rev",
            Cfg::RevTrust => "rev_trust",
            Cfg::RevTrustNv => "rev_trust_nv",
            Cfg::InclDecSb2 => "incl_dec_sb2",
            Cfg::InclDecLocal => "incl_dec_local",
            Cfg::InclTrustNx => "incl_trust_nx",
        }
    }
}

fn configure(s: &mut GraphDfpn, c: Cfg) {
    match c {
        Cfg::Base => {
            s.set_cert_dag(true);
        }
        Cfg::Incl => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
        }
        Cfg::InclDec => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
        }
        Cfg::InclDecWalk => {
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
        }
        Cfg::InclDecNx => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_cert_no_exact(true);
        }
        Cfg::InclDecHd => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_cert_hd_gate(true);
            s.set_cert_diff(true);
        }
        Cfg::InclDecTrust => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_cert_incl_trust(true);
        }
        Cfg::InclTrust => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_trust(true);
        }
        Cfg::InclTrustNv => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_trust(true);
            s.set_cert_incl_trust_naive(true);
        }
        Cfg::Rev => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse_rev(true);
        }
        Cfg::RevTrust => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse_rev(true);
            s.set_cert_incl_trust(true);
        }
        Cfg::RevTrustNv => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse_rev(true);
            s.set_cert_incl_trust(true);
            s.set_cert_incl_trust_naive(true);
        }
        Cfg::InclDecSb2 => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_sig_bound(2);
        }
        Cfg::InclDecLocal => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_decided_only(true);
            s.set_local_scc(true);
        }
        Cfg::InclTrustNx => {
            s.set_cert_dag(true);
            s.set_cert_incl_reuse(true);
            s.set_cert_incl_trust(true);
            s.set_cert_no_exact(true);
        }
    }
}

fn solve(g: &Graph, c: Cfg, budget: u64) -> (GVerdict, u64, u64) {
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
    configure(&mut s, c);
    let (v, _) = s.solve_root();
    (v, s.incl_hits, s.trust_fires.get())
}

fn is_false(v: GVerdict, truth: Option<u32>) -> Option<&'static str> {
    match (v, truth) {
        (GVerdict::NoMate, Some(_)) => Some("FalseNoMate"),
        (GVerdict::Mate, None) => Some("FalseMate"),
        _ => None,
    }
}

#[derive(Default)]
struct Agg {
    fn_: u32,
    fm: u32,
    unk: u32,
    hits: u64,
    tfires: u64,
}

/// Run one config over a corpus; diff completeness
/// against Cfg::Base on the same graphs/budget. Any
/// false verdict is printed with its encoding and a
/// shrunk reproducer.
fn run_corpus(label: &str, corpus: &[Graph], ids: &[String], c: Cfg, budget: u64) {
    let mut a = Agg::default();
    let mut comp_viol: Vec<String> = Vec::new();
    let mut definite_disagree: Vec<String> = Vec::new();
    for (i, g) in corpus.iter().enumerate() {
        let truth = reference_solve(g)[0];
        let (v, hits, tf) = solve(g, c, budget);
        a.hits += hits;
        a.tfires += tf;
        match (v, truth) {
            (GVerdict::NoMate, Some(_)) => a.fn_ += 1,
            (GVerdict::Mate, None) => a.fm += 1,
            (GVerdict::Unknown, _) => a.unk += 1,
            _ => {}
        }
        if let Some(kind) = is_false(v, truth) {
            println!(
                "FALSE {kind} cfg={} corpus={} id={} budget={} truth={:?} enc={}",
                c.name(),
                label,
                ids[i],
                budget,
                truth,
                encode(g)
            );
            // Shrink under the same configuration.
            let cc = c;
            let shrunk = shrink(g, |cand| {
                let (cv, _, _) = solve(cand, cc, budget);
                is_false(cv, reference_solve(cand)[0]) == Some(kind)
            });
            println!(
                "  SHRUNK {kind} cfg={} nodes={} enc={}",
                c.name(),
                shrunk.kinds.len(),
                encode(&shrunk)
            );
        }
        // Completeness / agreement diff vs baseline.
        if c != Cfg::Base {
            let (bv, _, _) = solve(g, Cfg::Base, budget);
            if bv != GVerdict::Unknown && v == GVerdict::Unknown {
                comp_viol.push(ids[i].clone());
            }
            if bv != GVerdict::Unknown && v != GVerdict::Unknown && bv != v {
                definite_disagree.push(format!(
                    "{} base={:?} cfg={:?} truth={:?}",
                    ids[i], bv, v, truth
                ));
            }
        }
    }
    println!(
        "RESULT cfg={} corpus={} n={} budget={} FN={} FM={} UNK={} incl_hits={} trust_fires={} comp_viol={} definite_disagree={}",
        c.name(),
        label,
        corpus.len(),
        budget,
        a.fn_,
        a.fm,
        a.unk,
        a.hits,
        a.tfires,
        comp_viol.len(),
        definite_disagree.len()
    );
    for x in comp_viol.iter().take(5) {
        println!("  COMP-VIOL cfg={} corpus={} id={}", c.name(), label, x);
    }
    for x in definite_disagree.iter().take(5) {
        println!("  DISAGREE cfg={} corpus={} {}", c.name(), label, x);
    }
}

/// Tile `copies` of `base` under a fresh root at index 0
/// (root kind selectable). Forces >=64 decided entries
/// so dag_certify engages, and deep cones.
fn tile(base: &Graph, copies: usize, and_root: bool) -> Graph {
    let n = base.kinds.len();
    let total = 1 + copies * n;
    let mut kinds = vec![NodeKind::Or; total];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); total];
    let mut mate_leaf = vec![false; total];
    kinds[0] = if and_root { NodeKind::And } else { NodeKind::Or };
    for c in 0..copies {
        let off = 1 + c * n;
        children[0].push(off);
        for i in 0..n {
            kinds[off + i] = base.kinds[i];
            mate_leaf[off + i] = base.mate_leaf[i];
            children[off + i] = base.children[i].iter().map(|&x| off + x).collect();
        }
    }
    Graph { kinds, children, mate_leaf }
}

/// Prepend a fresh Or root whose children are the old
/// root, optionally duplicated (same child twice).
fn prepend_root(base: &Graph, dup: bool) -> Graph {
    let n = base.kinds.len();
    let mut kinds = vec![NodeKind::Or; n + 1];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
    let mut mate_leaf = vec![false; n + 1];
    children[0] = if dup { vec![1, 1] } else { vec![1] };
    for i in 0..n {
        kinds[i + 1] = base.kinds[i];
        mate_leaf[i + 1] = base.mate_leaf[i];
        children[i + 1] = base.children[i].iter().map(|&x| x + 1).collect();
    }
    Graph { kinds, children, mate_leaf }
}

struct Corpus {
    label: String,
    graphs: Vec<Graph>,
    ids: Vec<String>,
}

fn corpora() -> Vec<Corpus> {
    let mut out: Vec<Corpus> = Vec::new();
    let ghi: Vec<Graph> = (0..800u64).map(|s| gen_ghi_biased(s, 0)).collect();
    out.push(Corpus {
        label: "ghi0".into(),
        ids: (0..800).map(|s| format!("seed{s}")).collect(),
        graphs: ghi,
    });
    let ghi1: Vec<Graph> = (0..800u64).map(|s| gen_ghi_biased(s, 1)).collect();
    out.push(Corpus {
        label: "ghi1".into(),
        ids: (0..800).map(|s| format!("seed{s}")).collect(),
        graphs: ghi1,
    });
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    let nmut = muts.len();
    out.push(Corpus {
        label: "mutations".into(),
        ids: (0..nmut).map(|i| format!("mut{i}")).collect(),
        graphs: muts,
    });
    let rnd: Vec<Graph> = (0..500u64)
        .map(|s| gen_graph(s, &GenConfig::shogi_like(14)))
        .collect();
    out.push(Corpus {
        label: "random14".into(),
        ids: (0..500).map(|s| format!("seed{s}")).collect(),
        graphs: rnd,
    });
    let rnd2: Vec<Graph> = (5000..5500u64)
        .map(|s| gen_graph(s, &GenConfig::shogi_like(14)))
        .collect();
    out.push(Corpus {
        label: "random14-fresh".into(),
        ids: (5000..5500).map(|s| format!("seed{s}")).collect(),
        graphs: rnd2,
    });
    let dense30_cfg = GenConfig {
        nodes: 30,
        alternating: true,
        forward_edge_permille: 250,
        back_edge_permille: 900,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    let dense30: Vec<Graph> = (0..30u64).map(|s| gen_graph(s, &dense30_cfg)).collect();
    out.push(Corpus {
        label: "dense30".into(),
        ids: (0..30).map(|s| format!("seed{s}")).collect(),
        graphs: dense30,
    });
    let cliff_cfg = GenConfig {
        nodes: 26,
        alternating: true,
        forward_edge_permille: 900,
        back_edge_permille: 900,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    let cliff: Vec<Graph> = (0..24u64).map(|s| gen_graph(s, &cliff_cfg)).collect();
    out.push(Corpus {
        label: "cliff26".into(),
        ids: (0..24).map(|s| format!("seed{s}")).collect(),
        graphs: cliff,
    });
    let dense20_cfg = GenConfig {
        nodes: 20,
        alternating: true,
        forward_edge_permille: 900,
        back_edge_permille: 900,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    let dense20: Vec<Graph> = (0..100u64).map(|s| gen_graph(s, &dense20_cfg)).collect();
    out.push(Corpus {
        label: "dense20-900".into(),
        ids: (0..100).map(|s| format!("seed{s}")).collect(),
        graphs: dense20,
    });
    // Tiled / duplicated constructions.
    let mut tg: Vec<Graph> = Vec::new();
    let mut tids: Vec<String> = Vec::new();
    for copies in [4usize, 8] {
        for and_root in [false, true] {
            tg.push(tile(&base, copies, and_root));
            tids.push(format!("tile-ghi-c{copies}-and{and_root}"));
        }
    }
    for s in 0..20u64 {
        let g = gen_ghi_biased(s, 0);
        tg.push(tile(&g, 6, false));
        tids.push(format!("tile-ghi{s}-or"));
        tg.push(tile(&g, 6, true));
        tids.push(format!("tile-ghi{s}-and"));
    }
    tg.push(prepend_root(&base, true));
    tids.push("prepend-dup-ghi".into());
    tg.push(prepend_root(&base, false));
    tids.push("prepend-ghi".into());
    out.push(Corpus { label: "tiled".into(), graphs: tg, ids: tids });
    out
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "main".to_string());
    let cs = corpora();
    match mode.as_str() {
        "main" => {
            for c in [Cfg::Base, Cfg::InclDec, Cfg::Incl, Cfg::InclDecWalk, Cfg::Rev] {
                for corp in &cs {
                    run_corpus(&corp.label, &corp.graphs, &corp.ids, c, 50_000);
                }
            }
        }
        "budgets" => {
            for budget in [300u64, 2_000, 8_000, 200_000] {
                for c in [Cfg::InclDec, Cfg::InclDecWalk] {
                    for corp in &cs {
                        if !matches!(
                            corp.label.as_str(),
                            "ghi0" | "mutations" | "cliff26" | "tiled" | "dense20-900"
                        ) {
                            continue;
                        }
                        // The walk certifier cliffs on
                        // cliff26 at high budgets (E11);
                        // keep the 200k tier for it to the
                        // DAG config only, and skip walk
                        // on dense20-900 at 200k as well.
                        if budget == 200_000 {
                            if corp.label == "cliff26" && c == Cfg::InclDecWalk {
                                continue;
                            }
                            if corp.label == "dense20-900" && c == Cfg::InclDecWalk {
                                continue;
                            }
                        }
                        run_corpus(&corp.label, &corp.graphs, &corp.ids, c, budget);
                    }
                }
            }
        }
        "trust" => {
            for c in [
                Cfg::InclTrust,
                Cfg::InclTrustNv,
                Cfg::InclDecTrust,
                Cfg::RevTrust,
                Cfg::RevTrustNv,
            ] {
                for corp in &cs {
                    run_corpus(&corp.label, &corp.graphs, &corp.ids, c, 50_000);
                }
            }
        }
        "trustbudgets" => {
            for budget in [300u64, 2_000, 8_000] {
                for c in [
                    Cfg::InclTrust,
                    Cfg::InclTrustNv,
                    Cfg::InclDecTrust,
                    Cfg::RevTrust,
                    Cfg::RevTrustNv,
                    Cfg::InclDecNx,
                    Cfg::InclTrustNx,
                ] {
                    for corp in &cs {
                        if matches!(
                            corp.label.as_str(),
                            "ghi0" | "cliff26" | "dense20-900" | "dense30" | "tiled"
                        ) {
                            run_corpus(&corp.label, &corp.graphs, &corp.ids, c, budget);
                        }
                    }
                }
            }
        }
        "interact" => {
            for c in [Cfg::InclDecNx, Cfg::InclDecHd, Cfg::InclDecSb2, Cfg::InclDecLocal] {
                for corp in &cs {
                    run_corpus(&corp.label, &corp.graphs, &corp.ids, c, 50_000);
                }
            }
        }
        "muthunt" => {
            // Mutations of trap/cliff graphs under the
            // trust arms: if trust-accepted derivations
            // are not genuine, some mutation flips the
            // true verdict while the trust verdict lags.
            let ghi = decode(GHI_COUNTEREXAMPLE);
            let mut gm = add_edge_mutations(&ghi);
            gm.extend(remove_edge_mutations(&ghi));
            let ngm = gm.len();
            let gcorpus = Corpus {
                label: "ghi-mutations".into(),
                ids: (0..ngm).map(|i| format!("gmut{i}")).collect(),
                graphs: gm,
            };
            for c in [
                Cfg::InclTrust,
                Cfg::InclTrustNv,
                Cfg::InclDecTrust,
                Cfg::RevTrust,
                Cfg::RevTrustNv,
            ] {
                for budget in [300u64, 2_000, 50_000] {
                    run_corpus(&gcorpus.label, &gcorpus.graphs, &gcorpus.ids, c, budget);
                }
            }
            let cliff_cfg = GenConfig {
                nodes: 26,
                alternating: true,
                forward_edge_permille: 900,
                back_edge_permille: 900,
                mate_leaf_permille: 150,
                duplicate_edges: false,
            };
            for seed in [17u64, 23] {
                let g0 = gen_graph(seed, &cliff_cfg);
                let mut ms = add_edge_mutations(&g0);
                ms.extend(remove_edge_mutations(&g0));
                let nms = ms.len();
                let mc = Corpus {
                    label: format!("seed{seed}-mutations"),
                    ids: (0..nms).map(|i| format!("smut{i}")).collect(),
                    graphs: ms,
                };
                for c in [Cfg::InclTrust, Cfg::InclTrustNv, Cfg::RevTrustNv, Cfg::InclDec] {
                    for budget in [300u64, 3_000] {
                        run_corpus(&mc.label, &mc.graphs, &mc.ids, c, budget);
                    }
                }
            }
        }
        "probe17" => {
            let cfg = GenConfig {
                nodes: 26,
                alternating: true,
                forward_edge_permille: 900,
                back_edge_permille: 900,
                mate_leaf_permille: 150,
                duplicate_edges: false,
            };
            for seed in [17u64, 23] {
                let g = gen_graph(seed, &cfg);
                let truth = reference_solve(&g)[0];
                println!("PROBE seed{seed} truth={truth:?} enc={}", encode(&g));
                for c in [
                    Cfg::Base,
                    Cfg::InclDec,
                    Cfg::Incl,
                    Cfg::InclTrust,
                    Cfg::InclTrustNv,
                    Cfg::RevTrustNv,
                ] {
                    for budget in [300u64, 3_000, 50_000] {
                        let cfgd = DfpnConfig { budget, stopgap: false, share: true };
                        let mut s =
                            GraphDfpn::with_mode(&g, cfgd, GMode::SccIncrCertified);
                        configure(&mut s, c);
                        let (v, visits) = s.solve_root();
                        println!(
                            "  cfg={} budget={budget} verdict={v:?} visits={visits} hits={} tfires={} arena={}",
                            c.name(),
                            s.incl_hits,
                            s.trust_fires.get(),
                            s.arena_len()
                        );
                    }
                }
            }
        }
        "revonly" => {
            for corp in &cs {
                run_corpus(&corp.label, &corp.graphs, &corp.ids, Cfg::Rev, 50_000);
            }
        }
        "verify" => {
            // Deterministic re-check + shrink of the
            // completeness violations found in `main`.
            for seed in [73u64, 5339, 5390] {
                let g = gen_graph(seed, &GenConfig::shogi_like(14));
                let truth = reference_solve(&g)[0];
                let (bv, _, _) = solve(&g, Cfg::Base, 50_000);
                let (iv, hits, _) = solve(&g, Cfg::InclDec, 50_000);
                println!(
                    "VERIFY seed{seed} truth={truth:?} base={bv:?} incl_dec={iv:?} incl_hits={hits} enc={}",
                    encode(&g)
                );
                if bv != GVerdict::Unknown && iv == GVerdict::Unknown {
                    let shrunk = shrink(&g, |cand| {
                        let (b2, _, _) = solve(cand, Cfg::Base, 50_000);
                        let (i2, _, _) = solve(cand, Cfg::InclDec, 50_000);
                        b2 != GVerdict::Unknown && i2 == GVerdict::Unknown
                    });
                    let (b3, _, _) = solve(&shrunk, Cfg::Base, 50_000);
                    let (i3, h3, _) = solve(&shrunk, Cfg::InclDec, 50_000);
                    println!(
                        "  SHRUNK-COMP nodes={} truth={:?} base={b3:?} incl_dec={i3:?} incl_hits={h3} enc={}",
                        shrunk.kinds.len(),
                        reference_solve(&shrunk)[0],
                        encode(&shrunk)
                    );
                }
            }
        }
        other => {
            eprintln!("unknown mode {other}");
            std::process::exit(2);
        }
    }
    println!("HUNT DONE mode={mode}");
}
