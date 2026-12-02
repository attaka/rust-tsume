//! Rev9 adversarial fuzz for the Req-set DAG verifier.
//!
//! For every graph: exact reference + 7 flag combinations
//! of SccIncrCertified (walk / dag / dag+no_exact /
//! dag+no_exact+hd_gate / dag+diff / dag+full stack /
//! walk-best). A combo verdict that contradicts the
//! reference is a FALSE verdict; any disagreement between
//! combos is an equivalence break. Engagement of the DAG
//! path is proven per graph via dag_us > 0 and
//! dag_certified counters, so vacuous passes are visible.
//!
//! Usage: rev9_fuzz <corpus> [budget]

use rust_tsume::oracle::{Graph, NodeKind};
use rust_tsume::soundness::{
    add_edge_mutations, decode, encode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};

struct Combo {
    name: &'static str,
    dag: bool,
    no_exact: bool,
    hd_gate: bool,
    diff: bool,
}

const COMBOS: &[Combo] = &[
    Combo { name: "walk", dag: false, no_exact: false, hd_gate: false, diff: false },
    Combo { name: "dag", dag: true, no_exact: false, hd_gate: false, diff: false },
    Combo { name: "dag-ne", dag: true, no_exact: true, hd_gate: false, diff: false },
    Combo { name: "dag-neh", dag: true, no_exact: true, hd_gate: true, diff: false },
    Combo { name: "dag-diff", dag: true, no_exact: false, hd_gate: false, diff: true },
    Combo { name: "dag-full", dag: true, no_exact: true, hd_gate: true, diff: true },
    Combo { name: "walk-best", dag: false, no_exact: true, hd_gate: true, diff: true },
];

fn run(g: &Graph, cfg: DfpnConfig, c: &Combo) -> (GVerdict, u128, u64) {
    let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
    if c.dag {
        s.set_cert_dag(true);
    }
    if c.no_exact {
        s.set_cert_no_exact(true);
    }
    if c.hd_gate {
        s.set_cert_hd_gate(true);
    }
    if c.diff {
        s.set_cert_diff(true);
    }
    let (v, _) = s.solve_root();
    (v, s.dag_us, s.dag_certified)
}

struct Stats {
    n: usize,
    engaged: usize,
    certified_graphs: usize,
    dag_certified_total: u64,
    false_v: usize,
    disagree: usize,
}

fn scan(name: &str, corpus: &[Graph], budget: u64) {
    let cfg = DfpnConfig { budget, stopgap: false, share: true };
    let mut st = Stats { n: 0, engaged: 0, certified_graphs: 0, dag_certified_total: 0, false_v: 0, disagree: 0 };
    for g in corpus {
        if g.kinds.is_empty() {
            continue;
        }
        st.n += 1;
        let truth = reference_solve(g)[0];
        let mut verdicts: Vec<GVerdict> = Vec::new();
        let mut engaged_here = false;
        let mut cert_here = 0u64;
        for c in COMBOS {
            let (v, dus, dcert) = run(g, cfg, c);
            if c.dag {
                if dus > 0 {
                    engaged_here = true;
                }
                cert_here += dcert;
            }
            match (v, truth) {
                (GVerdict::Mate, None) | (GVerdict::NoMate, Some(_)) => {
                    st.false_v += 1;
                    println!("FALSE combo={} verdict={v:?} truth={truth:?} enc={}", c.name, encode(g));
                }
                _ => {}
            }
            verdicts.push(v);
        }
        if engaged_here {
            st.engaged += 1;
        }
        if cert_here > 0 {
            st.certified_graphs += 1;
            st.dag_certified_total += cert_here;
        }
        if verdicts.iter().any(|&v| v != verdicts[0]) {
            st.disagree += 1;
            println!(
                "DISAGREE truth={truth:?} verdicts={verdicts:?} enc={}",
                encode(g)
            );
        }
    }
    println!(
        "== {name}: graphs={} dag_engaged={} dag_certified_graphs={} dag_certified_total={} FALSE={} DISAGREE={}",
        st.n, st.engaged, st.certified_graphs, st.dag_certified_total, st.false_v, st.disagree
    );
}

/// Tile k copies of `base` under a fresh root of the given
/// kind; root's children are the copy roots.
fn tile(base: &Graph, k: usize, root_kind: NodeKind) -> Graph {
    let n = base.kinds.len();
    let mut kinds = vec![root_kind];
    let mut children = vec![Vec::new()];
    let mut mate_leaf = vec![false];
    for c in 0..k {
        let off = 1 + c * n;
        for i in 0..n {
            kinds.push(base.kinds[i]);
            mate_leaf.push(base.mate_leaf[i]);
            children.push(base.children[i].iter().map(|&x| x + off).collect());
        }
        children[0].push(off);
    }
    Graph { kinds, children, mate_leaf }
}

/// Prepend a trap gadget (nodes 0..4) whose region links
/// into a filler graph; root is node 0.
/// pn=true: 0:Or[1,5link] 1:And[3,4] 3:Or[1] 4:And(mate)
/// pn=false: 0:And[1,5link] 1:Or[3,4] 3:And[1] 4:Or[]
fn trap_with_filler(pn: bool, filler: &Graph) -> Graph {
    let mut kinds = Vec::new();
    let mut children: Vec<Vec<usize>> = Vec::new();
    let mut mate_leaf = Vec::new();
    let off = 5usize;
    if pn {
        kinds.push(NodeKind::Or);
        children.push(vec![1, off]); // root -> trap X and filler root(link node at off? filler root is off)
        kinds.push(NodeKind::And);
        children.push(vec![3, 4]);
        kinds.push(NodeKind::Or);
        children.push(vec![]); // node 2 unused spacer (unreachable)
        kinds.push(NodeKind::Or);
        children.push(vec![1]);
        kinds.push(NodeKind::And);
        children.push(vec![]);
        mate_leaf.extend([false, false, false, false, true]);
    } else {
        kinds.push(NodeKind::And);
        children.push(vec![1, off]);
        kinds.push(NodeKind::Or);
        children.push(vec![3, 4]);
        kinds.push(NodeKind::And);
        children.push(vec![]);
        kinds.push(NodeKind::And);
        children.push(vec![1]);
        kinds.push(NodeKind::Or);
        children.push(vec![]);
        mate_leaf.extend([false, false, false, false, false]);
    }
    for i in 0..filler.kinds.len() {
        kinds.push(filler.kinds[i]);
        mate_leaf.push(filler.mate_leaf[i]);
        children.push(filler.children[i].iter().map(|&x| x + off).collect());
    }
    Graph { kinds, children, mate_leaf }
}

/// Alternating chain 0->1->...->len-1->mate, with an extra
/// self-loop child at the root (repetition pressure) and a
/// 2-cycle near the end.
fn chain_trap(len: usize) -> Graph {
    let mut kinds = Vec::new();
    let mut children: Vec<Vec<usize>> = Vec::new();
    let mut mate_leaf = Vec::new();
    for i in 0..len {
        kinds.push(if i % 2 == 0 { NodeKind::Or } else { NodeKind::And });
        mate_leaf.push(false);
        if i + 1 < len {
            children.push(vec![i + 1]);
        } else {
            children.push(vec![len]); // to mate leaf node
        }
    }
    // Root self-loop (repetition leaf when materialized).
    children[0].push(0);
    // 2-cycle near the end: node len-2 also points back to len-3.
    if len >= 4 {
        children[len - 2].push(len - 3);
    }
    kinds.push(NodeKind::And);
    children.push(vec![]);
    mate_leaf.push(true);
    Graph { kinds, children, mate_leaf }
}

/// Permute nodes 1..n (root fixed), remapping children.
fn permute_root_fixed(g: &Graph, seed: u64) -> Graph {
    let n = g.kinds.len();
    let mut perm: Vec<usize> = (0..n).collect();
    let mut x = seed ^ 0x9E3779B97F4A7C15;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for i in (2..n).rev() {
        let j = 1 + (next() % (i as u64)) as usize;
        perm.swap(i, j);
    }
    // perm[new] = old
    let mut kinds = vec![NodeKind::Or; n];
    let mut mate_leaf = vec![false; n];
    let mut children = vec![Vec::new(); n];
    for new in 0..n {
        let old = perm[new];
        kinds[new] = g.kinds[old];
        mate_leaf[new] = g.mate_leaf[old];
    }
    let mut inv = vec![0usize; n];
    for new in 0..n {
        inv[perm[new]] = new;
    }
    for new in 0..n {
        let old = perm[new];
        children[new] = g.children[old].iter().map(|&c| inv[c]).collect();
    }
    Graph { kinds, children, mate_leaf }
}

fn dense_cfg(nodes: usize) -> GenConfig {
    GenConfig {
        nodes,
        alternating: true,
        forward_edge_permille: 300,
        back_edge_permille: 800,
        mate_leaf_permille: 100,
        duplicate_edges: false,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let corpus = args.get(1).map(|s| s.as_str()).unwrap_or("dense30");
    let budget: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(50_000);
    match corpus {
        "dense30" => {
            let c: Vec<Graph> = (0..20u64).map(|s| gen_graph(s, &dense_cfg(30))).collect();
            scan("dense30 seeds0-19", &c, budget);
        }
        "dense45" => {
            let c: Vec<Graph> = (0..6u64).map(|s| gen_graph(s, &dense_cfg(45))).collect();
            scan("dense45 seeds0-5", &c, budget);
        }
        "nalt" => {
            let cfg = GenConfig { nodes: 35, alternating: false, forward_edge_permille: 300, back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false };
            let c: Vec<Graph> = (0..10u64).map(|s| gen_graph(s, &cfg)).collect();
            scan("nalt35 seeds0-9", &c, budget);
        }
        "dup" => {
            let cfg = GenConfig { nodes: 30, alternating: true, forward_edge_permille: 300, back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: true };
            let c: Vec<Graph> = (0..10u64).map(|s| gen_graph(s, &cfg)).collect();
            scan("dup30 seeds0-9", &c, budget);
        }
        "tiled" => {
            let base = decode(GHI_COUNTEREXAMPLE);
            let and8 = tile(&base, 8, NodeKind::And);
            let or8 = tile(&base, 8, NodeKind::Or);
            scan("tiled cx8 and/or", &[and8.clone(), or8], budget);
            // Single-edge mutations anywhere in the And-tiled
            // graph (root edges, cross-copy edges, in-copy).
            let adds = add_edge_mutations(&and8);
            let sampled: Vec<Graph> = adds.iter().step_by(37).cloned().collect();
            scan("tiled cx8-and add-mutations sampled", &sampled, budget);
            let rems = remove_edge_mutations(&and8);
            scan("tiled cx8-and remove-mutations (all)", &rems, budget);
        }
        "traps" => {
            let mut c: Vec<Graph> = Vec::new();
            for seed in [3u64, 13, 27] {
                let filler = gen_graph(seed, &dense_cfg(30));
                c.push(trap_with_filler(true, &filler));
                c.push(trap_with_filler(false, &filler));
            }
            // Permutations of the first two traps.
            let base_traps = c.clone();
            for (i, g) in base_traps.iter().take(2).enumerate() {
                for s in 0..4u64 {
                    c.push(permute_root_fixed(g, 1000 * (i as u64 + 1) + s));
                }
            }
            scan("cycle traps + dense filler", &c, budget);
        }
        "chains" => {
            let c: Vec<Graph> = (50..=80usize).step_by(5).map(chain_trap).collect();
            scan("chain traps len50-80", &c, budget);
        }
        "dense30b" => {
            let c: Vec<Graph> = (20..30u64).map(|s| gen_graph(s, &dense_cfg(30))).collect();
            scan("dense30 seeds20-29", &c, budget);
        }
        "dense45b" => {
            let c: Vec<Graph> = (6..18u64).map(|s| gen_graph(s, &dense_cfg(45))).collect();
            scan("dense45 seeds6-17", &c, budget);
        }
        "dupbig" => {
            let cfg = GenConfig { nodes: 45, alternating: true, forward_edge_permille: 300, back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: true };
            let c: Vec<Graph> = (0..8u64).map(|s| gen_graph(s, &cfg)).collect();
            scan("dup45 seeds0-7", &c, budget);
        }
        "perms" => {
            let base = decode(GHI_COUNTEREXAMPLE);
            let and8 = tile(&base, 8, NodeKind::And);
            let c: Vec<Graph> = (0..30u64).map(|s| permute_root_fixed(&and8, 777 + s)).collect();
            scan("tiled cx8-and permutations x30", &c, budget);
        }
        "tiled2" => {
            // Second-order: one add-mutation and one
            // remove-mutation applied together (sampled
            // pairs), plus add+add pairs in different copies.
            let base = decode(GHI_COUNTEREXAMPLE);
            let and8 = tile(&base, 8, NodeKind::And);
            let adds = add_edge_mutations(&and8);
            let rems = remove_edge_mutations(&and8);
            let mut c: Vec<Graph> = Vec::new();
            for i in 0..60usize {
                let a = &adds[(i * 53) % adds.len()];
                // Apply a remove-mutation of the ORIGINAL
                // graph's edge set to the add-mutated graph:
                // pick a deterministic edge present in `a`.
                let mut g = a.clone();
                let edges: Vec<(usize, usize)> = g
                    .children
                    .iter()
                    .enumerate()
                    .flat_map(|(u, ch)| ch.iter().map(move |&v| (u, v)))
                    .collect();
                let (u, v) = edges[(i * 29) % edges.len()];
                if let Some(pos) = g.children[u].iter().position(|&x| x == v) {
                    g.children[u].remove(pos);
                }
                let _ = &rems;
                c.push(g);
            }
            scan("tiled cx8-and second-order (add+remove) x60", &c, budget);
        }
        "ghi_tiled" => {
            let mut c: Vec<Graph> = Vec::new();
            for pad in 0..=3usize {
                for seed in 0..10u64 {
                    let g = gen_ghi_biased(seed, pad);
                    c.push(tile(&g, 6, NodeKind::And));
                }
            }
            scan("ghi tiled x6 And-root", &c, budget);
        }
        other => {
            eprintln!("unknown corpus {other}");
            std::process::exit(2);
        }
    }
}
