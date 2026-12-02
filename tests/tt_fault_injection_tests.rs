//! Fault-injection tests for the verified TT boundary (feature
//! `fault-injection`).
//!
//! The adversarial review suite attacks the *verifiers* with forged
//! certificates. This suite attacks the *boundary* instead: it uses
//! the test-only entry point
//! `TtSolver::solve_verified_with_injected_raw_verdict` to lie about
//! the raw search outcome (fake `Mate`, fake `NoMate`) and checks, at
//! the public API, that the falsified claim never escapes as a
//! definite verified verdict. Certification failure, exhausted
//! budgets, and cancellation must likewise surface only as
//! `TtVerifiedVerdict::Unknown` or as an `Err` (which callers map to
//! `Unknown`).
//!
//! By construction a leak would require the independent verifiers to
//! accept a certificate for a claim that is false, so these tests are
//! also an end-to-end check that extraction + verification — not the
//! raw verdict — decide what leaves the engine. Injecting the
//! *correct* verdict must still certify (non-vacuity controls).
//!
//! The injection entry point exists only under the `fault-injection`
//! feature, which production builds never enable; without the feature
//! this file compiles to nothing. Run with:
//! `cargo test --release --features fault-injection --test tt_fault_injection_tests`
#![cfg(feature = "fault-injection")]

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use rust_tsume::board::Board;
use rust_tsume::control::{Control, StopReason};
use rust_tsume::proof::check_proof_dag_for_controlled;
use rust_tsume::tt_dfpn::{
    verify_disproof_certificate, TtRawVerdict, TtSolver, TtVerifiedStats,
    TtVerifiedVerdict,
};

/// Mate in 1 (gold drop).
const MATE_IN_1: &str = "4k4/9/4P4/9/9/9/9/9/9 b G 1";
/// NoMate: bare king with a pawn (uchifuzume forbids the only drop).
const UCHIFUZUME_NOMATE: &str = "4k4/9/9/9/9/9/9/9/9 b P 1";
/// NoMate: cyclic rook with a pawn in hand (positional strategy).
const CYCLIC_ROOK_PAWN: &str = "9/9/9/9/4k4/9/9/9/4R4 b p 1";
/// Strict Mate in 5 / nominal Mate in 3 (interposition-heavy; the
/// position of finding F1/F3).
const INTERPOSITION_MATE5: &str = "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1";

fn engine(clusters: usize, visit_budget: u64) -> TtSolver {
    let mut e = TtSolver::with_clusters_for_test(clusters);
    e.configure(true, true, visit_budget, None, None);
    e
}

/// A falsified claim "leaks" only if the boundary returns `Ok` with a
/// definite verdict. `Ok(Unknown)` is the designed downgrade; `Err`
/// is a control abort, which callers map to `Unknown`.
fn assert_not_definite(result: &Result<TtVerifiedStats, StopReason>, context: &str) {
    if let Ok(v) = result {
        assert!(
            matches!(v.verdict, TtVerifiedVerdict::Unknown),
            "{context}: falsified raw verdict leaked as a definite verified verdict"
        );
    }
}

#[test]
fn injected_mate_on_nomate_positions_never_certifies() {
    // Sanity: both positions genuinely certify as NoMate, so a Mate
    // outcome under injection could only come from the lie.
    for (sfen, clusters) in [(UCHIFUZUME_NOMATE, 16), (CYCLIC_ROOK_PAWN, 64)] {
        let board = Board::from_sfen(sfen).unwrap();
        let genuine = engine(clusters, 500_000)
            .solve_verified(&board, &mut Control::unlimited())
            .expect("verified solve must not abort under an unlimited control");
        assert!(
            matches!(genuine.verdict, TtVerifiedVerdict::NoMate(_)),
            "sanity: {sfen} must genuinely certify as NoMate"
        );

        let mut e = engine(clusters, 500_000);
        let mut ctl = Control::new(None, None, Some(5_000_000));
        let r = e.solve_verified_with_injected_raw_verdict(
            &board,
            TtRawVerdict::Mate,
            &mut ctl,
        );
        assert_not_definite(&r, "injected Mate on a NoMate position");
        if r.is_err() {
            // A budget abort is an acceptable non-leak, but on these
            // small positions extraction is expected to complete and
            // downgrade cleanly; record which shape occurred.
            eprintln!("note: injected Mate on {sfen} ended as Err (control abort)");
        }
    }
}

#[test]
fn injected_nomate_on_mate_in_1_never_certifies() {
    let board = Board::from_sfen(MATE_IN_1).unwrap();
    let genuine = engine(16, 100_000)
        .solve_verified(&board, &mut Control::unlimited())
        .expect("verified solve must not abort under an unlimited control");
    assert!(matches!(genuine.verdict, TtVerifiedVerdict::Mate(_)));

    let mut e = engine(16, 100_000);
    let r = e.solve_verified_with_injected_raw_verdict(
        &board,
        TtRawVerdict::NoMate,
        &mut Control::unlimited(),
    );
    // The position is tiny: extraction completes, finds no defender
    // strategy, and the boundary must return a clean Unknown.
    let v = r.expect("injected NoMate on mate-in-1 must not abort");
    assert!(
        matches!(v.verdict, TtVerifiedVerdict::Unknown),
        "injected NoMate on a Mate position leaked as a definite verdict"
    );
}

#[test]
fn injected_nomate_on_interposition_mate5_never_certifies_or_crashes() {
    // Same shape as the F1 regression test: disproof extraction on a
    // position with no strategy, at a step budget that used to
    // overflow the stack. Driven through the injection boundary here.
    // A passing run (no process abort) plus a non-definite outcome is
    // the assertion.
    let board = Board::from_sfen(INTERPOSITION_MATE5).unwrap();
    let handle = std::thread::Builder::new()
        .stack_size(4 * 1024 * 1024)
        .spawn(move || {
            let mut e = engine(64, 500_000);
            let mut ctl = Control::new(None, None, Some(600_000));
            let r = e.solve_verified_with_injected_raw_verdict(
                &board,
                TtRawVerdict::NoMate,
                &mut ctl,
            );
            match &r {
                Ok(v) => matches!(v.verdict, TtVerifiedVerdict::Unknown),
                Err(_) => true, // control abort: callers map to Unknown
            }
        })
        .unwrap();
    let clean = handle.join().expect("injection thread panicked");
    assert!(
        clean,
        "injected NoMate on the Mate(5) interposition position leaked or crashed"
    );
}

#[test]
fn injected_correct_verdicts_still_certify() {
    // Non-vacuity: the injection path runs the real certification
    // pipeline, so injecting the verdict the search actually reached
    // must produce the genuine certificate, not a blanket Unknown.
    let board = Board::from_sfen(MATE_IN_1).unwrap();
    let mut e = engine(16, 100_000);
    let v = e
        .solve_verified_with_injected_raw_verdict(
            &board,
            TtRawVerdict::Mate,
            &mut Control::unlimited(),
        )
        .expect("injected-correct Mate must not abort");
    match &v.verdict {
        TtVerifiedVerdict::Mate(dag) => {
            assert_eq!(
                check_proof_dag_for_controlled(
                    &board,
                    dag,
                    board.turn,
                    &mut Control::unlimited()
                ),
                Ok(true),
                "injected-correct Mate carries an invalid ProofDag"
            );
        }
        _ => panic!("injected-correct Mate did not certify"),
    }

    let board = Board::from_sfen(UCHIFUZUME_NOMATE).unwrap();
    let mut e = engine(16, 100_000);
    let v = e
        .solve_verified_with_injected_raw_verdict(
            &board,
            TtRawVerdict::NoMate,
            &mut Control::unlimited(),
        )
        .expect("injected-correct NoMate must not abort");
    match &v.verdict {
        TtVerifiedVerdict::NoMate(cert) => {
            assert_eq!(
                verify_disproof_certificate(&board, cert, &mut Control::unlimited()),
                Ok(true),
                "injected-correct NoMate carries an invalid certificate"
            );
        }
        _ => panic!("injected-correct NoMate did not certify"),
    }

    // Injecting Unknown can never manufacture a definite verdict.
    let board = Board::from_sfen(MATE_IN_1).unwrap();
    let mut e = engine(16, 100_000);
    let v = e
        .solve_verified_with_injected_raw_verdict(
            &board,
            TtRawVerdict::Unknown,
            &mut Control::unlimited(),
        )
        .expect("injected Unknown must not abort");
    assert!(matches!(v.verdict, TtVerifiedVerdict::Unknown));
}

#[test]
fn injected_verdict_with_exhausted_or_cancelled_control_never_certifies() {
    // Zero certification budget: even a *true* claim (injected Mate on
    // a genuine Mate) must abort with Err, never certify.
    let board = Board::from_sfen(MATE_IN_1).unwrap();
    let mut e = engine(16, 100_000);
    let mut ctl = Control::new(None, None, Some(0));
    assert!(
        e.solve_verified_with_injected_raw_verdict(&board, TtRawVerdict::Mate, &mut ctl)
            .is_err(),
        "zero-budget certification of an injected Mate must abort"
    );

    // Pre-set cancellation flag on the certification control.
    let stop = Arc::new(AtomicBool::new(true));
    let mut e = engine(16, 100_000);
    let mut ctl = Control::new(Some(&stop), None, None);
    assert!(
        e.solve_verified_with_injected_raw_verdict(&board, TtRawVerdict::Mate, &mut ctl)
            .is_err(),
        "cancelled certification of an injected Mate must abort"
    );

    // Zero budget on the NoMate direction as well.
    let board = Board::from_sfen(UCHIFUZUME_NOMATE).unwrap();
    let mut e = engine(16, 100_000);
    let mut ctl = Control::new(None, None, Some(0));
    assert!(
        e.solve_verified_with_injected_raw_verdict(&board, TtRawVerdict::NoMate, &mut ctl)
            .is_err(),
        "zero-budget certification of an injected NoMate must abort"
    );
}
