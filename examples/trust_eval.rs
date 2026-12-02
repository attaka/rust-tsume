//! C11 adversarial theory test: certificate TRANSFER
//! (trust mode) under WALK certification. Arms:
//!   base            exact keys, no trust (control)
//!   rev_trust_naive reverse inclusion + trust, no epoch
//!   rev_trust_epoch reverse inclusion + trust + epoch
//!   sub_trust_naive subset (decided-only) + trust, naive
//!   sub_trust_epoch subset (decided-only) + trust + epoch
//! Predictions (C11_THEORY): rev arms produce
//! FalseNoMate on the GHI family (positive control);
//! sub_trust_epoch produces none; sub_trust_naive may
//! fail via the graph-update gap. Verdicts checked
//! against the independent reference solver.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    add_edge_mutations, decode, gen_ghi_biased, gen_graph, reference_solve,
    remove_edge_mutations, DfpnConfig, GMode, GVerdict, GenConfig, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
use std::time::Instant;

fn run(corpus: &[Graph], variant: &str) -> (u32, u32, u32, u128, u64, u64) {
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    let (mut fn_, mut fm, mut unk, mut ms, mut hits, mut fires) = (0, 0, 0, 0, 0, 0);
    for g in corpus {
        let truth = reference_solve(g)[0];
        let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
        match variant {
            "rev_trust_naive" => {
                s.set_cert_incl_reuse_rev(true);
                s.set_cert_incl_trust(true);
                s.set_cert_incl_trust_naive(true);
            }
            "rev_trust_epoch" => {
                s.set_cert_incl_reuse_rev(true);
                s.set_cert_incl_trust(true);
            }
            "sub_trust_naive" => {
                s.set_cert_incl_reuse(true);
                s.set_cert_incl_decided_only(true);
                s.set_cert_incl_trust(true);
                s.set_cert_incl_trust_naive(true);
            }
            "always_trust_naive" => {
                s.set_cert_incl_blind_always(true);
                s.set_cert_incl_trust(true);
                s.set_cert_incl_trust_naive(true);
            }
            "always_notrust" => {
                s.set_cert_incl_blind_always(true);
            }
            "req_trust_naive" => {
                s.set_cert_req_reuse(true);
                s.set_cert_incl_trust(true);
                s.set_cert_incl_trust_naive(true);
            }
            "req_trust_epoch" => {
                s.set_cert_req_reuse(true);
                s.set_cert_incl_trust(true);
            }
            "blind_trust_naive" => {
                s.set_cert_incl_blind(true);
                s.set_cert_incl_trust(true);
                s.set_cert_incl_trust_naive(true);
            }
            "blind_trust_epoch" => {
                s.set_cert_incl_blind(true);
                s.set_cert_incl_trust(true);
            }
            "sub_trust_epoch" => {
                s.set_cert_incl_reuse(true);
                s.set_cert_incl_decided_only(true);
                s.set_cert_incl_trust(true);
            }
            _ => {}
        }
        let t = Instant::now();
        let (v, _) = s.solve_root();
        ms += t.elapsed().as_millis();
        hits += s.incl_hits;
        fires += s.trust_fires.get();
        match (v, truth) {
            (GVerdict::NoMate, Some(_)) => fn_ += 1,
            (GVerdict::Mate, None) => fm += 1,
            (GVerdict::Unknown, _) => unk += 1,
            _ => {}
        }
    }
    (fn_, fm, unk, ms, hits, fires)
}

fn main() {
    let ghi: Vec<Graph> = (0..800u64).map(|s| gen_ghi_biased(s, 0)).collect();
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut muts = add_edge_mutations(&base);
    muts.extend(remove_edge_mutations(&base));
    let rnd: Vec<Graph> = (0..500u64)
        .map(|s| gen_graph(s, &GenConfig::shogi_like(14)))
        .collect();
    for (label, corpus) in [
        ("GHI 800", &ghi),
        ("mutations 196", &muts),
        ("random n=14 500", &rnd),
    ] {
        for variant in [
            "base",
            "rev_trust_naive",
            "rev_trust_epoch",
            "sub_trust_naive",
            "sub_trust_epoch",
            "blind_trust_naive",
            "blind_trust_epoch",
            "always_trust_naive",
            "always_notrust",
            "req_trust_naive",
            "req_trust_epoch",
        ] {
            let (fn_, fm, unk, ms, hits, fires) = run(corpus, variant);
            println!("{label} {variant}: FN={fn_} FM={fm} unk={unk} hits={hits} fires={fires} wall_ms={ms}");
        }
    }
}
