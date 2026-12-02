//! Rev9 probe: does the DAG path actually ENGAGE on the
//! graphs used by tests/cycle9_dag_regression.rs?
//! Engagement signal: dag_us > 0 (dag_certify was called).
//! DAG acceptance signal: dag_certified > 0.

use rust_tsume::soundness::{
    add_edge_mutations, decode, remove_edge_mutations, DfpnConfig, GMode, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};

fn probe(name: &str, enc: &str) {
    let g = decode(enc);
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
    s.set_cert_dag(true);
    let (v, _) = s.solve_root();
    println!(
        "{name}: verdict={v:?} arena={} dag_us={} dag_certified={} dag_fallback={} validations={} entries_checked={}",
        s.arena_len(),
        s.dag_us,
        s.dag_certified,
        s.dag_fallback,
        s.validations,
        s.entries_checked
    );
}

fn main() {
    probe("cycle-trap", "O>1;A>0,2;O!");
    probe("self-loop-mate", "O>0,1;A>2;O!");
    probe("ghi-cx", GHI_COUNTEREXAMPLE);
    probe(
        "entry-collision-1",
        "O>1,2;A>3,4;A>5,6;O>7,8,0;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
    );
    // A few mutations of the counterexample.
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut corpus = add_edge_mutations(&base);
    corpus.extend(remove_edge_mutations(&base));
    let (mut engaged, mut certified_any) = (0usize, 0usize);
    for g in &corpus {
        let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
        let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
        s.set_cert_dag(true);
        let _ = s.solve_root();
        if s.dag_us > 0 {
            engaged += 1;
        }
        if s.dag_certified > 0 {
            certified_any += 1;
        }
    }
    println!(
        "mutations corpus ({} graphs): dag engaged on {}, dag certified >=1 entry on {}",
        corpus.len(),
        engaged,
        certified_any
    );
}
