//! Cycle 11 independent-review regression tests.
//!
//! P1: refresh_req_store must not persist Req antichains
//!     when the sweep cap is exhausted without
//!     convergence, and verdicts must stay sound either
//!     way.
//! P2: Req-arm reuse hits must never be trust-marked
//!     (the trust shortcut must not compose with the
//!     persisted-store shortcut). Feature-gated because
//!     the trust setters are research-unsound API.
//! P4: the inclusion machinery must stay sound on the
//!     modes whose raw sharing key is an unsorted path
//!     (FullHistory, bounded-signature fallback); the
//!     normalized set is what inclusion compares.

use rust_tsume::oracle::Graph;
use rust_tsume::soundness::{
    decode, gen_ghi_biased, gen_graph, reference_solve, DfpnConfig, GMode, GVerdict, GenConfig,
    GraphDfpn, GHI_COUNTEREXAMPLE,
};

fn cfg(budget: u64) -> DfpnConfig {
    DfpnConfig {
        budget,
        stopgap: false,
        share: true,
    }
}

fn is_false(v: GVerdict, truth: Option<u32>) -> bool {
    matches!(
        (v, truth),
        (GVerdict::NoMate, Some(_)) | (GVerdict::Mate, None)
    )
}

fn ghi_family(n: u64) -> Vec<Graph> {
    (0..n).map(|s| gen_ghi_biased(s, 0)).collect()
}

fn random_graphs(n: u64, count: u64) -> Vec<Graph> {
    let c = GenConfig {
        nodes: n as usize,
        alternating: true,
        forward_edge_permille: 350,
        back_edge_permille: 250,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    (0..count).map(|s| gen_graph(s, &c)).collect()
}

#[test]
fn p1_forced_nonconvergence_stores_nothing_and_stays_sound() {
    let mut corpus = vec![decode(GHI_COUNTEREXAMPLE)];
    corpus.extend(ghi_family(40));
    for g in &corpus {
        let truth = reference_solve(g)[0];
        let mut s = GraphDfpn::with_mode(g, cfg(50_000), GMode::SccIncrCertified);
        s.set_cert_req_reuse(true);
        s.set_req_sweep_cap_override(0);
        let (v, _) = s.solve_root();
        assert!(!is_false(v, truth), "false verdict under forced non-convergence");
        assert_eq!(
            s.req_certs_stored, 0,
            "non-converged refresh must not persist certificates"
        );
        assert!(
            s.req_store_nonconverged >= 1,
            "the forced cap must actually take the non-convergence path"
        );
    }
}

#[test]
fn p1_normal_refresh_converges_and_stores() {
    let g = decode(GHI_COUNTEREXAMPLE);
    let truth = reference_solve(&g)[0];
    let mut s = GraphDfpn::with_mode(&g, cfg(50_000), GMode::SccIncrCertified);
    s.set_cert_req_reuse(true);
    let (v, _) = s.solve_root();
    assert!(!is_false(v, truth));
    assert_eq!(s.req_store_nonconverged, 0);
    assert!(
        s.req_certs_stored > 0,
        "a converged refresh must persist certificates"
    );
}

#[cfg(feature = "research-unsound")]
#[test]
fn p2_req_hits_are_never_trust_marked() {
    let mut checks = 0u64;
    let mut fires = 0u64;
    for g in ghi_family(200) {
        let truth = reference_solve(&g)[0];
        let mut s = GraphDfpn::with_mode(&g, cfg(50_000), GMode::SccIncrCertified);
        s.set_cert_req_reuse(true);
        s.set_cert_incl_trust(true);
        s.set_cert_incl_trust_naive(true);
        let (v, _) = s.solve_root();
        assert!(!is_false(v, truth), "false verdict with req+trust enabled");
        checks += s.req_checks;
        fires += s.trust_fires.get();
    }
    assert!(checks > 0, "the Req arm must actually be exercised");
    assert_eq!(
        fires, 0,
        "Req-arm hits must never be certified via the trust shortcut"
    );
}

#[test]
fn p4_full_history_inclusion_stays_sound() {
    let mut corpus = vec![decode(GHI_COUNTEREXAMPLE)];
    corpus.extend(random_graphs(10, 100));
    let mut total_incl_hits = 0u64;
    for g in &corpus {
        let truth = reference_solve(g)[0];
        let mut s = GraphDfpn::with_mode(g, cfg(20_000), GMode::FullHistory);
        s.set_cert_incl_reuse(true);
        s.set_cert_incl_decided_only(true);
        let (v, _) = s.solve_root();
        assert!(!is_false(v, truth), "false verdict in FullHistory + inclusion");
        total_incl_hits += s.incl_hits;
    }
    // Closure addendum (independent re-review): pin the
    // norm_sig fix itself. The failure mode without it is
    // false negatives only, so a soundness-only assert
    // passes even with the separation removed; inclusion
    // must actually fire on this corpus.
    assert!(
        total_incl_hits > 0,
        "inclusion never fired in FullHistory mode; norm_sig separation unpinned"
    );
}

#[test]
fn p4_bounded_signature_fallback_stays_sound() {
    // sig_bound = 1 forces share_key's full-path fallback
    // for almost every entry; inclusion must compare the
    // normalized set, not the raw path.
    let mut total_incl_hits = 0u64;
    for g in random_graphs(12, 100) {
        let truth = reference_solve(&g)[0];
        let mut s = GraphDfpn::with_mode(&g, cfg(20_000), GMode::SccIncrCertified);
        s.set_sig_bound(1);
        s.set_cert_incl_reuse(true);
        s.set_cert_incl_decided_only(true);
        let (v, _) = s.solve_root();
        assert!(
            !is_false(v, truth),
            "false verdict under bounded-signature fallback + inclusion"
        );
        total_incl_hits += s.incl_hits;
    }
    // Closure addendum: same pinning as the FullHistory
    // test — inclusion must actually fire under the
    // bounded-signature fallback.
    assert!(
        total_incl_hits > 0,
        "inclusion never fired under bounded-signature fallback; norm_sig separation unpinned"
    );
}

// --- Independent adversarial review (Cycle 11), claim 2 ---
// The claim "incl_dec changes no verdicts vs exact-match"
// is REFUTED: signature-inclusion reuse can lose
// disproof-direction completeness. A decided entry linked
// under a superset path injects a subtree whose
// repetition leaves are faithful to the entry's own
// signature but not to the certifying ancestor's
// signature ∪ walk, so the ancestor fails certification
// and is masked. The effect is small and two-sided
// (incl_dec also decides graphs the baseline leaves
// Unknown), but the caveat is permanent documentation,
// and these three shrunk reproducers pin the behaviour.

const COMPLETENESS_LOSS_CASES: [&str; 3] = [
    "O>1,2;O>3,4,5;A>6,7;O>7;O>7,8;A>9;A>9;O>10;O>11;A>12;A>0;O>2;A>8,5",
    "O>1,2,3;A>4;O>4,5,6;O>0;O>0,5,7;A>2,6,8;O>9;A>4,6;A>5;O>8",
    "O>1,2,3;O>4;O>0;A>5,4;O>0,6,3;A>7,3;O>7;A>7,3",
];

#[test]
fn incl_dec_completeness_loss_reproducers() {
    for enc in COMPLETENESS_LOSS_CASES {
        let g = decode(enc);
        assert_eq!(reference_solve(&g)[0], None, "case must be truly NoMate: {enc}");
        let mut base = GraphDfpn::with_mode(&g, cfg(50_000), GMode::SccIncrCertified);
        base.set_cert_dag(true);
        let (vb, _) = base.solve_root();
        assert_eq!(vb, GVerdict::NoMate, "baseline must decide: {enc}");
        let mut s = GraphDfpn::with_mode(&g, cfg(50_000), GMode::SccIncrCertified);
        s.set_cert_dag(true);
        s.set_cert_incl_reuse(true);
        s.set_cert_incl_decided_only(true);
        let (v, _) = s.solve_root();
        // Soundness is NOT lost (never Mate); completeness is.
        assert_eq!(
            v,
            GVerdict::Unknown,
            "incl_dec completeness loss must reproduce: {enc}"
        );
    }
}
