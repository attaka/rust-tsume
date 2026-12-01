//! Cycle 8 regression suite (owner criterion): every
//! counterexample from Cycles 1-7, plus adversarial probes
//! for the Cycle 8 mechanisms — deliberate key collisions
//! (entry-point signatures), stale differential reuse
//! (mutation corpus under cert_diff), and invalid
//! certificates (mutated distance assignments).

use rust_tsume::soundness::{
    add_edge_mutations, check_distances, decode, reference_solve, remove_edge_mutations,
    single_mutations, DfpnConfig, GMode, GVerdict, GraphDfpn, GHI_COUNTEREXAMPLE,
};

fn verdict(mode: GMode, enc: &str) -> GVerdict {
    let g = decode(enc);
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    GraphDfpn::with_mode(&g, cfg, mode).solve_root().0
}

fn certified(enc: &str, diff: bool, no_exact: bool, hd_gate: bool) -> GVerdict {
    let g = decode(enc);
    let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
    let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
    s.set_cert_diff(diff);
    s.set_cert_no_exact(no_exact);
    s.set_cert_hd_gate(hd_gate);
    s.solve_root().0
}

/// The five printed entry-point failures of Cycle 8
/// (root-on-cycle mutations of the GHI counterexample).
const ENTRY_POINT_FAILURES: [&str; 5] = [
    "O>1,2;A>3,4;A>5,6;O>7,8,0;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
    "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9,0;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
    "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13,0;A;A!",
    "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!>0",
    "O>1,2,0;A>3,4;A>5,6;O>7,8,0;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!",
];

/// The Cycle 7 review's key-faithfulness ablation witness:
/// removing the faithfulness check makes this a
/// FalseNoMate; the intact scheme must stay correct.
const FAITHFULNESS_WITNESS: &str =
    "O>1,2;A>3,4;A>5,10;O>6,8;O>12;O>7;A>5;A>3,10;A>9;A!;O>11;A!;A";

#[test]
fn ghi_counterexample_all_adopted_schemes() {
    assert_eq!(verdict(GMode::SccConditioned, GHI_COUNTEREXAMPLE), GVerdict::Mate);
    assert_eq!(certified(GHI_COUNTEREXAMPLE, false, false, false), GVerdict::Mate);
    assert_eq!(certified(GHI_COUNTEREXAMPLE, true, true, true), GVerdict::Mate);
    // Documented failures of rejected schemes.
    assert_eq!(verdict(GMode::Unsafe, GHI_COUNTEREXAMPLE), GVerdict::NoMate);
    assert_eq!(verdict(GMode::SccIncremental, GHI_COUNTEREXAMPLE), GVerdict::NoMate);
}

#[test]
fn entry_point_collisions_rejected_by_adopted_schemes() {
    for enc in ENTRY_POINT_FAILURES {
        // The collision is real: entry-point conditioning
        // degenerates and returns the false disproof.
        assert_eq!(verdict(GMode::SccEntryPoint, enc), GVerdict::NoMate, "{enc}");
        // Adopted schemes are not fooled.
        assert_eq!(verdict(GMode::SccConditioned, enc), GVerdict::Mate, "{enc}");
        assert_eq!(certified(enc, false, false, false), GVerdict::Mate, "{enc}");
        assert_eq!(certified(enc, true, true, true), GVerdict::Mate, "{enc}");
    }
}

#[test]
fn faithfulness_witness_stays_correct() {
    let g = decode(FAITHFULNESS_WITNESS);
    assert!(reference_solve(&g)[0].is_some(), "witness must be a true mate");
    assert_eq!(certified(FAITHFULNESS_WITNESS, false, false, false), GVerdict::Mate);
    assert_eq!(certified(FAITHFULNESS_WITNESS, true, false, false), GVerdict::Mate);
    assert_eq!(certified(FAITHFULNESS_WITNESS, true, true, true), GVerdict::Mate);
}

#[test]
fn differential_reuse_never_goes_stale_on_mutations() {
    // Stale-reuse probe at corpus scale: every single-edge
    // mutation of the counterexample, solved with
    // differential validation + result reuse, must match
    // the exact reference. A missed dependency in the
    // differential machinery would surface here as a
    // false verdict.
    let base = decode(GHI_COUNTEREXAMPLE);
    let mut corpus = add_edge_mutations(&base);
    corpus.extend(remove_edge_mutations(&base));
    assert!(corpus.len() > 100);
    for g in &corpus {
        let truth = reference_solve(g)[0];
        let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
        let mut s = GraphDfpn::with_mode(g, cfg, GMode::SccIncrCertified);
        s.set_cert_diff(true);
        s.set_cert_no_exact(true);
        s.set_cert_hd_gate(true);
        let (v, _) = s.solve_root();
        match (v, truth) {
            (GVerdict::NoMate, Some(_)) | (GVerdict::Mate, None) => {
                panic!("false verdict under differential reuse: {v:?} vs {truth:?}")
            }
            _ => {}
        }
    }
}

#[test]
fn mutated_certificates_are_rejected() {
    // Invalid-certificate probe: the true distance
    // assignment of the counterexample is accepted; every
    // single-value mutation of it must be rejected.
    let g = decode(GHI_COUNTEREXAMPLE);
    let truth = reference_solve(&g);
    assert!(check_distances(&g, &truth));
    let mut rejected = 0usize;
    for m in single_mutations(&truth, 18) {
        if m == truth {
            continue;
        }
        assert!(!check_distances(&g, &m), "mutated certificate accepted");
        rejected += 1;
    }
    assert!(rejected > 100, "probe must be substantive: {rejected}");
}

/// The F15 completeness-regression case (owner directive,
/// Cycle 8 item 1): the counterexample with node 9 gaining
/// child 2. The exact truth is NoMate and the oracle
/// decides it. Before the canonical-diff fix, Certified
/// also decided it — but only with help from spurious
/// merge events; with precise merge detection it currently
/// leaves the root Unknown. This is a completeness gap,
/// NOT a soundness failure (no variant may return Mate).
/// If a future change decides this graph, update this
/// test and the Cycle 8 record together.
const F15_REGRESSION: &str =
    "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11,2;A>3;A!;O>13;A;A!";

#[test]
fn f15_regression_case_is_tracked() {
    assert_eq!(verdict(GMode::SccConditioned, F15_REGRESSION), GVerdict::NoMate);
    assert_eq!(certified(F15_REGRESSION, false, false, false), GVerdict::Unknown);
    // No configuration may flip it to a false Mate.
    assert_ne!(certified(F15_REGRESSION, true, true, true), GVerdict::Mate);
    assert_ne!(verdict(GMode::SccIncrCertified, F15_REGRESSION), GVerdict::Mate);
}
