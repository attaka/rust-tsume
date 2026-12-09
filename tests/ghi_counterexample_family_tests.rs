//! GHI counterexample-family integration tests for the production engines.
//!
//! The abstract GHI counterexample (`soundness::GHI_COUNTEREXAMPLE`) and its
//! biased generator demonstrate path-dependent disproof pollution in the
//! graph model (`tests/soundness_tests.rs`, `tests/shortest_tests.rs`). The
//! production engines operate on shogi boards, so this file integrates the
//! *shogi* counterexample-hunt family from `GHI.md` §6 / `examples/hunt_ghi.rs`
//! (repetition-rich lone-slider endgames) with both engines:
//!
//! * the legacy engine (`DfpnSolver` with the TT engine disabled), including
//!   the test-only pre-stopgap sharing toggle;
//! * the certificate-verified TT engine (`TtSolver::solve_verified`).
//!
//! Contract under test (AGENTS.md §1, three-valued soundness):
//! * a definite verdict never contradicts `oracle_solve` when the oracle
//!   decides;
//! * every definite TT verdict carries a certificate that the independent
//!   replay verifiers accept;
//! * the legacy GHI stopgap may downgrade a true disproof to `Unknown`
//!   (the documented cost in `GHI.md` §3) but must not return a
//!   history-dependent disproof as `NoMate`.
//!
//! "No contradiction" is differential-test evidence, not a soundness proof:
//! the residual GHI items are tracked in `GHI.md` §5 and `AUTOLOOP.md`.

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::proof::check_proof_dag_for_controlled;
use rust_tsume::tt_dfpn::{verify_disproof_certificate, TtSolver, TtVerifiedVerdict};

/// One member of the GHI counterexample-hunt family.
struct FamilyCase {
    sfen: &'static str,
    /// Oracle enumeration cap. Positions whose closure exceeds it stay
    /// `Unknown` and are excluded from the contradiction check (a definite
    /// engine verdict is still required to carry a valid certificate).
    oracle_cap: usize,
    note: &'static str,
}

/// Repetition-rich endgames from the documented hunt families
/// (`GHI.md` §6: rook + gold in hand, bishop + pawn in hand) plus the
/// lone-rook case pinned in `GHI.md` §3 and `tests/oracle_tests.rs`.
const GHI_FAMILY: &[FamilyCase] = &[
    FamilyCase {
        sfen: "9/9/9/9/4k4/9/9/9/4R4 b - 1",
        oracle_cap: 20_000,
        note: "lone rook: oracle NoMate (6,966 nodes); stopgap cost case",
    },
    FamilyCase {
        sfen: "9/9/9/9/4k4/9/9/9/4R4 b p 1",
        oracle_cap: 20_000,
        note: "lone rook + pawn in hand: repetition with a defender drop",
    },
    FamilyCase {
        sfen: "8k/9/8R/9/9/9/9/9/9 b G 1",
        oracle_cap: 20_000,
        note: "rook + gold in hand: immediate mate",
    },
    FamilyCase {
        sfen: "7k1/9/5R3/9/9/9/9/9/9 b G 1",
        oracle_cap: 20_000,
        note: "rook + gold in hand: 3-ply mate",
    },
    FamilyCase {
        sfen: "9/8k/8R/9/9/9/9/9/9 b G 1",
        oracle_cap: 20_000,
        note: "rook + gold in hand: 5-ply mate",
    },
    FamilyCase {
        sfen: "9/7k1/9/9/9/8R/9/9/9 b G 1",
        oracle_cap: 20_000,
        note: "rook + gold in hand: sharing-sensitive NoMate (oracle > cap)",
    },
    FamilyCase {
        sfen: "8B/7k1/9/9/9/9/9/9/9 b P 1",
        oracle_cap: 20_000,
        note: "bishop + pawn in hand: NoMate",
    },
    FamilyCase {
        sfen: "9/7k1/9/9/8B/9/9/9/9 b P 1",
        oracle_cap: 20_000,
        note: "bishop + pawn in hand: NoMate with an interposition cycle",
    },
];

fn legacy_solver() -> DfpnSolver {
    let mut s = DfpnSolver::new(300_000);
    s.set_use_tt_engine(false);
    s.set_solve_mode(SolveMode::ProofDagOnly);
    s
}

fn assert_legacy_mate_certificate(board: &Board, s: &DfpnSolver, note: &str) {
    let dag = s
        .last_proof_dag()
        .unwrap_or_else(|| panic!("legacy Mate must attach a ProofDag: {note}"));
    assert_eq!(
        check_proof_dag_for_controlled(board, dag, board.turn, &mut Control::unlimited()),
        Ok(true),
        "legacy Mate carries an invalid ProofDag: {note}"
    );
}

#[test]
fn legacy_engine_ghi_family_never_contradicts_oracle() {
    let mut mates = 0usize;
    let mut nomates = 0usize;
    let mut unknowns = 0usize;
    for case in GHI_FAMILY {
        let board = Board::from_sfen(case.sfen).unwrap();
        let (expected, _) = oracle_solve(&board, case.oracle_cap);
        let mut s = legacy_solver();
        match s.solve(&board) {
            DfpnResult::Mate { pv, .. } => {
                assert!(
                    !pv.is_empty(),
                    "legacy Mate with an empty PV: {}",
                    case.note
                );
                assert!(
                    !matches!(expected, OracleVerdict::NoMate),
                    "legacy Mate contradicts oracle NoMate ({}): {}",
                    case.note,
                    case.sfen
                );
                assert_legacy_mate_certificate(&board, &s, case.note);
                mates += 1;
            }
            DfpnResult::NoMate { .. } => {
                assert!(
                    !matches!(expected, OracleVerdict::Mate(_)),
                    "legacy NoMate contradicts oracle Mate ({}): {}",
                    case.note,
                    case.sfen
                );
                nomates += 1;
            }
            DfpnResult::Unknown { .. } => unknowns += 1,
        }
    }
    // Non-vacuity: the family must exercise all three legacy outcomes.
    assert!(mates >= 3, "too few legacy Mate verdicts: {mates}");
    assert!(nomates >= 1, "too few legacy NoMate verdicts: {nomates}");
    assert!(
        unknowns >= 2,
        "the GHI family must include stopgap downgrades: {unknowns}"
    );
}

#[test]
fn legacy_history_dependent_dn0_is_never_reused_off_path() {
    // A2: with the stopgap enabled, a definite disproof (`dn == 0`) that
    // carries the `history_dependent` flag is never reused to settle a
    // different path, and a definite `NoMate` never rests on such a node
    // (including the stale-flag residual of GHI.md §3).
    let mut tainted_unknowns = 0usize;
    let mut nomates = 0usize;
    for case in GHI_FAMILY {
        let board = Board::from_sfen(case.sfen).unwrap();
        let mut s = legacy_solver();
        let verdict = s.solve(&board);
        assert_eq!(
            s.hd_disproof_reused(),
            0,
            "history-dependent dn == 0 was reused off-path ({}): {}",
            case.note,
            case.sfen
        );
        assert_eq!(
            s.hd_disproof_tt_stale(),
            0,
            "stale-flag TT disproof exposure on the family ({}): {}",
            case.note,
            case.sfen
        );
        if matches!(verdict, DfpnResult::NoMate { .. }) {
            assert!(
                !s.nomate_disproof_touches_history(),
                "legacy NoMate rests on a history-dependent disproof ({}): {}",
                case.note,
                case.sfen
            );
            nomates += 1;
        } else if !matches!(verdict, DfpnResult::Mate { .. }) && s.nomate_disproof_touches_history()
        {
            tainted_unknowns += 1;
        }
    }
    // Non-vacuity: the family contains a safe NoMate and stopgap
    // downgrades whose disproof genuinely touches history.
    assert!(nomates >= 1, "too few clean NoMate verdicts: {nomates}");
    assert!(
        tainted_unknowns >= 2,
        "the family must exercise history-tainted disproofs: {tainted_unknowns}"
    );
}

#[test]
fn legacy_stopgap_blocks_dn0_history_and_unsafe_reuses_it() {
    // `9/7k1/9/9/9/8R/9/9/9 b G 1`: the stopgap actually refuses to share
    // `dn == 0` history-dependent nodes here (`hd_disproof_blocked > 0`),
    // and the verdict stays non-definite. The test-only unsafe toggle
    // reproduces the shared, path-dependent disproof that the stopgap
    // refused -- exactly the "definite verdict on another path" failure
    // mode A2 guards against.
    let board = Board::from_sfen("9/7k1/9/9/9/8R/9/9/9 b G 1").unwrap();

    let mut safe = legacy_solver();
    let safe_verdict = safe.solve(&board);
    assert!(
        !matches!(safe_verdict, DfpnResult::NoMate { .. }),
        "the stopgap must not report a history-dependent disproof as NoMate"
    );
    assert!(
        safe.hd_disproof_blocked() > 0,
        "this position must exercise the dn == 0 history-dependent share guard"
    );
    assert_eq!(safe.hd_disproof_reused(), 0);

    #[cfg(feature = "fault-injection")]
    {
        let mut unsafe_sharing = legacy_solver();
        unsafe_sharing.set_ghi_unsafe_for_testing(true);
        assert!(
            matches!(unsafe_sharing.solve(&board), DfpnResult::NoMate { .. }),
            "pre-stopgap sharing must reproduce the shared, history-dependent disproof"
        );
        assert!(
            unsafe_sharing.hd_disproof_reused() > 0,
            "unsafe sharing must reuse dn == 0 history-dependent nodes"
        );
    }
}

#[test]
fn legacy_ghi_stopgap_downgrades_cyclic_disproof() {
    // The lone-rook vs lone-king position is no-mate (the oracle closes the
    // 6,966-node graph). df-pn's disproof runs through repetition leaves and
    // shared nodes, so the root ends history-dependent: the production
    // stopgap reports Unknown instead of trusting it (GHI.md §3). The
    // test-only pre-stopgap sharing toggle shows the disproof the stopgap
    // refused; it is not a production code path.
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
    let (expected, _) = oracle_solve(&board, 20_000);
    assert_eq!(expected, OracleVerdict::NoMate);

    let mut safe = legacy_solver();
    assert!(
        matches!(safe.solve(&board), DfpnResult::Unknown { .. }),
        "the GHI stopgap must downgrade the history-dependent disproof"
    );

    #[cfg(feature = "fault-injection")]
    {
        let mut unsafe_sharing = legacy_solver();
        unsafe_sharing.set_ghi_unsafe_for_testing(true);
        assert!(
            matches!(unsafe_sharing.solve(&board), DfpnResult::NoMate { .. }),
            "pre-stopgap sharing must reproduce the shared, history-dependent disproof"
        );
    }
}

#[test]
fn verified_tt_engine_ghi_family_certificates_reverify() {
    let mut mates = 0usize;
    let mut nomates = 0usize;
    let mut unknowns = 0usize;
    for case in GHI_FAMILY {
        let board = Board::from_sfen(case.sfen).unwrap();
        let (expected, _) = oracle_solve(&board, case.oracle_cap);
        let mut engine = TtSolver::with_clusters_for_test(1024);
        engine.configure(true, true, 300_000, None, None);
        let run = engine
            .solve_verified(&board, &mut Control::unlimited())
            .expect("verified solve must not abort under an unlimited control");
        match &run.verdict {
            TtVerifiedVerdict::Mate(dag) => {
                assert!(
                    !matches!(expected, OracleVerdict::NoMate),
                    "verified Mate contradicts oracle NoMate ({}): {}",
                    case.note,
                    case.sfen
                );
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true),
                    "verified Mate carries an invalid ProofDag: {}",
                    case.note
                );
                mates += 1;
            }
            TtVerifiedVerdict::NoMate(cert) => {
                assert!(
                    !matches!(expected, OracleVerdict::Mate(_)),
                    "verified NoMate contradicts oracle Mate ({}): {}",
                    case.note,
                    case.sfen
                );
                assert!(
                    !cert.is_empty(),
                    "empty disproof certificate: {}",
                    case.note
                );
                assert_eq!(
                    verify_disproof_certificate(&board, cert, &mut Control::unlimited()),
                    Ok(true),
                    "disproof certificate fails independent replay: {}",
                    case.note
                );
                nomates += 1;
            }
            TtVerifiedVerdict::Unknown => unknowns += 1,
        }
    }
    // Non-vacuity: certified proof and disproof both occur in the family.
    assert!(mates >= 2, "too few certified Mate verdicts: {mates}");
    assert!(nomates >= 2, "too few certified NoMate verdicts: {nomates}");
    assert!(
        unknowns >= 1,
        "expected at least one conservative downgrade: {unknowns}"
    );
}

fn strict_legacy_solver() -> DfpnSolver {
    let mut s = legacy_solver();
    s.set_ghi_strict(true);
    s
}

#[test]
fn legacy_strict_mode_is_opt_in_and_default_off() {
    let s = DfpnSolver::new(1_000);
    assert!(!s.ghi_strict(), "strict GHI mode must default to off");
    let mut s = strict_legacy_solver();
    assert!(s.ghi_strict());
    s.set_ghi_strict(false);
    assert!(!s.ghi_strict());
}

#[test]
fn legacy_strict_mode_only_reports_history_free_disproofs() {
    // A3: with strict path-dependence separation on, a definite NoMate
    // must rest on a disproof subgraph with no history-dependent node,
    // and hand-dominance disproofs (Theorem 2 caveat) are not used.
    // Strict is conservative: it may downgrade, never fabricate.
    let mut mates = 0usize;
    for case in GHI_FAMILY {
        let board = Board::from_sfen(case.sfen).unwrap();
        let (expected, _) = oracle_solve(&board, case.oracle_cap);
        let mut s = strict_legacy_solver();
        let verdict = s.solve(&board);
        assert_eq!(
            s.dominance_hits(),
            0,
            "strict mode used dominance: {}",
            case.sfen
        );
        assert_eq!(
            s.hd_disproof_reused(),
            0,
            "strict mode reused a path-dependent disproof ({}): {}",
            case.note,
            case.sfen
        );
        match verdict {
            DfpnResult::Mate { pv, .. } => {
                assert!(!pv.is_empty(), "strict Mate with empty PV: {}", case.note);
                assert!(
                    !matches!(expected, OracleVerdict::NoMate),
                    "strict Mate contradicts oracle NoMate ({}): {}",
                    case.note,
                    case.sfen
                );
                assert_legacy_mate_certificate(&board, &s, case.note);
                mates += 1;
            }
            DfpnResult::NoMate { .. } => {
                assert!(
                    !matches!(expected, OracleVerdict::Mate(_)),
                    "strict NoMate contradicts oracle Mate ({}): {}",
                    case.note,
                    case.sfen
                );
                assert!(
                    !s.nomate_disproof_touches_history(),
                    "strict NoMate still touches history ({}): {}",
                    case.note,
                    case.sfen
                );
            }
            DfpnResult::Unknown { .. } => {}
        }
    }
    // Non-vacuity: strict mode must keep proving mates. The disproof
    // side is deliberately conservative, so it is allowed to downgrade
    // every NoMate in this family to Unknown.
    assert!(mates >= 3, "too few strict Mate verdicts: {mates}");
}

#[test]
fn legacy_strict_mode_disables_dominance_disproofs() {
    // `8k/7P1/7L1/9/9/9/9/9/9 b GP 1` exercises hand-dominance pruning in
    // the default legacy engine (tests/dominance_tests.rs). Strict mode
    // must not use a dominance disproof, whose source path is unknown.
    let sfen = "8k/7P1/7L1/9/9/9/9/9/9 b GP 1";
    let board = Board::from_sfen(sfen).unwrap();
    let mut default = DfpnSolver::new(100_000);
    default.set_use_tt_engine(false);
    default.set_proof_only(true);
    default.set_use_dominance(true);
    default.set_est_config(1, 40, true);
    let _ = default.solve(&board);
    assert!(
        default.dominance_hits() >= 2,
        "expected dominance pruning on {sfen}, got {}",
        default.dominance_hits()
    );

    let mut strict = DfpnSolver::new(100_000);
    strict.set_use_tt_engine(false);
    strict.set_proof_only(true);
    strict.set_use_dominance(true);
    strict.set_est_config(1, 40, true);
    strict.set_ghi_strict(true);
    let _ = strict.solve(&board);
    assert_eq!(strict.dominance_hits(), 0, "strict mode used dominance");
}
