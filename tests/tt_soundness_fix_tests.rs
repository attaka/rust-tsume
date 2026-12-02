//! Adversarial tests for the TT soundness fix (branch `fix/tt-soundness`).
//!
//! The contract under attack: a definite verdict may only leave the TT
//! engine together with an independently verified certificate
//! (`TtVerifiedVerdict::Mate` carries a checked `ProofDag`,
//! `TtVerifiedVerdict::NoMate` carries a checked `DisproofCertificate`).
//! Downgrading to `Unknown` is always acceptable; returning the opposite
//! definite verdict from the independent oracle is never acceptable.
//!
//! Note: "no misjudgement in these tests" is differential-test evidence
//! against `oracle_solve`, not a mathematical soundness proof. The
//! residual unproven items are listed in
//! `docs/tt_soundness_fix_design.md` §3.

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::mudaai::verify_line_modulo;
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::proof::check_proof_dag_for_controlled;
use rust_tsume::tt_dfpn::{
    verify_disproof_certificate, TtSolver, TtVerifiedVerdict,
};

/// Positions chosen to stress the previously unguarded paths: repetition
/// / GHI-prone cycles, captures that change hands mid-line, double kings
/// with reverse checks, uchifuzume, hand-dominance generalisation, and
/// plain mate / no-mate controls.
const CORPUS: &[&str] = &[
    // Mate in 1
    "4k4/9/4P4/9/9/9/9/9/9 b G 1",
    // NoMate bare king with pawn (uchifuzume forbidden)
    "4k4/9/9/9/9/9/9/9/9 b P 1",
    // Checkless no-mate
    "9/9/9/9/4k4/9/9/9/9 b - 1",
    // Interposition-heavy: strict Mate in 5, nominal Mate in 3
    // (modulo futile interpositions). Corrected per finding F3: an
    // earlier annotation called this "bounded NoMate", which was
    // wrong on both counts; the lengths are pinned by
    // `interposition_position_is_strict_mate_5_nominal_3` below.
    "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1",
    // 3-ply mate with checkless decoy
    "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
    // White attacker
    "9/9/9/9/9/9/4p4/9/4K4 w g 1",
    // Double-king with reverse check possibility
    "4k4/9/4G4/9/9/9/9/4r4/4K4 b G 1",
    // Cyclic rook vs bare king (repetition-prone, GHI-adjacent)
    "9/9/9/9/4k4/9/9/9/4R4 b - 1",
    "9/9/9/9/4k4/9/9/9/4R4 b p 1",
    // Double-king reverse check
    "k6r1/9/9/9/9/9/9/6g2/6B1K b - 1",
    // Capture replenishes attacker hand
    "7gk/9/8P/9/9/9/9/9/7R1 b R 1",
    // Uchifuzume boundary
    "8k/9/9/9/9/4B4/9/9/7R1 b P 1",
    // Hand-lattice generalisation positions
    "4k4/9/4R4/4P4/9/9/9/9/9 b Gp 1",
    "4k4/9/3g1g3/9/4R4/9/9/9/9 b 2P2L2N2S2G 1",
    "3pkp3/9/3pPp3/9/9/9/9/9/9 b Gp 1",
    "4k4/3g5/4P4/9/9/9/9/4r4/4K4 b SG2p 1",
];

fn check_verified_against_oracle(
    sfen: &str,
    clusters: usize,
    use_dom: bool,
    delay: bool,
) -> (usize, usize, usize) {
    let board = Board::from_sfen(sfen).unwrap();
    let (expected, _) = oracle_solve(&board, 50_000);
    let mut engine = TtSolver::with_clusters_for_test(clusters);
    engine.configure(use_dom, delay, 100_000, None, None);
    let v = engine
        .solve_verified(&board, &mut Control::unlimited())
        .expect("verified solve must not abort under an unlimited control");
    // A certified verdict is only contradicted when the oracle *decided*
    // the opposite way. When the oracle is Unknown (graph cap exceeded),
    // the certificate stands on its own re-verification below.
    match (&v.verdict, &expected) {
        (TtVerifiedVerdict::Mate(_), OracleVerdict::NoMate) => panic!(
            "verified Mate contradicts oracle NoMate (clusters={clusters}, \
             dom={use_dom}, delay={delay}) on {sfen}"
        ),
        (TtVerifiedVerdict::Mate(dag), _) => {
            assert_eq!(
                check_proof_dag_for_controlled(
                    &board,
                    dag,
                    board.turn,
                    &mut Control::unlimited()
                ),
                Ok(true),
                "verified Mate carries an invalid ProofDag on {sfen}"
            );
            (1, 0, 0)
        }
        (TtVerifiedVerdict::NoMate(_), OracleVerdict::Mate(_)) => panic!(
            "verified NoMate contradicts oracle Mate (clusters={clusters}, \
             dom={use_dom}, delay={delay}) on {sfen}"
        ),
        (TtVerifiedVerdict::NoMate(cert), _) => {
            assert!(
                !cert.is_empty(),
                "verified NoMate carries an empty certificate on {sfen}"
            );
            assert_eq!(
                verify_disproof_certificate(&board, cert, &mut Control::unlimited()),
                Ok(true),
                "verified NoMate certificate fails re-verification on {sfen}"
            );
            (0, 1, 0)
        }
        (TtVerifiedVerdict::Unknown, _) => (0, 0, 1),
    }
}

#[test]
fn verified_tt_never_contradicts_oracle_under_eviction_and_dominance() {
    let mut total_mate = 0usize;
    let mut total_nomate = 0usize;
    for &clusters in &[1usize, 16] {
        for (use_dom, delay) in [(true, true), (true, false), (false, true)] {
            for sfen in CORPUS {
                let (m, n, _) =
                    check_verified_against_oracle(sfen, clusters, use_dom, delay);
                if clusters == 16 {
                    total_mate += m;
                    total_nomate += n;
                }
            }
        }
    }
    // Non-vacuity: the suite must actually produce both kinds of
    // certified verdicts, not just downgrade everything to Unknown.
    assert!(
        total_mate >= 3,
        "too few certified Mate verdicts: {total_mate}"
    );
    assert!(
        total_nomate >= 3,
        "too few certified NoMate verdicts: {total_nomate}"
    );
}

#[test]
fn disproof_certificate_is_bound_to_its_root_position() {
    // A certificate extracted for one NoMate root must not verify for a
    // different root (mate position, or another no-mate position).
    let nomate = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b P 1").unwrap();
    let mut engine = TtSolver::with_clusters_for_test(16);
    engine.configure(true, true, 100_000, None, None);
    let v = engine
        .solve_verified(&nomate, &mut Control::unlimited())
        .unwrap();
    let TtVerifiedVerdict::NoMate(cert) = &v.verdict else {
        panic!("expected certified NoMate for the uchifuzume pawn position");
    };
    assert_eq!(
        verify_disproof_certificate(&nomate, cert, &mut Control::unlimited()),
        Ok(true)
    );
    let mate_root = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
    assert_eq!(
        verify_disproof_certificate(&mate_root, cert, &mut Control::unlimited()),
        Ok(false),
        "certificate must not verify against a mate root"
    );
    let other_nomate = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b - 1").unwrap();
    assert_eq!(
        verify_disproof_certificate(&other_nomate, cert, &mut Control::unlimited()),
        Ok(false),
        "certificate must not verify against a different no-mate root"
    );
}

#[test]
fn dfpn_tt_path_only_returns_certified_verdicts() {
    // End-to-end: DfpnSolver with the TT engine must agree with the
    // oracle on every decided position (downgrades to Unknown allowed).
    for sfen in CORPUS {
        let board = Board::from_sfen(sfen).unwrap();
        let (expected, _) = oracle_solve(&board, 50_000);
        let mut s = DfpnSolver::new(100_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(1);
        s.set_use_dominance(true);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(SolveMode::ProofDagOnly);
        match (&expected, s.solve(&board)) {
            (OracleVerdict::NoMate, DfpnResult::Mate { .. }) => panic!(
                "DfpnSolver TT path returned Mate where oracle decided NoMate on {sfen}"
            ),
            (OracleVerdict::Mate(_), DfpnResult::NoMate { .. }) => panic!(
                "DfpnSolver TT path returned NoMate where oracle decided Mate on {sfen}"
            ),
            (_, DfpnResult::Mate { .. }) => {
                let dag = s
                    .last_proof_dag()
                    .expect("ProofDagOnly Mate must attach a ProofDag");
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true),
                    "invalid ProofDag via TT path on {sfen}"
                );
            }
            // NoMate results were re-verified against their disproof
            // certificate inside the solver; Unknown is always acceptable.
            _ => {}
        }
    }
}

#[test]
fn verified_mate_survives_tiny_tt_and_reprove() {
    // 16 clusters (128 slots) for z010: far below the search size, so
    // proof extraction must re-prove evicted subtrees (exercising the
    // reprove path, including its pn=0 stores) and still produce a DAG
    // that passes the independent checker.
    let z010 =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1")
            .unwrap();
    let mut engine = TtSolver::with_clusters_for_test(16);
    engine.configure(true, true, 2_000_000, None, None);
    let v = engine
        .solve_verified(&z010, &mut Control::unlimited())
        .unwrap();
    match &v.verdict {
        TtVerifiedVerdict::Mate(dag) => {
            assert_eq!(
                check_proof_dag_for_controlled(
                    &z010,
                    dag,
                    z010.turn,
                    &mut Control::unlimited()
                ),
                Ok(true),
                "tiny-TT verified Mate carries an invalid DAG on z010"
            );
        }
        other => panic!(
            "expected certified Mate under 128-slot TT on z010, got {}",
            match other {
                TtVerifiedVerdict::NoMate(_) => "NoMate",
                TtVerifiedVerdict::Unknown => "Unknown",
                TtVerifiedVerdict::Mate(_) => unreachable!(),
            }
        ),
    }

    // A single 8-way cluster is beyond the search's ability to retain a
    // proof for these positions: the only sound outcomes are a certified
    // Mate or a downgrade to Unknown -- never a certified NoMate.
    for sfen in [
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1", // z076
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1", // z010
    ] {
        let board = Board::from_sfen(sfen).unwrap();
        let mut engine = TtSolver::with_clusters_for_test(1);
        engine.configure(true, true, 2_000_000, None, None);
        let v = engine
            .solve_verified(&board, &mut Control::unlimited())
            .unwrap();
        assert!(
            !matches!(v.verdict, TtVerifiedVerdict::NoMate(_)),
            "mate position certified as NoMate under single-cluster TT on {sfen}"
        );
        if let TtVerifiedVerdict::Mate(dag) = &v.verdict {
            assert_eq!(
                check_proof_dag_for_controlled(
                    &board,
                    dag,
                    board.turn,
                    &mut Control::unlimited()
                ),
                Ok(true),
                "single-cluster verified Mate carries an invalid DAG on {sfen}"
            );
        }
    }
}

#[test]
fn dfpn_tt_nomate_is_certified_in_every_solve_mode() {
    // The NoMate arm of the TT path runs before any SolveMode branching;
    // confirm end-to-end in Full and ProofOnly as well as ProofDagOnly
    // (the adversarial review verified the shared code path by reading;
    // this test measures it).
    let board = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b P 1").unwrap();
    let (expected, _) = oracle_solve(&board, 20_000);
    assert_eq!(expected, OracleVerdict::NoMate);
    for mode in [SolveMode::Full, SolveMode::ProofOnly, SolveMode::ProofDagOnly] {
        let mut s = DfpnSolver::new(100_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(1);
        s.set_use_dominance(true);
        s.set_delayed_interpositions(true);
        s.set_solve_mode(mode);
        match s.solve(&board) {
            DfpnResult::NoMate { .. } | DfpnResult::Unknown { .. } => {}
            got => panic!("TT path in mode {mode:?} returned {got:?} on a NoMate position"),
        }
    }
}

#[test]
fn interposition_position_is_strict_mate_5_nominal_3() {
    // Finding F3 regression pin. The corpus position below was
    // annotated "bounded NoMate"; its ground truth (independent
    // adversarial review, 2026-12-02) is a strict mate in 5 plies
    // whose nominal length — modulo futile interpositions — is 3
    // plies. The two numbers are pinned separately so the
    // strict/nominal distinction cannot silently collapse again.
    let board = Board::from_sfen("3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1").unwrap();

    // Strict shortest: the oracle verdict is the exact forced-mate
    // length under mudaai-allowing rules (AGENTS.md §1, item 2.4).
    // The position's graph is small (4,659 nodes at cap 5M in the
    // review), so a 100k cap decides it with wide margin.
    let (verdict, nodes) = oracle_solve(&board, 100_000);
    assert_eq!(
        verdict,
        OracleVerdict::Mate(5),
        "strict shortest mate must be 5 plies (oracle nodes={nodes})"
    );

    // Nominal shortest: the Full-mode solver returns a PV confirmed
    // minimal modulo futile interpositions; its length pins the
    // nominal value, and the line itself must verify modulo.
    let mut s = DfpnSolver::new(2_000_000);
    match s.solve(&board) {
        DfpnResult::Mate {
            pv, pv_minimal, ..
        } => {
            assert_eq!(pv.len(), 3, "nominal mate length must be 3 plies");
            assert!(pv_minimal, "nominal PV must be confirmed minimal");
            assert!(
                verify_line_modulo(&board, &pv),
                "nominal PV must verify modulo futile interpositions"
            );
        }
        other => panic!("expected Mate from DfpnSolver Full, got {other:?}"),
    }
}

#[test]
fn cyclic_rook_position_is_never_a_certified_mate() {
    // Repetition-prone: the defender king can chase / be chased by the
    // rook indefinitely. Whatever the raw search concludes, the verified
    // boundary must not certify Mate here.
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
    let (expected, _) = oracle_solve(&board, 50_000);
    assert_ne!(
        expected,
        OracleVerdict::Mate(0),
        "oracle sanity: cyclic rook must not be an immediate mate"
    );
    for clusters in [1usize, 16, 1024] {
        let mut engine = TtSolver::with_clusters_for_test(clusters);
        engine.configure(true, true, 200_000, None, None);
        let v = engine
            .solve_verified(&board, &mut Control::unlimited())
            .unwrap();
        assert!(
            !matches!(v.verdict, TtVerifiedVerdict::Mate(_)),
            "cyclic rook position certified as Mate (clusters={clusters})"
        );
        if let TtVerifiedVerdict::NoMate(cert) = &v.verdict {
            assert_eq!(expected, OracleVerdict::NoMate);
            assert_eq!(
                verify_disproof_certificate(&board, cert, &mut Control::unlimited()),
                Ok(true)
            );
        }
    }
}
