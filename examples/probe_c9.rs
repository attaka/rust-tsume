//! Targeted probes for code-reading suspicions.
//! P1: hd pn root proven via a mate leaf: walk should certify,
//! DAG (base requires discovered[gid], checked BEFORE the
//! terminal branch, unlike cert_rec) should fall back.
//! Prints per-mode verdict + dag counters.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    decode, encode, reference_solve, DfpnConfig, GMode, GVerdict, GraphDfpn,
};

fn run(label: &str, g: &Graph, dag: bool, wl: bool) {
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
    s.set_cert_diff(true);
    s.set_cert_no_exact(true);
    s.set_cert_hd_gate(true);
    s.set_cert_dag(dag);
    s.set_cert_dag_worklist(wl);
    let (v, visits) = s.solve_root();
    println!(
        "{label}: verdict={v:?} visits={visits} dag_cert={} dag_fb={} dag_ovf={} max_ac={} checked={} walk_calls={}",
        s.dag_certified, s.dag_fallback, s.dag_overflows, s.dag_max_antichain,
        s.entries_checked, s.cert_rec_calls.get()
    );
    let _ = GVerdict::Unknown;
}

fn probe(name: &str, text: &str) {
    let g = decode(text);
    println!("--- {name}: {} truth={:?}", encode(&g), reference_solve(&g)[0]);
    run("  walk-best", &g, false, false);
    run("  dag-best ", &g, true, false);
    run("  dag-wl   ", &g, true, true);
}

fn main() {
    // P1: root Or pn via mate leaf (node1), hd via node2->3->root rep.
    probe("P1 mate-leaf under hd root", "O>1,2;A!;O>3;A>0");
    // P1b: same without the hd branch (control: hd gate skips).
    probe("P1b mate-leaf clean root", "O>1;A!");
    // P1c: mate leaf deeper: And-pn node whose all children mate,
    // hd contributed by a sibling rep branch at the root.
    // 0 Or -> [1,4]; 1 And -> [2,3]; 2,3 And mate leaves;
    // 4 Or -> [5]; 5 And -> [0] (rep).
    probe("P1c And-pn with mate leaves + hd sibling", "O>1,4;A>2,3;A!;A!;O>5;A>0");
    // P2: dn root via rep leaf only (control: rep leaf gid is
    // discovered, DAG should certify).
    // 0 Or -> [1]; 1 And -> [0] rep: root dn? 1 And dn via rep=0,
    // root Or dn = sum = 0. truth: no mate (cycle, no leaf).
    probe("P2 rep-leaf dn root", "O>1;A>0");
    // P3: self-loop target: 0 Or -> [0,1]; 1 And mate.
    probe("P3 self-loop root + mate", "O>0,1;A!");
    // P4: Or root with duplicate edge to mate leaf + hd branch.
    probe("P4 dup mate edge + hd", "O>1,1,2;A!;O>3;A>0");
}
