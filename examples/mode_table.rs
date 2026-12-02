//! Per-mode causal table (E12): ONE mode per process so
//! VmHWM is attributable. Args: n fwd back seed budget
//! mode(walk|dag|oracle) [timeout handled by caller].
//! Prints one CSV line:
//! mode,verdict,visits,steps,arena,unique_keys,sig_calls,
//! validations,recompute(cert_rec|dag_pops),dag_cert,
//! dag_fb,wall_ms,vmhwm_kb,max_scc,edges

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    gen_graph, reference_solve, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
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

fn max_scc(g: &Graph) -> usize {
    // Tarjan via the crate's SCC of the reference module:
    // reuse scc_exact_solve's internals indirectly — here a
    // simple iterative Kosaraju on the gid graph.
    let n = g.kinds.len();
    let mut rev: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (v, ch) in g.children.iter().enumerate() {
        for &c in ch {
            if c < n {
                rev[c].push(v);
            }
        }
    }
    let mut seen = vec![false; n];
    let mut order = Vec::new();
    for s in 0..n {
        if seen[s] {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(s, 0)];
        seen[s] = true;
        while let Some(&(v, i)) = stack.last() {
            if i < g.children[v].len() {
                stack.last_mut().unwrap().1 += 1;
                let c = g.children[v][i];
                if c < n && !seen[c] {
                    seen[c] = true;
                    stack.push((c, 0));
                }
            } else {
                order.push(v);
                stack.pop();
            }
        }
    }
    let mut comp = vec![usize::MAX; n];
    let mut best = 0usize;
    for &s in order.iter().rev() {
        if comp[s] != usize::MAX {
            continue;
        }
        let mut size = 0usize;
        let mut stack = vec![s];
        comp[s] = s;
        while let Some(v) = stack.pop() {
            size += 1;
            for &p in &rev[v] {
                if comp[p] == usize::MAX {
                    comp[p] = s;
                    stack.push(p);
                }
            }
        }
        best = best.max(size);
    }
    best
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n: usize = a.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
    let fwd: u32 = a.get(2).and_then(|v| v.parse().ok()).unwrap_or(0);
    let back: u32 = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(0);
    let seed: u64 = a.get(4).and_then(|v| v.parse().ok()).unwrap_or(0);
    let budget: u64 = a.get(5).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mode = a.get(6).map(|v| v.as_str()).unwrap_or("walk");
    let cfg = GenConfig {
        nodes: n,
        alternating: true,
        forward_edge_permille: fwd,
        back_edge_permille: back,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    let g = gen_graph(seed, &cfg);
    let edges: usize = g.children.iter().map(|c| c.len()).sum();
    let mscc = max_scc(&g);
    let truth = reference_solve(&g)[0];
    let scfg = DfpnConfig { budget, stopgap: false, share: true };
    let (gmode, dag) = match mode {
        "dag" => (GMode::SccIncrCertified, true),
        "oracle" => (GMode::SccConditioned, false),
        _ => (GMode::SccIncrCertified, false),
    };
    let mut s = GraphDfpn::with_mode(&g, scfg, gmode);
    if dag {
        s.set_cert_dag(true);
    }
    let t = Instant::now();
    let (v, visits) = s.solve_root();
    let wall = t.elapsed().as_millis();
    let verdict = match v {
        GVerdict::Mate => "Mate",
        GVerdict::NoMate => "NoMate",
        GVerdict::Unknown => "Unknown",
    };
    let sound = match (v, truth) {
        (GVerdict::Mate, None) => "FALSE_MATE",
        (GVerdict::NoMate, Some(_)) => "FALSE_NOMATE",
        _ => "ok",
    };
    let recompute = if dag { s.dag_pops() } else { s.cert_rec_calls.get() };
    println!(
        "{mode},{verdict}/{sound},visits={visits},steps={},arena={},unique_keys={},sig_calls={},validations={},recompute={recompute},dag_cert={},dag_fb={},wall_ms={wall},vmhwm_kb={},max_scc={mscc},edges={edges}",
        s.steps(),
        s.arena_len(),
        s.shared_len(),
        s.sig_count,
        s.validations,
        s.dag_certified,
        s.dag_fallback,
        vmhwm_kb()
    );
}
