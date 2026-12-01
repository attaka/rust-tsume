//! Cycle 10 follow-up: verify cert_dag_term_open closes the
//! coverage gap on the adversarial review's minimal
//! reproductions (probe_c9 P1/P3 in the review worktree).

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    decode, encode, reference_solve, DfpnConfig, GMode, GraphDfpn,
};

fn run(label: &str, g: &Graph, dag: bool, wl: bool, topen: bool) {
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
    s.set_cert_diff(true);
    s.set_cert_no_exact(true);
    s.set_cert_hd_gate(true);
    s.set_cert_dag(dag);
    s.set_cert_dag_worklist(wl);
    s.set_cert_dag_term_open(topen);
    let (v, visits) = s.solve_root();
    println!(
        "{label}: verdict={v:?} visits={visits} dag_cert={} dag_fb={} walk_calls={}",
        s.dag_certified,
        s.dag_fallback,
        s.cert_rec_calls.get()
    );
}

fn probe(name: &str, text: &str) {
    let g = decode(text);
    println!("--- {name}: {} truth={:?}", encode(&g), reference_solve(&g)[0]);
    run("  walk-best ", &g, false, false, false);
    run("  dag-wl    ", &g, true, true, false);
    run("  dag-full  ", &g, true, true, true);
}

fn main() {
    probe("P3 self-loop root + mate", "O>0,1;A!");
    probe("P1 mate-leaf under hd root", "O>1,2;A!;O>3;A>0");
    probe("P1c And-pn mate leaves + hd sibling", "O>1,4;A>2,3;A!;A!;O>5;A>0");
    probe("P2 rep-leaf dn root (control)", "O>1;A>0");
}
