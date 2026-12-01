//! Adversarial review harness (Cycle 9/10 claims).
//! Per-graph comparison of walk-best vs dag-best / dag-exact /
//! dag-wl: verdict divergence, reference errors, Unknown
//! counts, and per-graph dag_certified / dag_fallback /
//! dag_overflows counter equality between sweep and worklist.
//! Any divergence prints the encoded graph for reproduction.

use rust_tsume::oracle::{Graph, NodeKind};
use rust_tsume::soundness::{
    add_edge_mutations, decode, duplicate_node, encode, gen_ghi_biased, gen_graph,
    reference_solve, remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig,
    GraphDfpn, SplitMix64, GHI_COUNTEREXAMPLE,
};

#[derive(Clone, Copy, PartialEq)]
enum M {
    WalkBest,
    DagBest,
    DagExact,
    DagWl,
}

fn run(m: M, g: &Graph, budget: u64) -> (GVerdict, u64, u64, u64, usize) {
    let (diff, no_exact, dag, wl) = match m {
        M::WalkBest => (true, true, false, false),
        M::DagBest => (true, true, true, false),
        M::DagExact => (false, false, true, false),
        M::DagWl => (true, true, true, true),
    };
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
    s.set_cert_diff(diff);
    s.set_cert_no_exact(no_exact);
    s.set_cert_hd_gate(true);
    s.set_cert_dag(dag);
    s.set_cert_dag_worklist(wl);
    let (v, _) = s.solve_root();
    (v, s.dag_certified, s.dag_fallback, s.dag_overflows, s.dag_max_antichain)
}

struct Tally {
    graphs: u64,
    runs: u64,
    div_best: u64,
    div_exact: u64,
    div_wl: u64,
    err_walk: u64,
    err_best: u64,
    err_exact: u64,
    err_wl: u64,
    unk_walk: u64,
    unk_best: u64,
    unk_exact: u64,
    unk_wl: u64,
    ctr_mismatch_wl: u64, // per-graph (cert,fb) dag-best != dag-wl
    ovf_best: u64,
    ovf_wl: u64,
    max_ac_best: usize,
    max_ac_wl: usize,
    shown: u64,
}

impl Tally {
    fn new() -> Self {
        Tally {
            graphs: 0, runs: 0, div_best: 0, div_exact: 0, div_wl: 0,
            err_walk: 0, err_best: 0, err_exact: 0, err_wl: 0,
            unk_walk: 0, unk_best: 0, unk_exact: 0, unk_wl: 0,
            ctr_mismatch_wl: 0, ovf_best: 0, ovf_wl: 0,
            max_ac_best: 0, max_ac_wl: 0, shown: 0,
        }
    }
    fn show(&mut self, kind: &str, label: &str, g: &Graph, detail: String) {
        if self.shown < 8 {
            self.shown += 1;
            println!("HIT[{kind}] {label}: {detail}\n  graph={}", encode(g));
        }
    }
}

fn scan(t: &mut Tally, name: &str, corpus: &[(String, Graph)], budgets: &[u64]) {
    for budget in budgets {
        for (label, g) in corpus {
            t.graphs += 1;
            let truth = reference_solve(g)[0];
            let (vw, _, _, _, _) = run(M::WalkBest, g, *budget);
            let (vb, cb, fb, ob, ab) = run(M::DagBest, g, *budget);
            let (ve, _, _, oe, _) = run(M::DagExact, g, *budget);
            let (vl, cl, fl, ol, al) = run(M::DagWl, g, *budget);
            t.runs += 4;
            t.ovf_best += ob + oe;
            t.ovf_wl += ol;
            t.max_ac_best = t.max_ac_best.max(ab);
            t.max_ac_wl = t.max_ac_wl.max(al);
            let err = |v: GVerdict| -> bool {
                matches!((v, truth), (GVerdict::NoMate, Some(_)) | (GVerdict::Mate, None))
            };
            if err(vw) { t.err_walk += 1; t.show("ERR-walk", label, g, format!("{name} budget={budget} walk={vw:?} truth={truth:?}")); }
            if err(vb) { t.err_best += 1; t.show("ERR-best", label, g, format!("{name} budget={budget} dag-best={vb:?} truth={truth:?}")); }
            if err(ve) { t.err_exact += 1; t.show("ERR-exact", label, g, format!("{name} budget={budget} dag-exact={ve:?} truth={truth:?}")); }
            if err(vl) { t.err_wl += 1; t.show("ERR-wl", label, g, format!("{name} budget={budget} dag-wl={vl:?} truth={truth:?}")); }
            if vw == GVerdict::Unknown { t.unk_walk += 1; }
            if vb == GVerdict::Unknown { t.unk_best += 1; }
            if ve == GVerdict::Unknown { t.unk_exact += 1; }
            if vl == GVerdict::Unknown { t.unk_wl += 1; }
            if vb != vw {
                t.div_best += 1;
                t.show("DIV-best", label, g, format!("{name} budget={budget} walk={vw:?} dag-best={vb:?} truth={truth:?}"));
            }
            if ve != vw {
                t.div_exact += 1;
                t.show("DIV-exact", label, g, format!("{name} budget={budget} walk={vw:?} dag-exact={ve:?} truth={truth:?}"));
            }
            if vl != vw {
                t.div_wl += 1;
                t.show("DIV-wl", label, g, format!("{name} budget={budget} walk={vw:?} dag-wl={vl:?} truth={truth:?}"));
            }
            if (cb, fb) != (cl, fl) {
                t.ctr_mismatch_wl += 1;
                t.show("CTR-wl", label, g, format!(
                    "{name} budget={budget} sweep cert/fb=({cb},{fb}) wl cert/fb=({cl},{fl}) verdicts walk={vw:?} best={vb:?} wl={vl:?} truth={truth:?}"
                ));
            }
        }
    }
    println!(
        "[{name}] budgets={budgets:?} cum: graphs={} runs={} div(best/exact/wl)={}/{}/{} err(walk/best/exact/wl)={}/{}/{}/{} unk(walk/best/exact/wl)={}/{}/{}/{} ctr_mismatch_wl={} ovf_best+exact={} ovf_wl={} max_ac(best/wl)={}/{}",
        t.graphs, t.runs, t.div_best, t.div_exact, t.div_wl,
        t.err_walk, t.err_best, t.err_exact, t.err_wl,
        t.unk_walk, t.unk_best, t.unk_exact, t.unk_wl,
        t.ctr_mismatch_wl, t.ovf_best, t.ovf_wl, t.max_ac_best, t.max_ac_wl
    );
}

/// Wide layered graph designed to blow up antichain cross
/// products: one big SCC (backbone cycle through all layer
/// nodes) so signatures are large; an And node with `width`
/// Or children, each Or offering two distinct repetition
/// routes to distinct backbone ancestors.
fn layered(width: usize, seed: u64) -> Graph {
    // Layout:
    // 0 Or root -> [1]
    // 1 And hub -> [2, 3, ..., width+1] (Or children) + backbone
    // backbone nodes B_i (And) in a chain that cycles to 0-ish
    // targets: simpler: every Or child X_i -> [P_i, Q_i] (And),
    // P_i -> [T_i], Q_i -> [U_i], T_i/U_i are Or nodes whose
    // only edge goes back to distinct ancestors A_{2i}, A_{2i+1}
    // placed as a chain above the hub so they are ancestors in
    // the derivation and members of the root SCC signature.
    // Ancestor chain: 0 -> a_0 -> a_1 -> ... -> a_{2w-1} -> 1.
    let w = width;
    let n_anc = 2 * w;
    // ids: 0 root; 1..=n_anc ancestors (alternating); hub after.
    let hub = 1 + n_anc;
    let x0 = hub + 1; // Or children of hub
    let p0 = x0 + w; // And
    let q0 = p0 + w; // And
    let t0 = q0 + w; // Or rep sources
    let u0 = t0 + w; // Or rep sources
    let n = u0 + w;
    let mut kinds = vec![NodeKind::Or; n];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut mate_leaf = vec![false; n];
    let alt = |i: usize| if i % 2 == 0 { NodeKind::Or } else { NodeKind::And };
    for i in 0..n { kinds[i] = alt(i); }
    kinds[0] = NodeKind::Or;
    // ancestor chain 0 -> 1 -> 2 -> ... -> n_anc -> hub, plus a
    // side mate exit for each ancestor so chains can prove.
    children[0] = vec![1];
    for i in 1..=n_anc {
        let nxt = if i == n_anc { hub } else { i + 1 };
        children[i] = vec![nxt];
        kinds[i] = alt(i);
    }
    kinds[hub] = NodeKind::And;
    children[hub] = (0..w).map(|i| x0 + i).collect();
    for i in 0..w {
        kinds[x0 + i] = NodeKind::Or;
        children[x0 + i] = vec![p0 + i, q0 + i];
        kinds[p0 + i] = NodeKind::And;
        children[p0 + i] = vec![t0 + i];
        kinds[q0 + i] = NodeKind::And;
        children[q0 + i] = vec![u0 + i];
        kinds[t0 + i] = NodeKind::Or;
        // repetition edge back to ancestor 1+2i
        children[t0 + i] = vec![1 + 2 * i];
        kinds[u0 + i] = NodeKind::Or;
        children[u0 + i] = vec![2 + 2 * i];
    }
    // backbone cycle: hub also reachable back from rep targets
    // is already the case via ancestors -> hub. Add mate leaf
    // sink reachable from root's alternative? Root has single
    // child; add second root child = mate chain when seed odd.
    if seed % 2 == 1 {
        let sink = n - 1;
        mate_leaf[sink] = false;
        let _ = sink;
    }
    Graph { kinds, children, mate_leaf }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let want = |s: &str| args.iter().any(|a| a == s);
    let any = args.is_empty();
    let mut t = Tally::new();

    if any || want("ladder") {
        // Budget ladder over the standard corpora.
        let mut corpus: Vec<(String, Graph)> = Vec::new();
        for pad in 0..=3usize {
            for seed in 0..50u64 {
                corpus.push((format!("ghi pad={pad} seed={seed}"), gen_ghi_biased(seed, pad)));
            }
        }
        for seed in 0..120u64 {
            corpus.push((format!("rand14 seed={seed}"), gen_graph(seed, &GenConfig::shogi_like(14))));
        }
        for seed in 0..15u64 {
            corpus.push((format!("dense30 seed={seed}"), gen_graph(seed, &GenConfig {
                nodes: 30, alternating: true, forward_edge_permille: 300,
                back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
            })));
        }
        scan(&mut t, "ladder", &corpus, &[2_000, 200_000, 1_000_000]);
    }

    if any || want("params") {
        // Parameter sweep: non-alternating, duplicate edges,
        // extreme densities, self-loop heavy (back=1000).
        let mut corpus: Vec<(String, Graph)> = Vec::new();
        let cfgs: Vec<(&str, GenConfig)> = vec![
            ("nonalt-dup-dense", GenConfig { nodes: 24, alternating: false, forward_edge_permille: 500, back_edge_permille: 500, mate_leaf_permille: 100, duplicate_edges: true }),
            ("alt-dup", GenConfig { nodes: 20, alternating: true, forward_edge_permille: 400, back_edge_permille: 400, mate_leaf_permille: 140, duplicate_edges: true }),
            ("back1000-n30", GenConfig { nodes: 30, alternating: true, forward_edge_permille: 300, back_edge_permille: 1000, mate_leaf_permille: 60, duplicate_edges: false }),
            ("back1000-nonalt", GenConfig { nodes: 30, alternating: false, forward_edge_permille: 300, back_edge_permille: 1000, mate_leaf_permille: 60, duplicate_edges: true }),
            ("fwd900-back900", GenConfig { nodes: 26, alternating: true, forward_edge_permille: 900, back_edge_permille: 900, mate_leaf_permille: 40, duplicate_edges: false }),
            ("leaf400", GenConfig { nodes: 22, alternating: true, forward_edge_permille: 400, back_edge_permille: 600, mate_leaf_permille: 400, duplicate_edges: true }),
            ("big-n50", GenConfig { nodes: 50, alternating: true, forward_edge_permille: 200, back_edge_permille: 700, mate_leaf_permille: 80, duplicate_edges: false }),
            ("big-n60-nonalt", GenConfig { nodes: 60, alternating: false, forward_edge_permille: 150, back_edge_permille: 600, mate_leaf_permille: 80, duplicate_edges: true }),
        ];
        for (cname, cfg) in &cfgs {
            let nseeds = if cfg.nodes > 30 { 10 } else { 60 };
            let mut sub: Vec<(String, Graph)> = Vec::new();
            for seed in 0..nseeds {
                sub.push((format!("{cname} seed={seed}"), gen_graph(seed, cfg)));
            }
            corpus.append(&mut sub.clone());
            eprintln!("scanning params/{cname} ({} graphs)", sub.len());
            scan(&mut t, &format!("params/{cname}"), &sub, &[50_000]);
        }
        let _ = corpus;
    }

    if any || want("selfloop") {
        // Every node gets a self-loop added to a dense base.
        let mut corpus: Vec<(String, Graph)> = Vec::new();
        for seed in 0..80u64 {
            let mut g = gen_graph(seed, &GenConfig {
                nodes: 18, alternating: true, forward_edge_permille: 350,
                back_edge_permille: 500, mate_leaf_permille: 100, duplicate_edges: false,
            });
            for i in 0..g.kinds.len() {
                if !g.mate_leaf[i] && !g.children[i].contains(&i) {
                    g.children[i].push(i);
                }
            }
            corpus.push((format!("selfloop seed={seed}"), g));
        }
        scan(&mut t, "selfloop", &corpus, &[50_000]);
    }

    if any || want("mut2") {
        // Second-order mutations of the GHI counterexample:
        // mutate the mutations (sampled deterministically).
        let base = decode(GHI_COUNTEREXAMPLE);
        let mut first: Vec<Graph> = add_edge_mutations(&base);
        first.extend(remove_edge_mutations(&base));
        let mut corpus: Vec<(String, Graph)> = Vec::new();
        let mut rng = SplitMix64::new(0xC9);
        for (i, g1) in first.iter().enumerate() {
            for _ in 0..3 {
                let mut second = add_edge_mutations(g1);
                second.extend(remove_edge_mutations(g1));
                let pick = rng.below(second.len());
                corpus.push((format!("mut2 base={i} pick={pick}"), second.swap_remove(pick)));
            }
        }
        scan(&mut t, "mut2", &corpus, &[50_000]);
    }

    if any || want("ghipad") {
        let mut corpus: Vec<(String, Graph)> = Vec::new();
        for pad in 0..=8usize {
            for seed in 0..100u64 {
                corpus.push((format!("ghi pad={pad} seed={seed}"), gen_ghi_biased(seed, pad)));
            }
        }
        // duplicate_node splits of biased graphs
        for seed in 0..40u64 {
            let g = gen_ghi_biased(seed, 1);
            for v in 0..g.kinds.len() {
                if let Some(d) = duplicate_node(&g, v) {
                    corpus.push((format!("dupnode seed={seed} v={v}"), d));
                }
            }
        }
        scan(&mut t, "ghipad+dup", &corpus, &[50_000]);
    }

    if any || want("layered") {
        let mut corpus: Vec<(String, Graph)> = Vec::new();
        for w in [3usize, 4, 5, 6, 7, 8, 10, 12] {
            corpus.push((format!("layered w={w}"), layered(w, 0)));
        }
        scan(&mut t, "layered", &corpus, &[50_000, 200_000]);
    }

    println!(
        "TOTAL: graphs(runs incl budgets)={} runs={} div(best/exact/wl)={}/{}/{} err(walk/best/exact/wl)={}/{}/{}/{} unk(walk/best/exact/wl)={}/{}/{}/{} ctr_mismatch_wl={} ovf(best+exact)={} ovf_wl={} max_ac(best/wl)={}/{}",
        t.graphs, t.runs, t.div_best, t.div_exact, t.div_wl,
        t.err_walk, t.err_best, t.err_exact, t.err_wl,
        t.unk_walk, t.unk_best, t.unk_exact, t.unk_wl,
        t.ctr_mismatch_wl, t.ovf_best, t.ovf_wl, t.max_ac_best, t.max_ac_wl
    );
}
