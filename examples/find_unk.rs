//! Cycle 8: identify the mutation whose Certified verdict
//! regressed 0 -> 1 Unknown when the F15 canonical diff
//! removed spurious merge events.
use rust_tsume::soundness::{
    add_edge_mutations, decode, encode, reference_solve, remove_edge_mutations, DfpnConfig,
    GMode, GVerdict, GraphDfpn, GHI_COUNTEREXAMPLE,
};

fn main() {
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut corpus = add_edge_mutations(&base);
    corpus.extend(remove_edge_mutations(&base));
    for g in &corpus {
        let truth = reference_solve(g)[0];
        let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
        let (v, _) = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified).solve_root();
        if v == GVerdict::Unknown {
            println!("CERTIFIED-UNKNOWN (truth {:?}): {}", truth, encode(g));
        }
        let (ov, _) = GraphDfpn::with_mode(g, cfg, GMode::SccConditioned).solve_root();
        if ov == GVerdict::Unknown {
            println!("ORACLE-UNKNOWN TOO: {}", encode(g));
        }
    }
    println!("done");
}
