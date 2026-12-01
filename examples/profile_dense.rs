//! Cycle 8 profiling: per-seed detail on the dense corpus
//! for Certified vs the oracle — where does the tail time go?
use rust_tsume::soundness::{
    gen_graph, DfpnConfig, GMode, GenConfig, GraphDfpn,
};
use std::time::Instant;

fn main() {
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    for seed in 0..30u64 {
        let g = gen_graph(seed, &GenConfig {
            nodes: 30, alternating: true, forward_edge_permille: 300,
            back_edge_permille: 800, mate_leaf_permille: 100, duplicate_edges: false,
        });
        let t = Instant::now();
        let mut o = GraphDfpn::with_mode(&g, cfg, GMode::SccConditioned);
        let (ov, ovis) = o.solve_root();
        let oms = t.elapsed().as_millis();
        let t = Instant::now();
        let mut c = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
        let (cv, cvis) = c.solve_root();
        let cms = t.elapsed().as_millis();
        let t = Instant::now();
        let mut d = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
        d.set_cert_diff(true);
        d.set_cert_no_exact(true);
        d.set_cert_hd_gate(true);
        let (dv, dvis) = d.solve_root();
        let dms = t.elapsed().as_millis();
        if cms > 200 || oms > 200 {
            println!(
                "seed={seed} oracle={ov:?}/{oms}ms certified={cv:?}/{cms}ms diffbest={dv:?}/{dms}ms visits={ovis}/{cvis}/{dvis} arena={}/{} rounds={} valid={}/{} checked={}/{} skipped={} validate_ms={}/{} refresh={}",
                o.arena_len(),
                c.arena_len(),
                c.solve_rounds,
                c.validations,
                d.validations,
                c.entries_checked,
                d.entries_checked,
                d.entries_skipped_diff,
                c.validate_us / 1000,
                d.validate_us / 1000,
                c.refresh_full
            );
            println!(
                "  cert_rec_calls certified={} diffbest={} refresh_us={} exact_us={} exact_n={}",
                c.cert_rec_calls.get(),
                d.cert_rec_calls.get(),
                c.refresh_us,
                c.exact_us,
                c.exact_solves
            );
        }
    }
    println!("done");
}
