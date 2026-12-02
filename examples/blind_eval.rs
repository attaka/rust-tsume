//! Positive-control sharpening: does trust actually
//! fire, and does signature-BLIND trusted reuse break
//! the hand-made GHI counterexample itself?
use rust_tsume::soundness::{
    decode, reference_solve, DfpnConfig, GMode, GVerdict, GraphDfpn,
    GHI_COUNTEREXAMPLE,
};
fn main() {
    let g = decode(GHI_COUNTEREXAMPLE);
    let truth = reference_solve(&g)[0];
    println!("counterexample truth: {:?}", truth.map(|d| d));
    // Sanity: the plain Unsafe mode (gid-only sharing,
    // no certification) must show the FALSE NoMate this
    // graph was built for.
    {
        let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
        let mut s = GraphDfpn::with_mode(&g, cfg, GMode::Unsafe);
        let (v, visits) = s.solve_root();
        println!("unsafe-mode sanity: {:?} visits={visits} (expect NoMate = FALSE)", v);
    }
    for variant in ["base", "blind_trust_naive", "blind_trust_epoch", "rev_trust_naive", "blind_always_trust_naive", "blind_always_notrust", "blind_always_trust_epoch"] {
        let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
        let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
        match variant {
            "blind_trust_naive" => {
                s.set_cert_incl_blind(true);
                s.set_cert_incl_trust(true);
                s.set_cert_incl_trust_naive(true);
            }
            "blind_trust_epoch" => {
                s.set_cert_incl_blind(true);
                s.set_cert_incl_trust(true);
            }
            "blind_always_trust_naive" => {
                s.set_cert_incl_blind_always(true);
                s.set_cert_incl_trust(true);
                s.set_cert_incl_trust_naive(true);
            }
            "blind_always_trust_epoch" => {
                s.set_cert_incl_blind_always(true);
                s.set_cert_incl_trust(true);
            }
            "blind_always_notrust" => {
                s.set_cert_incl_blind_always(true);
            }
            "rev_trust_naive" => {
                s.set_cert_incl_reuse_rev(true);
                s.set_cert_incl_trust(true);
                s.set_cert_incl_trust_naive(true);
            }
            _ => {}
        }
        let (v, visits) = s.solve_root();
        let verdict = match v {
            GVerdict::Mate => "Mate",
            GVerdict::NoMate => "NoMate",
            GVerdict::Unknown => "Unknown",
        };
        let bad = matches!((v, truth), (GVerdict::NoMate, Some(_)) | (GVerdict::Mate, None));
        println!(
            "{variant}: {verdict} visits={visits} incl_hits={} trust_fires={} {}",
            s.incl_hits,
            s.trust_fires.get(),
            if bad { "<<< FALSE VERDICT" } else { "" }
        );
    }
}
