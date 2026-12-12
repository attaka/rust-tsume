//! Issue #248 ([依頼 AGY-001] PR #237 第3回修正依頼・強化A案)
//! Contract tests for the 4 refinement/certification cases, counterexample
//! invariant, and CLI report formatting.

use rust_tsume::board::Board;
use rust_tsume::check::{
    classify_check_outcome, format_check_report, CheckResult, MateStatus, Solution,
};
use rust_tsume::convention::{
    CertificationStatus, ClaimKind, ConventionRuleset, LengthBounds, LengthKind,
    STRICT_REFINEMENT_RULE, STRICT_SEMANTICS_RULE,
};
use rust_tsume::derive::{derive_sakui, SakuiDerivation, SakuiOutcome};
use rust_tsume::proof::MateValue;

fn derive_ok(board: &Board, node_limit: u64, alt_budget: u64) -> SakuiDerivation {
    match derive_sakui(board, node_limit, alt_budget) {
        SakuiOutcome::Derived(d) => d,
        other => panic!("expected Derived, got {other:?}"),
    }
}

fn check_with_derivation(board: &Board, d: SakuiDerivation) -> CheckResult {
    classify_check_outcome(board, SakuiOutcome::Derived(d), &ConventionRuleset::DEFAULT)
}

fn assert_certified_invariant_matches_cert_ref(sol: &Solution) {
    assert!(
        sol.lengths.certification_invariants_hold(),
        "LengthBreakdown certification invariants failed: {:?}",
        sol.lengths
    );
    for m in sol.lengths.measurements() {
        if m.certification.is_certified() {
            let upper = m
                .bounds
                .upper
                .expect("certified measurement must carry bounds.upper");
            let cert = m
                .certificate_ref
                .expect("certified measurement must carry certificate_ref");
            assert_eq!(m.observed, Some(upper));
            assert_eq!(cert.certified_upper_bound(), upper);
            assert_eq!(cert.certified_upper_bound, upper);
            assert!(cert.proof_dag_nodes > 0);
        } else {
            assert_eq!(m.bounds, LengthBounds::unknown());
            assert_eq!(m.certificate_ref, None);
        }
    }
}

#[test]
fn case1_unrefined_fallback_reports_covering_bound_u_and_matching_cert_ref() {
    // (a) 3-ply synthetic mudaai position with alt_budget=0 -> fallback (U = 3, unrefined).
    let board3 = Board::from_sfen("8k/7pl/5R3/9/9/9/9/9/K8 b p 1").unwrap();
    let d3 = derive_ok(&board3, 100_000, 0);
    assert!(!d3.value_refined);
    assert_eq!(d3.covering_upper_bound, 3);
    assert_eq!(d3.value.plies, d3.covering_upper_bound);
    assert_eq!(d3.bound, d3.covering_upper_bound);

    let r3 = classify_check_outcome(
        &board3,
        SakuiOutcome::Derived(d3.clone()),
        &ConventionRuleset::DEFAULT,
    );
    assert_eq!(r3.mate_status, MateStatus::ProvenMate);
    let sol3 = r3.solution.expect("must solve");
    assert_eq!(sol3.proven_bound_strict, 3);
    assert_eq!(sol3.certified_upper_bound_strict(), Some(3));
    assert_eq!(sol3.refined_bound_strict(), None);
    assert_eq!(sol3.lengths.strict.kind, LengthKind::StrictRedundant);
    assert_eq!(
        sol3.lengths.strict.claim_kind,
        ClaimKind::StrictMateUpperBound
    );
    assert_eq!(sol3.lengths.strict.observed, Some(3));
    assert_eq!(sol3.lengths.strict.bounds, LengthBounds::upper_only(3));
    assert_eq!(
        sol3.lengths.strict.certification,
        CertificationStatus::CertifiedUpperBound
    );
    assert!(sol3.lengths.strict.certification.is_certified());
    let cert3 = sol3
        .lengths
        .strict
        .certificate_ref
        .expect("must carry CertificateRef");
    assert_eq!(cert3.verifier, "verify_proof_dag_covering");
    assert!(cert3.proof_dag_nodes > 0);
    assert_eq!(cert3.certified_upper_bound, 3);
    assert_eq!(cert3.certified_upper_bound(), 3);
    assert!(sol3.lengths.strict_refined.is_none());
    assert!(!sol3.lengths.is_refinement_tightened());
    assert_certified_invariant_matches_cert_ref(&sol3);

    // (b) 1-ply position with alt_budget=0 -> fallback (U = 1, CertifiedExact).
    let board1 = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let d1 = derive_ok(&board1, 100_000, 0);
    assert!(!d1.value_refined);
    assert_eq!(d1.covering_upper_bound, 1);
    assert_eq!(d1.value.plies, 1);
    assert_eq!(d1.bound, 1);

    let r1 = check_with_derivation(&board1, d1);
    let sol1 = r1.solution.expect("must solve");
    assert_eq!(sol1.proven_bound_strict, 1);
    assert_eq!(sol1.certified_upper_bound_strict(), Some(1));
    assert_eq!(sol1.refined_bound_strict(), None);
    assert_eq!(sol1.lengths.strict.claim_kind, ClaimKind::StrictMateExact);
    assert_eq!(sol1.lengths.strict.bounds, LengthBounds::exact(1));
    assert_eq!(
        sol1.lengths.strict.certification,
        CertificationStatus::CertifiedExact
    );
    let cert1 = sol1.lengths.strict.certificate_ref.unwrap();
    assert_eq!(cert1.certified_upper_bound, 1);
    assert_eq!(cert1.certified_upper_bound(), 1);
    assert!(sol1.lengths.strict_refined.is_none());
    assert!(!sol1.lengths.is_refinement_tightened());
    assert_certified_invariant_matches_cert_ref(&sol1);
}

#[test]
fn case2_refined_equal_keeps_strict_and_cert_ref_at_u_with_separate_refinement_claim() {
    // (a) 3-ply synthetic mudaai position with budget -> value_refined == true, V == U == 3.
    let board3 = Board::from_sfen("8k/7pl/5R3/9/9/9/9/9/K8 b p 1").unwrap();
    let d3 = derive_ok(&board3, 100_000, 2_000_000);
    assert!(d3.value_refined);
    assert_eq!(d3.covering_upper_bound, 3);
    assert_eq!(d3.value.plies, 3);
    assert_eq!(d3.bound, 3);

    let r3 = check_with_derivation(&board3, d3);
    let sol3 = r3.solution.expect("must solve");
    assert_eq!(sol3.proven_bound_strict, 3);
    assert_eq!(sol3.certified_upper_bound_strict(), Some(3));
    assert_eq!(sol3.refined_bound_strict(), Some(3));
    assert_eq!(sol3.lengths.strict.observed, Some(3));
    assert_eq!(sol3.lengths.strict.bounds, LengthBounds::upper_only(3));
    assert!(sol3.lengths.strict.certification.is_certified());
    let cert3 = sol3.lengths.strict.certificate_ref.unwrap();
    assert_eq!(cert3.verifier, "verify_proof_dag_covering");
    assert_eq!(cert3.certified_upper_bound, 3);
    assert_eq!(cert3.certified_upper_bound(), 3);

    let refined3 = sol3
        .lengths
        .strict_refined
        .as_ref()
        .expect("refined claim must be separated");
    assert_eq!(refined3.kind, LengthKind::StrictRefined);
    assert_eq!(refined3.claim_kind, ClaimKind::StrictRefinedBound);
    assert_eq!(refined3.applied_rule, STRICT_REFINEMENT_RULE);
    assert_eq!(refined3.observed, Some(3));
    assert_eq!(refined3.bounds, LengthBounds::unknown());
    assert_eq!(
        refined3.certification,
        CertificationStatus::RefinedNotIndependentlyCertified
    );
    assert!(!refined3.certification.is_certified());
    assert_eq!(refined3.certificate_ref, None);
    assert!(!sol3.lengths.is_refinement_tightened());
    assert_certified_invariant_matches_cert_ref(&sol3);

    // (b) 1-ply position with budget -> value_refined == true, V == U == 1, CertifiedExact.
    let board1 = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let d1 = derive_ok(&board1, 100_000, 2_000_000);
    assert!(d1.value_refined);
    assert_eq!(d1.covering_upper_bound, 1);
    assert_eq!(d1.value.plies, 1);

    let r1 = check_with_derivation(&board1, d1);
    let sol1 = r1.solution.expect("must solve");
    assert_eq!(sol1.certified_upper_bound_strict(), Some(1));
    assert_eq!(sol1.refined_bound_strict(), Some(1));
    assert_eq!(
        sol1.lengths.strict.certification,
        CertificationStatus::CertifiedExact
    );
    assert_eq!(
        sol1.lengths
            .strict
            .certificate_ref
            .unwrap()
            .certified_upper_bound,
        1
    );
    let refined1 = sol1.lengths.strict_refined.as_ref().unwrap();
    assert_eq!(
        refined1.certification,
        CertificationStatus::RefinedNotIndependentlyCertified
    );
    assert!(!refined1.certification.is_certified());
    assert_eq!(refined1.certificate_ref, None);
    assert!(!sol1.lengths.is_refinement_tightened());
    assert_certified_invariant_matches_cert_ref(&sol1);
}

#[test]
fn case3_refined_tightened_separates_certified_u_from_uncertified_refined_v() {
    // Tightened case: covering ProofDag independently certified U = 5, while
    // bounded (n, r) minimax refinement tightened V = 3 (`V < U`), so B = min(U, V) = 3.
    let board = Board::from_sfen("8k/7pl/5R3/9/9/9/9/9/K8 b p 1").unwrap();
    let mut d = derive_ok(&board, 100_000, 2_000_000);
    assert!(d.value_refined);
    d.covering_upper_bound = 5;
    d.value = MateValue {
        plies: 3,
        no_surplus: d.value.no_surplus,
    };
    d.bound = 3;

    let r = check_with_derivation(&board, d);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    let sol = r.solution.expect("must solve");

    // Overall strict bound value B = min(U, V) = 3 is preserved.
    assert_eq!(sol.proven_bound_strict, 3);
    // Machine-readable separation: certified U = 5 vs refined V = 3.
    assert_eq!(sol.certified_upper_bound_strict(), Some(5));
    assert_eq!(sol.refined_bound_strict(), Some(3));

    // `strict` MUST stay at independently certified U = 5, NOT V = 3.
    assert_eq!(sol.lengths.strict.kind, LengthKind::StrictRedundant);
    assert_eq!(
        sol.lengths.strict.claim_kind,
        ClaimKind::StrictMateUpperBound
    );
    assert_eq!(sol.lengths.strict.applied_rule, STRICT_SEMANTICS_RULE);
    assert_eq!(sol.lengths.strict.observed, Some(5));
    assert_eq!(sol.lengths.strict.bounds, LengthBounds::upper_only(5));
    assert_eq!(
        sol.lengths.strict.certification,
        CertificationStatus::CertifiedUpperBound
    );
    let cert = sol.lengths.strict.certificate_ref.unwrap();
    assert_eq!(cert.verifier, "verify_proof_dag_covering");
    assert!(cert.proof_dag_nodes > 0);
    assert_eq!(cert.certified_upper_bound, 5);
    assert_eq!(cert.certified_upper_bound(), 5);
    assert_ne!(cert.certified_upper_bound, 3);

    // `strict_refined` carries V = 3 separately as NOT independently certified.
    let refined = sol
        .lengths
        .strict_refined
        .as_ref()
        .expect("tightened V must be reported in strict_refined");
    assert_eq!(refined.kind, LengthKind::StrictRefined);
    assert_eq!(refined.claim_kind, ClaimKind::StrictRefinedBound);
    assert_eq!(refined.applied_rule, STRICT_REFINEMENT_RULE);
    assert_eq!(refined.observed, Some(3));
    assert_eq!(refined.bounds, LengthBounds::unknown());
    assert_eq!(
        refined.certification,
        CertificationStatus::RefinedNotIndependentlyCertified
    );
    assert!(!refined.certification.is_certified());
    assert_eq!(refined.certificate_ref, None);
    assert!(sol.lengths.is_refinement_tightened());
    assert_certified_invariant_matches_cert_ref(&sol);

    // No path certifies V = 3 without independent re-certification.
    for m in sol.lengths.measurements() {
        if m.certification.is_certified() {
            assert_eq!(m.bounds.upper, Some(5));
            assert_ne!(m.bounds.upper, Some(3));
            assert_eq!(m.certificate_ref.unwrap().certified_upper_bound(), 5);
        }
    }

    // Boundary check: if U = 3 and refinement tightens to V = 1 on an unmated
    // root, `strict` must remain CertifiedUpperBound at U = 3 (never
    // promoted to CertifiedExact at V = 1).
    let mut d_one = derive_ok(&board, 100_000, 2_000_000);
    d_one.covering_upper_bound = 3;
    d_one.value = MateValue {
        plies: 1,
        no_surplus: d_one.value.no_surplus,
    };
    d_one.bound = 1;
    let r_one = check_with_derivation(&board, d_one);
    let sol_one = r_one.solution.expect("must solve");
    assert_eq!(sol_one.proven_bound_strict, 1);
    assert_eq!(sol_one.certified_upper_bound_strict(), Some(3));
    assert_eq!(sol_one.refined_bound_strict(), Some(1));
    assert_eq!(
        sol_one.lengths.strict.certification,
        CertificationStatus::CertifiedUpperBound
    );
    assert_eq!(sol_one.lengths.strict.bounds, LengthBounds::upper_only(3));
    assert_eq!(
        sol_one
            .lengths
            .strict
            .certificate_ref
            .unwrap()
            .certified_upper_bound(),
        3
    );
    assert_eq!(
        sol_one
            .lengths
            .strict_refined
            .as_ref()
            .unwrap()
            .certification,
        CertificationStatus::RefinedNotIndependentlyCertified
    );
    assert_certified_invariant_matches_cert_ref(&sol_one);
}

#[test]
fn case3_counterexample_invariant_rejects_mismatched_certified_bound() {
    // Demonstrates the machine-checkable invariant:
    //   "for every certified measurement, displayed certified upper bound ==
    //    certificate_ref.certified_upper_bound()"
    // Under the old attribution (setting strict.observed/bounds.upper = V = 3
    // while CertificateRef certifies U = 5), `certification_invariant_holds()`
    // returns false. On the fixed output, `strict` holds U = 5 and
    // `strict_refined` holds V = 3 uncertified, so the invariant holds.
    let board = Board::from_sfen("8k/7pl/5R3/9/9/9/9/9/K8 b p 1").unwrap();
    let mut d = derive_ok(&board, 100_000, 2_000_000);
    d.covering_upper_bound = 5;
    d.value = MateValue {
        plies: 3,
        no_surplus: d.value.no_surplus,
    };
    d.bound = 3;

    let r = check_with_derivation(&board, d);
    let sol = r.solution.expect("must solve");
    assert!(sol.lengths.certification_invariants_hold());

    // Simulate the old broken attribution where `strict` claims V = 3 while
    // `certificate_ref` certifies U = 5: the invariant checker catches it.
    let mut broken_strict = sol.lengths.strict.clone();
    broken_strict.observed = Some(3);
    broken_strict.bounds = LengthBounds::upper_only(3);
    assert!(
        !broken_strict.certification_invariant_holds(),
        "attributing tightened V=3 to CertificateRef(upper_bound=5) must fail invariant"
    );
}

#[test]
fn cli_report_separates_certified_u_and_refined_v_without_conflation() {
    let board = Board::from_sfen("8k/7pl/5R3/9/9/9/9/9/K8 b p 1").unwrap();

    // Case 1: unrefined fallback (U = 3).
    let d_unrefined = derive_ok(&board, 100_000, 0);
    let r1 = check_with_derivation(&board, d_unrefined);
    let out1 = format_check_report(&r1);
    assert!(
        out1.contains("mate_bound_strict: <= 3 plies (certified_upper_bound, cert=verify_proof_dag_covering(nodes=")
            && out1.contains("upper_bound=3))"),
        "out1:\n{out1}"
    );
    assert!(
        !out1.contains("mate_bound_strict_refined:"),
        "unrefined fallback must not print refined bound: {out1}"
    );
    assert!(
        !out1.contains("length.strict_refined:"),
        "unrefined fallback must not print length.strict_refined: {out1}"
    );

    // Case 2: refined equal (U = 3, V = 3).
    let d_equal = derive_ok(&board, 100_000, 2_000_000);
    let r2 = check_with_derivation(&board, d_equal.clone());
    let out2 = format_check_report(&r2);
    assert!(
        out2.contains("mate_bound_strict: <= 3 plies (certified_upper_bound, cert=verify_proof_dag_covering(nodes=")
            && out2.contains("upper_bound=3))"),
        "out2:\n{out2}"
    );
    assert!(
        out2.contains(
            "mate_bound_strict_refined: <= 3 plies (refined_not_independently_certified, rule=bounded-nr-minimax-refinement@v1)"
        ),
        "out2:\n{out2}"
    );
    assert!(
        out2.contains(
            "length.strict_refined: observed=3 bounds=[?, ?] status=refined_not_independently_certified claim=strict_refined_bound rule=bounded-nr-minimax-refinement@v1 cert=none"
        ),
        "out2:\n{out2}"
    );

    // Case 3: refined tightened (U = 5, V = 3).
    let mut d_tight = d_equal;
    d_tight.covering_upper_bound = 5;
    d_tight.value = MateValue {
        plies: 3,
        no_surplus: d_tight.value.no_surplus,
    };
    d_tight.bound = 3;
    let r3 = check_with_derivation(&board, d_tight);
    let out3 = format_check_report(&r3);
    assert!(
        out3.contains("mate_bound_strict: <= 5 plies (certified_upper_bound, cert=verify_proof_dag_covering(nodes=")
            && out3.contains("upper_bound=5))"),
        "out3:\n{out3}"
    );
    assert!(
        !out3.contains("mate_bound_strict: <= 3 plies"),
        "CLI must never present tightened V=3 as certified mate_bound_strict: {out3}"
    );
    assert!(
        out3.contains(
            "mate_bound_strict_refined: <= 3 plies (refined_not_independently_certified, rule=bounded-nr-minimax-refinement@v1)"
        ),
        "out3:\n{out3}"
    );
    assert!(
        out3.contains(
            "length.strict: observed=5 bounds=[?, 5] status=certified_upper_bound claim=strict_mate_upper_bound rule=strict-all-legal@v1 cert=verify_proof_dag_covering(nodes="
        ),
        "out3:\n{out3}"
    );
    assert!(
        out3.contains(
            "length.strict_refined: observed=3 bounds=[?, ?] status=refined_not_independently_certified claim=strict_refined_bound rule=bounded-nr-minimax-refinement@v1 cert=none"
        ),
        "out3:\n{out3}"
    );
    assert!(
        out3.contains("proven_bound_strict=3,"),
        "solution compatibility line must preserve B=min(U, V)=3: {out3}"
    );
}

#[test]
#[ignore = "Pending Issue #241 (Plan C): independent re-certification of refinement-tightened bound V < U is not implemented in Stage 1"]
fn case4_pending_issue241_independent_recertification_of_tightened_bound() {
    // Pending contract for Issue #241 (Plan C):
    // 1. When independent re-certification of a refinement-tightened bound V < U
    //    succeeds (building a covering ProofDag or equivalent independently
    //    verifiable proof object for V and verifying it), `CertificateRef` may
    //    record `certified_upper_bound() == V` and `strict` may report
    //    `bounds.upper == Some(V)` with `certification.is_certified() == true`.
    // 2. When re-certification fails or is incomplete (budget/Unknown), V MUST
    //    remain in `strict_refined` as `RefinedNotIndependentlyCertified` and
    //    `strict` / `CertificateRef` MUST stay at U.
    // 3. Unrefined (Case 1) and refined-equal (Case 2) outputs stay unchanged.
    //
    // Stage 1 does NOT implement independent re-certification, so executing this
    // pending test via `-- --ignored` fails by design until Issue #241 lands.
    let board = Board::from_sfen("8k/7pl/5R3/9/9/9/9/9/K8 b p 1").unwrap();
    let mut d = derive_ok(&board, 100_000, 2_000_000);
    d.covering_upper_bound = 5;
    d.value = MateValue {
        plies: 3,
        no_surplus: d.value.no_surplus,
    };
    d.bound = 3;

    let r = check_with_derivation(&board, d);
    let sol = r.solution.expect("must solve");

    assert!(sol.lengths.certification_invariants_hold());
    assert_eq!(sol.lengths.strict.bounds.upper, Some(3));
    assert!(sol.lengths.strict.certification.is_certified());
    assert_eq!(
        sol.lengths
            .strict
            .certificate_ref
            .expect("must have CertificateRef")
            .certified_upper_bound(),
        3
    );
}
