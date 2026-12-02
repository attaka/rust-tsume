//! Adversarial probe for N1 Certified DisproofDag (independent review).
//! Not part of the implementation; exercises only public APIs.

use rust_tsume::oracle::{Graph, NodeKind};
use rust_tsume::shortest::graph_model::{
    check_cert_tree, solve_graph_within, CertTree, DisproofCert, GraphSharedBounds, GraphVerdict,
};
use rust_tsume::shortest::MateLen;
use rust_tsume::soundness::{
    add_edge_mutations, decode, encode, gen_ghi_biased, gen_graph, mate_within,
    reference_solve, remove_edge_mutations, GenConfig, GHI_COUNTEREXAMPLE,
};

fn g(spec: &str) -> Graph {
    decode(spec)
}

fn part_a_checker_probes() {
    println!("== Part A: checker in isolation ==");
    // A1: Rep leaf for a MATE_LEAF gid at top level.
    // Graph: node 1 is And + mate_leaf. Tree Rep(1), req={1}.
    let graph = g("O>1;A!");
    let bounds = GraphSharedBounds::for_graph(&graph);
    let acc = check_cert_tree(
        &graph,
        &bounds,
        &CertTree::Rep(1),
        1,
        MateLen::from_plies(3),
        &[1],
    );
    println!("A1 Rep(mate_leaf gid=1) top-level accepted = {acc}  [claim would be FALSE: mate in 0]");

    // A1b: Rep leaf for mate_leaf as child of an Or node via req.
    // 0 Or -> [1(mate!), 2(empty And)]; a disproof of 0 is FALSE (child 1 mates in 1).
    let graph2 = g("O>1,2;A!;A");
    let bounds2 = GraphSharedBounds::for_graph(&graph2);
    let tree2 = CertTree::Or {
        gid: 0,
        children: vec![(1, CertTree::Rep(1)), (2, CertTree::Empty)],
    };
    let acc2 = check_cert_tree(&graph2, &bounds2, &tree2, 0, MateLen::from_plies(1), &[1]);
    println!("A1b Or[Rep(mate child via req), Empty] accepted = {acc2}  [claim FALSE: mate_within(0,1)=true is {}]", mate_within(&graph2, 0, 1));

    // A2: Bounded leaf at remaining > 0 must reject.
    let graph3 = g("O>1;A>2;A");
    let b3 = GraphSharedBounds::for_graph(&graph3);
    let acc3 = check_cert_tree(&graph3, &b3, &CertTree::Bounded, 0, MateLen::from_plies(2), &[]);
    println!("A2 Bounded at horizon 2 accepted = {acc3} [expect false]");

    // A3: UNBOUNDED horizon with a Bounded leaf must reject.
    let acc4 = check_cert_tree(&graph3, &b3, &CertTree::Bounded, 0, MateLen::UNBOUNDED, &[]);
    println!("A3 Bounded under UNBOUNDED accepted = {acc4} [expect false]");

    // A4: MINUS_1 horizon must reject everything.
    let acc5 = check_cert_tree(
        &graph3,
        &b3,
        &CertTree::Empty,
        2,
        MateLen::MINUS_1,
        &[],
    );
    println!("A4 Empty under MINUS_1 accepted = {acc5} [expect false]");

    // A5: CertRef with empty store must reject.
    let acc6 = check_cert_tree(&graph3, &b3, &CertTree::CertRef, 0, MateLen::from_plies(1), &[]);
    println!("A5 CertRef with empty store accepted = {acc6} [expect false]");

    // A6: Bound leaf for mate_leaf gid (no bounds entry exists) must reject.
    let acc7 = check_cert_tree(
        &graph,
        &bounds,
        &CertTree::Bound(MateLen::UNBOUNDED),
        1,
        MateLen::UNBOUNDED,
        &[],
    );
    println!("A6 Bound(UNBOUNDED) for mate gid, no entry, accepted = {acc7} [expect false]");

    // A7: Rep leaf where target is a genuine ancestor in the walk (positive control).
    // 5 And -> [7]; 7 Or -> [3]; Rep(3) with req={3} (existing regression shape).
    let mut kinds = vec![NodeKind::And; 8];
    kinds[7] = NodeKind::Or;
    kinds[3] = NodeKind::Or;
    let mut children = vec![Vec::new(); 8];
    children[5] = vec![7];
    children[7] = vec![3];
    let graph8 = Graph { kinds, children, mate_leaf: vec![false; 8] };
    let b8 = GraphSharedBounds::for_graph(&graph8);
    let tree8 = CertTree::And {
        gid: 5,
        child: Box::new((7, CertTree::Or { gid: 7, children: vec![(3, CertTree::Rep(3))] })),
    };
    let ok_full = check_cert_tree(&graph8, &b8, &tree8, 5, MateLen::from_plies(2), &[3]);
    let ok_shrunk = check_cert_tree(&graph8, &b8, &tree8, 5, MateLen::from_plies(2), &[]);
    println!("A7 positive control full req accepted={ok_full} [expect true], shrunk accepted={ok_shrunk} [expect false]");

    // A8: horizon off-by-one: chain of length 2 disproof ending in Bounded.
    // 0 Or->[1], 1 And->[2], 2 Or->[] is Empty (real leaf). Use Bounded at depth 2:
    // horizon exactly 2 should accept (Bounded at remaining 0), horizon 3 should reject
    // (Bounded would be reached at remaining 1).
    let graph9 = g("O>1;A>2;O>3;A");
    let b9 = GraphSharedBounds::for_graph(&graph9);
    let tree9 = CertTree::Or {
        gid: 0,
        children: vec![(1, CertTree::And {
            gid: 1,
            child: Box::new((2, CertTree::Or {
                gid: 2,
                children: vec![(3, CertTree::Bounded)],
            })),
        })],
    };
    // Note: node 2 is Or with child 3; Bounded stands for child 3 at remaining h-3.
    let a_h3 = check_cert_tree(&graph9, &b9, &tree9, 0, MateLen::from_plies(3), &[]);
    let a_h4 = check_cert_tree(&graph9, &b9, &tree9, 0, MateLen::from_plies(4), &[]);
    let a_h2 = check_cert_tree(&graph9, &b9, &tree9, 0, MateLen::from_plies(2), &[]);
    println!("A8 Bounded-at-leaf-depth3: horizon3={a_h3} [expect true], horizon4={a_h4} [expect false], horizon2={a_h2} [expect false]");
}

#[derive(Default, Clone, Copy)]
struct FuzzAgg {
    queries: u64,
    fn_: u64,
    fm: u64,
    unk: u64,
    hits: u64,
    conv: u64,
    stored: u64,
    recheck_fail: u64,
    store_invariant_fail: u64,
    vanish_fail: u64,
}

fn tree_has_impure_leaf(t: &CertTree) -> bool {
    match t {
        CertTree::Bounded | CertTree::Bound(_) | CertTree::CertRef => true,
        CertTree::Empty | CertTree::Rep(_) => false,
        CertTree::Or { children, .. } => children.iter().any(|(_, c)| tree_has_impure_leaf(c)),
        CertTree::And { child, .. } => tree_has_impure_leaf(&child.1),
    }
}

fn check_store_invariants(graph: &Graph, bounds: &GraphSharedBounds, agg: &mut FuzzAgg, ctx: &str) {
    for c in bounds.certs() {
        // I1: req non-empty, deduped, in range, gid in range.
        let mut rq = c.req.clone();
        rq.sort_unstable();
        rq.dedup();
        if c.req.is_empty() || rq != c.req || c.gid >= graph.kinds.len()
            || c.req.iter().any(|&x| x >= graph.kinds.len())
        {
            agg.store_invariant_fail += 1;
            println!("STORE-INVARIANT req/gid violated ctx={ctx} cert gid={} req={:?}", c.gid, c.req);
        }
        // I2: horizon not MINUS_1 / UNBOUNDED_PLUS_1.
        if c.horizon == MateLen::MINUS_1 || c.horizon == MateLen::UNBOUNDED_PLUS_1 {
            agg.store_invariant_fail += 1;
            println!("STORE-INVARIANT horizon violated ctx={ctx} gid={}", c.gid);
        }
        // I3: UNBOUNDED horizon => tree leaf-pure (no Bounded/Bound/CertRef).
        if c.horizon.is_unbounded() && tree_has_impure_leaf(&c.tree) {
            agg.store_invariant_fail += 1;
            println!("STORE-INVARIANT unbounded-but-impure ctx={ctx} gid={} tree={:?}", c.gid, c.tree);
        }
        // I4: stored cert still passes the checker against the CURRENT bounds
        // (monotone-store revalidation).
        if !check_cert_tree(graph, bounds, &c.tree, c.gid, c.horizon, &c.req) {
            agg.recheck_fail += 1;
            println!("RECHECK-FAIL ctx={ctx} gid={} horizon={:?} req={:?}", c.gid, c.horizon, c.req);
        }
    }
}

fn cert_geq_replacement(old: &DisproofCert, certs: &[DisproofCert]) -> bool {
    // old cert may vanish only if some current cert for same gid is at least
    // as strong in the admit_cert sense (horizon >=, req subset).
    certs.iter().any(|n| {
        n.gid == old.gid && n.horizon >= old.horizon
            && n.req.iter().all(|x| old.req.contains(x))
            && n.req.len() <= old.req.len()
    }) || certs.iter().any(|n| n == old)
}

fn run_ladder(graph: &Graph, name: &str, roots: &[usize], depths: &[u32], ascending: bool, agg: &mut FuzzAgg) {
    let mut bounds = GraphSharedBounds::for_graph(graph);
    bounds.set_certs_enabled(true);
    let mut prev_certs: Vec<DisproofCert> = Vec::new();
    let mut ds: Vec<u32> = depths.to_vec();
    if ascending {
        ds.reverse();
    }
    for &root in roots {
        for &d in &ds {
            let out = solve_graph_within(graph, root, d, &mut bounds, 50_000);
            agg.queries += 1;
            agg.hits += out.cert_hits;
            agg.conv += out.cert_conversions;
            agg.stored += out.certs_stored as u64;
            match out.verdict {
                GraphVerdict::Proven(p) => {
                    if !mate_within(graph, root, d) || p > d {
                        agg.fm += 1;
                        println!("FALSE-MATE name={name} root={root} d={d} p={p} graph={}", encode(graph));
                    }
                }
                GraphVerdict::DisprovenWithin { .. } => {
                    if mate_within(graph, root, d) {
                        agg.fn_ += 1;
                        println!("FALSE-NOMATE name={name} root={root} d={d} graph={}", encode(graph));
                    }
                }
                GraphVerdict::Unknown => agg.unk += 1,
            }
            // Store invariants + vanishing check after every solve.
            check_store_invariants(graph, &bounds, agg, name);
            for old in &prev_certs {
                if !cert_geq_replacement(old, bounds.certs()) {
                    agg.vanish_fail += 1;
                    println!("CERT-VANISH name={name} root={root} d={d} old gid={} horizon={:?} req={:?}", old.gid, old.horizon, old.req);
                }
            }
            prev_certs = bounds.certs().to_vec();
        }
    }
}

fn part_b_fuzz() {
    println!("== Part B: differential fuzz (certs ON vs reference) ==");
    let mut agg = FuzzAgg::default();
    let depths: Vec<u32> = vec![34, 21, 13, 8, 5, 3, 2, 1];
    let mut corpora: Vec<(String, Vec<Graph>)> = Vec::new();

    let ghi = decode(GHI_COUNTEREXAMPLE);
    let mut ghi_family = vec![ghi.clone()];
    ghi_family.extend(add_edge_mutations(&ghi));
    ghi_family.extend(remove_edge_mutations(&ghi));
    corpora.push(("ghi+mut".into(), ghi_family));

    let biased: Vec<Graph> = (0..30u64)
        .flat_map(|s| (0..=3usize).map(move |p| gen_ghi_biased(s * 7 + 1, p)))
        .collect();
    corpora.push(("ghi_biased".into(), biased));

    let shogi: Vec<Graph> = (0..150u64).map(|s| gen_graph(s, &GenConfig::shogi_like(14))).collect();
    corpora.push(("shogi14".into(), shogi));

    let shogi20: Vec<Graph> = (700_000..700_060u64).map(|s| gen_graph(s, &GenConfig::shogi_like(20))).collect();
    corpora.push(("shogi20-holdout".into(), shogi20));

    let dense_cfg = GenConfig {
        nodes: 16, alternating: true, forward_edge_permille: 300,
        back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
    };
    let dense: Vec<Graph> = (0..80u64).map(|s| gen_graph(s + 5000, &dense_cfg)).collect();
    corpora.push(("dense16".into(), dense));

    let cyc_cfg = GenConfig {
        nodes: 12, alternating: true, forward_edge_permille: 200,
        back_edge_permille: 450, mate_leaf_permille: 200, duplicate_edges: true,
    };
    let cyc: Vec<Graph> = (0..120u64).map(|s| gen_graph(s + 9000, &cyc_cfg)).collect();
    corpora.push(("cycle-dup12".into(), cyc));

    let nonalt_cfg = GenConfig {
        nodes: 12, alternating: false, forward_edge_permille: 300,
        back_edge_permille: 300, mate_leaf_permille: 150, duplicate_edges: false,
    };
    let nonalt: Vec<Graph> = (0..80u64).map(|s| gen_graph(s + 20000, &nonalt_cfg)).collect();
    corpora.push(("nonalt12".into(), nonalt));

    // Handcrafted cyclic graphs (decode format), incl. loop-then-mate shapes.
    let hand: Vec<Graph> = [
        "O>1;A>0,2;A!",                       // loop 0<->1 plus mate child
        "O>1;A>2;O>1,3;A!",                   // cycle 1->2->1 and mate via 3
        "O>1,4;A>2;O>3;A!;A>5;O>4",           // two cycles, one mate leaf
        "O>1;A>2,3;O>1;A",                    // pure cycle + empty And
        "O>1;A>1",                            // self loop And
        "O>0,1;A!",                           // self loop Or + mate
        "O>1;A>2;O>3,2;A!;O>4;A>5;O>6,4;A!",  // chain with back edges
        "O>1,2;A>3;O>3;A>4,0;O",              // confluent cycles, empty Or leaf
    ]
    .iter()
    .map(|s| decode(s))
    .collect();
    corpora.push(("handcrafted".into(), hand));

    for (name, graphs) in &corpora {
        for (gi, graph) in graphs.iter().enumerate() {
            let n = graph.kinds.len();
            if n == 0 {
                continue;
            }
            let _ = reference_solve(graph); // ensure reference itself runs
            let roots: Vec<usize> = (0..n).collect();
            let sub = format!("{name}#{gi}");
            run_ladder(graph, &sub, &roots, &depths, false, &mut agg);
            run_ladder(graph, &sub, &roots, &depths, true, &mut agg);
        }
        println!("  corpus {name} done: queries={} FN={} FM={} unk={} hits={} conv={} stored={} recheck_fail={} store_inv_fail={} vanish={}",
            agg.queries, agg.fn_, agg.fm, agg.unk, agg.hits, agg.conv, agg.stored, agg.recheck_fail, agg.store_invariant_fail, agg.vanish_fail);
    }
    println!("TOTAL queries={} FN={} FM={} unk={} hits={} conv={} stored={} recheck_fail={} store_inv_fail={} vanish={}",
        agg.queries, agg.fn_, agg.fm, agg.unk, agg.hits, agg.conv, agg.stored, agg.recheck_fail, agg.store_invariant_fail, agg.vanish_fail);
}

fn part_c_more_fuzz() {
    println!("== Part C: heavier fuzz (dense n=30 holdout-style, larger depths) ==");
    let mut agg = FuzzAgg::default();
    let depths: Vec<u32> = vec![62, 55, 34, 21, 13, 8, 5, 3];
    let dense30 = GenConfig {
        nodes: 30, alternating: true, forward_edge_permille: 300,
        back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
    };
    let graphs: Vec<Graph> = (700_000..700_040u64).map(|s| gen_graph(s, &dense30)).collect();
    for (gi, graph) in graphs.iter().enumerate() {
        let roots: Vec<usize> = (0..graph.kinds.len()).step_by(3).collect();
        run_ladder(graph, &format!("dense30#{gi}"), &roots, &depths, false, &mut agg);
        run_ladder(graph, &format!("dense30#{gi}"), &roots, &depths, true, &mut agg);
    }
    // Non-alternating dense with self loops galore.
    let wild = GenConfig {
        nodes: 18, alternating: false, forward_edge_permille: 350,
        back_edge_permille: 600, mate_leaf_permille: 250, duplicate_edges: true,
    };
    let graphs2: Vec<Graph> = (0..60u64).map(|s| gen_graph(s + 424_242, &wild)).collect();
    for (gi, graph) in graphs2.iter().enumerate() {
        let roots: Vec<usize> = (0..graph.kinds.len()).collect();
        run_ladder(graph, &format!("wild18#{gi}"), &roots, &depths, false, &mut agg);
        run_ladder(graph, &format!("wild18#{gi}"), &roots, &depths, true, &mut agg);
    }
    println!("PARTC TOTAL queries={} FN={} FM={} unk={} hits={} conv={} stored={} recheck_fail={} store_inv_fail={} vanish={}",
        agg.queries, agg.fn_, agg.fm, agg.unk, agg.hits, agg.conv, agg.stored, agg.recheck_fail, agg.store_invariant_fail, agg.vanish_fail);
}

fn main() {
    match std::env::var("PROBE_PART").as_deref() {
        Ok("C") => part_c_more_fuzz(),
        Ok("A") => part_a_checker_probes(),
        _ => {
            part_a_checker_probes();
            part_b_fuzz();
        }
    }
}
