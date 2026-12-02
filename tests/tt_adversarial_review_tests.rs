//! Independent adversarial review of the TT soundness fix
//! (branch `fix/tt-soundness`). This suite is written by the reviewer,
//! not by the fix author. It attacks:
//!
//! - the ProofDag verifiers with hand-forged DAGs (cycles, missing /
//!   duplicated / swapped defences, illegal attack moves, fake `Mated`
//!   leaves, wrong roots);
//! - the verified boundary with cancellation / deadline / budget
//!   aborts (definite verdicts must degrade to `Unknown`);
//! - certificate portability (a `DisproofCertificate` must not verify
//!   against a root with different hands or a different side to move);
//! - the raw -> verified downgrade accounting (how many raw definite
//!   verdicts survive certification, per direction);
//! - differential agreement with `oracle_solve` on configurations the
//!   fix author's suite did not run (cluster counts {2, 256}, the
//!   (domination off, delayed off) combination, and random-playout
//!   positions that appear in no other corpus).
//!
//! Inherited evidence (not re-run here): the fix author's 96 verified
//! solves over clusters {1, 16} x {(dom,delay), (dom,no-delay),
//! (no-dom,delay)} in `tests/tt_soundness_fix_tests.rs`, and the
//! read-only review recorded in `TT_SOUNDNESS_FIX.md` section 4.
//!
//! "No misjudgement in these tests" is differential-test evidence,
//! not a mathematical soundness proof.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rust_tsume::board::{Board, Move};
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::movegen::{checking_moves, is_mated, legal_moves};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::proof::{
    check_proof_dag_for, check_proof_dag_for_controlled, verify_proof_dag_covering, ProofDag,
    ProofDagNode, ProofId,
};
use rust_tsume::tt_dfpn::{verify_disproof_certificate, TtRawVerdict, TtSolver, TtVerifiedVerdict};

const MATE_IN_1: &str = "4k4/9/4P4/9/9/9/9/9/9 b G 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const Z010: &str = "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1";
const CYCLIC_ROOK_PAWN: &str = "9/9/9/9/4k4/9/9/9/4R4 b p 1";

/// Same position pool as the fix author's suite (inputs reused;
/// configurations and attacks differ).
const CORPUS: &[&str] = &[
    "4k4/9/4P4/9/9/9/9/9/9 b G 1",
    "4k4/9/9/9/9/9/9/9/9 b P 1",
    "9/9/9/9/4k4/9/9/9/9 b - 1",
    "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1",
    "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
    "9/9/9/9/9/9/4p4/9/4K4 w g 1",
    "4k4/9/4G4/9/9/9/9/4r4/4K4 b G 1",
    "9/9/9/9/4k4/9/9/9/4R4 b - 1",
    "9/9/9/9/4k4/9/9/9/4R4 b p 1",
    "k6r1/9/9/9/9/9/9/6g2/6B1K b - 1",
    "7gk/9/8P/9/9/9/9/9/7R1 b R 1",
    "8k/9/9/9/9/4B4/9/9/7R1 b P 1",
    "4k4/9/4R4/4P4/9/9/9/9/9 b Gp 1",
    "4k4/9/3g1g3/9/4R4/9/9/9/9 b 2P2L2N2S2G 1",
    "3pkp3/9/3pPp3/9/9/9/9/9/9 b Gp 1",
    "4k4/3g5/4P4/9/9/9/9/4r4/4K4 b SG2p 1",
];

fn verified_solve(
    sfen: &str,
    clusters: usize,
    use_dom: bool,
    delay: bool,
    budget: u64,
) -> TtVerifiedVerdict {
    let board = Board::from_sfen(sfen).unwrap();
    let mut engine = TtSolver::with_clusters_for_test(clusters);
    engine.configure(use_dom, delay, budget, None, None);
    engine
        .solve_verified(&board, &mut Control::unlimited())
        .expect("verified solve must not abort under an unlimited control")
        .verdict
}

// ---------------------------------------------------------------------------
// Forged ProofDag attacks
// ---------------------------------------------------------------------------

fn mate_in_1_board_and_move() -> (Board, Move) {
    let board = Board::from_sfen(MATE_IN_1).unwrap();
    let mv = checking_moves(&board)
        .into_iter()
        .find(|&m| is_mated(&board.apply(m)))
        .expect("mate-in-1 position must have a mating check");
    (board, mv)
}

#[test]
fn forged_proof_dags_are_rejected() {
    let (board, mating) = mate_in_1_board_and_move();

    // Positive control: a minimal genuine DAG verifies both ways.
    let mut dag = ProofDag::new();
    let atk = dag.add_attack(mating, ProofDag::MATED_ID);
    dag.set_root(atk);
    assert!(check_proof_dag_for(&board, &dag, board.turn));
    let vp = verify_proof_dag_covering(&board, &dag, board.turn, &mut Control::unlimited())
        .expect("covering verification must not abort")
        .expect("genuine mate-in-1 DAG must cover");
    assert_eq!(vp.upper_bound, 1);

    // (a) Root claims Mated on a board that is not mated.
    let mut dag = ProofDag::new();
    dag.set_root(ProofDag::MATED_ID);
    assert!(!check_proof_dag_for(&board, &dag, board.turn));

    // (b) Attack with a legal but non-checking move.
    let non_check = legal_moves(&board)
        .into_iter()
        .find(|m| !checking_moves(&board).contains(m))
        .expect("a non-checking legal move must exist here");
    let mut dag = ProofDag::new();
    let atk = dag.add_attack(non_check, ProofDag::MATED_ID);
    dag.set_root(atk);
    assert!(!check_proof_dag_for(&board, &dag, board.turn));

    // (c) Attack with a checking move that does not mate, child = Mated.
    if let Some(&other) = checking_moves(&board)
        .iter()
        .find(|&&m| m != mating && !is_mated(&board.apply(m)))
    {
        let mut dag = ProofDag::new();
        let atk = dag.add_attack(other, ProofDag::MATED_ID);
        dag.set_root(atk);
        assert!(
            !check_proof_dag_for(&board, &dag, board.turn),
            "fake Mated leaf under a non-mating check must be rejected"
        );
    }
}

#[test]
fn mutated_solver_dags_are_rejected() {
    // Obtain a genuine multi-ply DAG from the solver, then mutate it.
    let board = Board::from_sfen(Z076).unwrap();
    let verdict = verified_solve(Z076, 16, true, true, 2_000_000);
    let TtVerifiedVerdict::Mate(dag) = verdict else {
        panic!("z076 must produce a certified Mate for DAG mutation attacks");
    };
    let dag: ProofDag = (*dag).clone();
    assert!(
        check_proof_dag_for(&board, &dag, board.turn),
        "control: genuine DAG"
    );

    let defend_idx = dag
        .nodes
        .iter()
        .position(|n| matches!(n, ProofDagNode::Defend { replies } if replies.len() >= 2))
        .expect("z076 DAG must contain a Defend node with >= 2 replies");

    // (a) Missing defence: drop one reply.
    let mut m = dag.clone();
    if let ProofDagNode::Defend { replies } = &mut m.nodes[defend_idx] {
        replies.remove(0);
    }
    assert!(
        !check_proof_dag_for(&board, &m, board.turn),
        "missing reply accepted"
    );

    // (b) Duplicated defence entry (count now exceeds the legal count).
    let mut m = dag.clone();
    if let ProofDagNode::Defend { replies } = &mut m.nodes[defend_idx] {
        let first = replies[0];
        replies.push(first);
    }
    assert!(
        !check_proof_dag_for(&board, &m, board.turn),
        "duplicated reply accepted"
    );

    // (c) Same count, one reply move replaced by a duplicate of another.
    let mut m = dag.clone();
    if let ProofDagNode::Defend { replies } = &mut m.nodes[defend_idx] {
        replies[1].0 = replies[0].0;
    }
    assert!(
        !check_proof_dag_for(&board, &m, board.turn),
        "reply set with a duplicate move and an uncovered defence accepted"
    );

    // (d) Swap the sub-DAGs of two defences whose sub-proofs are NOT
    // interchangeable. (Review note: at the first Defend node of the
    // z076 DAG the swap is genuinely valid and the checker rightly
    // accepts it — the defender interposes L/N/S/G on the same
    // square, the attacker captures that square with the same move
    // in every line, and the resulting mated position is identical.
    // A swap is only an attack where a cross-check first shows the
    // child does not verify against the other reply's position.)
    fn board_at_node(
        board: &Board,
        dag: &ProofDag,
        id: usize,
        target: usize,
        depth: usize,
    ) -> Option<Board> {
        if depth > 64 {
            return None;
        }
        if id == target {
            return Some(board.clone());
        }
        match &dag.nodes[id] {
            ProofDagNode::Attack { mv, child } => {
                board_at_node(&board.apply(*mv), dag, child.0 as usize, target, depth + 1)
            }
            ProofDagNode::Defend { replies } => replies.iter().find_map(|(mv, child)| {
                board_at_node(&board.apply(*mv), dag, child.0 as usize, target, depth + 1)
            }),
            ProofDagNode::Mated => None,
        }
    }
    let mut swap_site: Option<(usize, usize, usize)> = None;
    for (idx, node) in dag.nodes.iter().enumerate() {
        let ProofDagNode::Defend { replies } = node else {
            continue;
        };
        if replies.len() < 2 {
            continue;
        }
        let Some(dboard) = board_at_node(&board, &dag, dag.root.0 as usize, idx, 0) else {
            continue;
        };
        for i in 0..replies.len() {
            for j in 0..replies.len() {
                if i == j {
                    continue;
                }
                let pos_i = dboard.apply(replies[i].0);
                let mut sub = dag.clone();
                sub.set_root(replies[j].1);
                if !check_proof_dag_for(&pos_i, &sub, pos_i.turn) {
                    swap_site = Some((idx, i, j));
                    break;
                }
            }
            if swap_site.is_some() {
                break;
            }
        }
        if swap_site.is_some() {
            break;
        }
    }
    let (sidx, si, sj) = swap_site
        .expect("z076 DAG must contain a Defend node with a non-interchangeable reply pair");
    let mut m = dag.clone();
    if let ProofDagNode::Defend { replies } = &mut m.nodes[sidx] {
        // Keep the moves; exchange only the child sub-DAG ids.
        let ci = replies[si].1;
        let cj = replies[sj].1;
        replies[si].1 = cj;
        replies[sj].1 = ci;
    }
    assert!(
        !check_proof_dag_for(&board, &m, board.turn),
        "swapped sub-proofs accepted at a non-interchangeable site"
    );

    // (e) Root replaced by a Defend node (wrong side to move at root).
    let mut m = dag.clone();
    m.set_root(ProofId(defend_idx as u32));
    assert!(
        !check_proof_dag_for(&board, &m, board.turn),
        "defend root accepted"
    );

    // (f) Cycle: point an Attack descendant back at the root.
    let root_id = dag.root;
    let root_child = match &dag.nodes[root_id.0 as usize] {
        ProofDagNode::Attack { child, .. } => *child,
        _ => panic!("z076 DAG root must be an Attack node"),
    };
    if let ProofDagNode::Defend { replies } = &dag.nodes[root_child.0 as usize] {
        if let Some(&(mv0, sub)) = replies
            .iter()
            .find(|(_, s)| matches!(dag.nodes[s.0 as usize], ProofDagNode::Attack { .. }))
        {
            let mut m = dag.clone();
            m.nodes[sub.0 as usize] = ProofDagNode::Attack {
                mv: mv0,
                child: root_id,
            };
            // The node we rewired must be the Attack node for the reply
            // position; keep its original move so only the child changes.
            if let ProofDagNode::Attack { mv, .. } = &dag.nodes[sub.0 as usize] {
                let orig_mv = *mv;
                m.nodes[sub.0 as usize] = ProofDagNode::Attack {
                    mv: orig_mv,
                    child: root_id,
                };
            }
            assert!(
                !check_proof_dag_for(&board, &m, board.turn),
                "cyclic DAG accepted"
            );
        }
    }

    // (g) Genuine DAG presented for a different root position.
    let other = Board::from_sfen(Z010).unwrap();
    assert!(
        !check_proof_dag_for(&other, &dag, other.turn),
        "z076 DAG accepted against the z010 root"
    );
}

// ---------------------------------------------------------------------------
// Certificate portability
// ---------------------------------------------------------------------------

#[test]
fn disproof_certificate_does_not_transfer_across_hands_or_turn() {
    let board = Board::from_sfen(CYCLIC_ROOK_PAWN).unwrap();
    let mut engine = TtSolver::with_clusters_for_test(64);
    engine.configure(true, true, 500_000, None, None);
    // Production gating: raw search first, extraction after raw
    // NoMate under a bounded control. (F5: the raw search is
    // crate-internal now, so the raw precondition is read from the
    // verified run's diagnostic raw stats, which wrap the identical
    // deterministic search; extraction below then re-runs on the same
    // engine state.)
    let v = engine
        .solve_verified(&board, &mut Control::unlimited())
        .expect("verified solve must not abort under an unlimited control");
    assert_eq!(v.raw.verdict, TtRawVerdict::NoMate);
    let cert = engine
        .extract_disproof_certificate(&board, &mut Control::new(None, None, Some(1_000_000)))
        .expect("extraction must not abort")
        .expect("cyclic rook with pawn hand must yield a positional strategy");
    assert_eq!(
        verify_disproof_certificate(&board, &cert, &mut Control::unlimited()),
        Ok(true),
        "control: certificate verifies against its own root"
    );

    // Same squares, pawn removed from the attacker's hand.
    let fewer = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
    assert_eq!(
        verify_disproof_certificate(&fewer, &cert, &mut Control::unlimited()),
        Ok(false),
        "certificate must not transfer to a root with a different hand"
    );

    // Same squares, extra pawn in hand.
    let more = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b 2p 1").unwrap();
    assert_eq!(
        verify_disproof_certificate(&more, &cert, &mut Control::unlimited()),
        Ok(false),
        "certificate must not transfer to a root with a larger hand"
    );

    // Same position, opposite side to move (attacker field mismatch).
    let flipped = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 w p 1").unwrap();
    assert_eq!(
        verify_disproof_certificate(&flipped, &cert, &mut Control::unlimited()),
        Ok(false),
        "certificate must not verify for the opposite side to move"
    );
}

// ---------------------------------------------------------------------------
// Cancellation / deadline / budget: definite verdicts must degrade
// ---------------------------------------------------------------------------

#[test]
fn cancelled_or_deadline_tt_paths_return_only_unknown() {
    let board = Board::from_sfen(Z076).unwrap();

    // Pre-set stop flag, end to end through DfpnSolver's TT path.
    let stop = Arc::new(AtomicBool::new(true));
    let mut s = DfpnSolver::new(2_000_000);
    s.set_use_tt_engine(true);
    s.set_tt_mb(1);
    s.set_cancellation(Some(stop), None);
    assert!(
        matches!(s.solve(&board), DfpnResult::Unknown { .. }),
        "pre-cancelled TT solve must be Unknown"
    );

    // Deadline already in the past.
    let mut s = DfpnSolver::new(2_000_000);
    s.set_use_tt_engine(true);
    s.set_tt_mb(1);
    s.set_cancellation(None, Some(Instant::now() - Duration::from_secs(1)));
    assert!(
        matches!(s.solve(&board), DfpnResult::Unknown { .. }),
        "past-deadline TT solve must be Unknown"
    );

    // Raw engine with a pre-set stop flag: raw verdict itself is
    // Unknown (read via the verified run's raw stats, finding F5).
    let stop = Arc::new(AtomicBool::new(true));
    let mut engine = TtSolver::with_clusters_for_test(16);
    engine.configure(true, true, 2_000_000, Some(stop), None);
    let v = engine
        .solve_verified(&board, &mut Control::unlimited())
        .expect("verified solve must not abort under an unlimited control");
    assert_eq!(v.raw.verdict, TtRawVerdict::Unknown);
    assert!(matches!(v.verdict, TtVerifiedVerdict::Unknown));
}

#[test]
fn certification_aborts_on_exhausted_control() {
    // A zero node budget for the certification control must turn
    // solve_verified into an Err (which callers map to Unknown), never
    // into a definite verdict.
    let board = Board::from_sfen(MATE_IN_1).unwrap();
    let mut engine = TtSolver::with_clusters_for_test(16);
    engine.configure(true, true, 100_000, None, None);
    let mut ctl = Control::new(None, None, Some(0));
    assert!(
        engine.solve_verified(&board, &mut ctl).is_err(),
        "zero-budget certification must abort, not certify"
    );

    // Certificate verification itself must charge steps and abort
    // instead of returning Ok(true) when the budget runs out.
    let board = Board::from_sfen(CYCLIC_ROOK_PAWN).unwrap();
    let mut engine = TtSolver::with_clusters_for_test(64);
    engine.configure(true, true, 500_000, None, None);
    let v = engine
        .solve_verified(&board, &mut Control::unlimited())
        .expect("verified solve must not abort under an unlimited control");
    assert_eq!(v.raw.verdict, TtRawVerdict::NoMate);
    let cert = engine
        .extract_disproof_certificate(&board, &mut Control::new(None, None, Some(1_000_000)))
        .unwrap()
        .expect("cyclic rook with pawn hand must yield a strategy");
    assert!(cert.len() > 2, "test needs a multi-node certificate");
    let mut ctl = Control::new(None, None, Some(0));
    assert!(
        verify_disproof_certificate(&board, &cert, &mut ctl).is_err(),
        "zero-budget certificate verification must abort, not accept"
    );
}

// ---------------------------------------------------------------------------
// Extraction robustness (review finding F1)
// ---------------------------------------------------------------------------

#[test]
fn extraction_on_strategyless_position_fails_instead_of_crashing() {
    // The interposition position is Mate(5) (oracle, cap 5M): it has
    // no disproof strategy. Extraction used to recurse along simple
    // paths until the process aborted with a stack overflow at large
    // step budgets instead of failing cleanly (None / Err), which on
    // the production path would break the "certification failure ->
    // Unknown" contract if a wrong raw NoMate ever routed such a
    // position into extraction. If the process aborts, this whole
    // test binary dies, so a passing run is the assertion.
    let board = Board::from_sfen("3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1").unwrap();
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            let mut engine = TtSolver::with_clusters_for_test(64);
            engine.configure(true, true, 500_000, None, None);
            let mut ctl = Control::new(None, None, Some(600_000));
            let r = engine.extract_disproof_certificate(&board, &mut ctl);
            matches!(r, Ok(None) | Err(_))
        })
        .unwrap();
    let clean = handle.join().expect("extraction thread panicked");
    assert!(clean, "strategy-less extraction must end as None or Err");
}

// ---------------------------------------------------------------------------
// Raw -> verified downgrade accounting
// ---------------------------------------------------------------------------

#[test]
fn raw_definite_verdicts_downgrade_only_downward() {
    let (mut raw_mate, mut raw_nomate, mut raw_unknown) = (0usize, 0usize, 0usize);
    let (mut ver_mate, mut ver_nomate, mut ver_unknown) = (0usize, 0usize, 0usize);
    for sfen in CORPUS {
        let board = Board::from_sfen(sfen).unwrap();
        let mut e1 = TtSolver::with_clusters_for_test(8);
        e1.configure(true, true, 100_000, None, None);
        let raw = e1
            .solve_verified(&board, &mut Control::unlimited())
            .expect("verified solve must not abort under an unlimited control")
            .raw
            .verdict;
        let mut e2 = TtSolver::with_clusters_for_test(8);
        e2.configure(true, true, 100_000, None, None);
        let ver = e2
            .solve_verified(&board, &mut Control::unlimited())
            .unwrap()
            .verdict;
        match raw {
            TtRawVerdict::Mate => raw_mate += 1,
            TtRawVerdict::NoMate => raw_nomate += 1,
            TtRawVerdict::Unknown => raw_unknown += 1,
        }
        match (&raw, &ver) {
            (_, TtVerifiedVerdict::Mate(_)) => ver_mate += 1,
            (_, TtVerifiedVerdict::NoMate(_)) => ver_nomate += 1,
            (_, TtVerifiedVerdict::Unknown) => ver_unknown += 1,
        }
        // The verified run repeats the identical deterministic raw
        // search, so a certified verdict must agree in direction with
        // the raw one, and a raw Unknown can never become definite.
        match (&raw, &ver) {
            (TtRawVerdict::Unknown, TtVerifiedVerdict::Mate(_))
            | (TtRawVerdict::Unknown, TtVerifiedVerdict::NoMate(_))
            | (TtRawVerdict::Mate, TtVerifiedVerdict::NoMate(_))
            | (TtRawVerdict::NoMate, TtVerifiedVerdict::Mate(_)) => {
                panic!("verified verdict escapes its raw verdict on {sfen}")
            }
            _ => {}
        }
    }
    eprintln!(
        "downgrade accounting (clusters=8, dom+delay, corpus=16): \
         raw Mate={raw_mate} NoMate={raw_nomate} Unknown={raw_unknown}; \
         verified Mate={ver_mate} NoMate={ver_nomate} Unknown={ver_unknown}"
    );
    assert!(
        raw_mate + raw_nomate > 0,
        "raw search must decide something"
    );
}

// ---------------------------------------------------------------------------
// Differential matrix on configurations the author's suite did not run
// ---------------------------------------------------------------------------

/// Run `f` on a thread with a large stack. The verified TT path
/// extracts certificates with recursion up to `MAX_EXTRACT_DEPTH`;
/// in debug builds the frames overflow the default test-thread
/// stack (the same reason the extraction regression tests below
/// spawn explicit-stack threads).
fn run_on_big_stack(f: fn()) {
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(f)
        .unwrap();
    handle.join().expect("big-stack test thread panicked");
}

#[test]
fn differential_matrix_on_unrun_configurations() {
    run_on_big_stack(differential_matrix_on_unrun_configurations_impl);
}

fn differential_matrix_on_unrun_configurations_impl() {
    let configs: &[(usize, bool, bool)] = &[
        (2, true, true),
        (2, false, false),
        (256, true, true),
        (256, false, false),
        (8, false, true),
        (8, true, false),
    ];
    let (mut certified_mate, mut certified_nomate, mut unknowns) = (0usize, 0usize, 0usize);
    for &(clusters, dom, delay) in configs {
        for sfen in CORPUS {
            let board = Board::from_sfen(sfen).unwrap();
            let (expected, _) = oracle_solve(&board, 50_000);
            match verified_solve(sfen, clusters, dom, delay, 100_000) {
                TtVerifiedVerdict::Mate(dag) => {
                    certified_mate += 1;
                    assert_ne!(
                        expected,
                        OracleVerdict::NoMate,
                        "certified Mate contradicts oracle NoMate \
                         (clusters={clusters}, dom={dom}, delay={delay}) on {sfen}"
                    );
                    assert_eq!(
                        check_proof_dag_for_controlled(
                            &board,
                            &dag,
                            board.turn,
                            &mut Control::unlimited()
                        ),
                        Ok(true),
                        "certified Mate carries an invalid DAG on {sfen}"
                    );
                }
                TtVerifiedVerdict::NoMate(cert) => {
                    certified_nomate += 1;
                    assert!(
                        !matches!(expected, OracleVerdict::Mate(_)),
                        "certified NoMate contradicts oracle Mate \
                         (clusters={clusters}, dom={dom}, delay={delay}) on {sfen}"
                    );
                    assert_eq!(
                        verify_disproof_certificate(&board, &cert, &mut Control::unlimited()),
                        Ok(true),
                        "certified NoMate fails re-verification on {sfen}"
                    );
                }
                TtVerifiedVerdict::Unknown => unknowns += 1,
            }
        }
    }
    eprintln!(
        "unrun-config matrix: certified Mate={certified_mate}, \
         NoMate={certified_nomate}, Unknown={unknowns} \
         ({} solves)",
        configs.len() * CORPUS.len()
    );
    assert!(
        certified_mate + certified_nomate >= 10,
        "matrix must produce a non-trivial number of certified verdicts"
    );
}

// ---------------------------------------------------------------------------
// Reprove stress: tiny TT on mate positions must never certify NoMate
// ---------------------------------------------------------------------------

#[test]
fn reprove_stress_on_mate_positions() {
    for (clusters, dom, delay) in [(1usize, true, true), (1, false, false), (2, true, false)] {
        let v = verified_solve(Z076, clusters, dom, delay, 2_000_000);
        assert!(
            !matches!(v, TtVerifiedVerdict::NoMate(_)),
            "z076 certified NoMate under clusters={clusters}, dom={dom}, delay={delay}"
        );
        if let TtVerifiedVerdict::Mate(dag) = &v {
            let board = Board::from_sfen(Z076).unwrap();
            assert_eq!(
                check_proof_dag_for_controlled(&board, dag, board.turn, &mut Control::unlimited()),
                Ok(true),
                "z076 tiny-TT Mate carries an invalid DAG"
            );
        }
    }
    let v = verified_solve(Z010, 2, true, true, 2_000_000);
    assert!(
        !matches!(v, TtVerifiedVerdict::NoMate(_)),
        "z010 certified NoMate under 2-cluster TT"
    );
    if let TtVerifiedVerdict::Mate(dag) = &v {
        let board = Board::from_sfen(Z010).unwrap();
        assert_eq!(
            check_proof_dag_for_controlled(&board, dag, board.turn, &mut Control::unlimited()),
            Ok(true),
            "z010 tiny-TT Mate carries an invalid DAG"
        );
    }
}

// ---------------------------------------------------------------------------
// Random-playout differential fuzz (positions in no other corpus)
// ---------------------------------------------------------------------------

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[test]
fn random_playout_positions_never_contradict_oracle() {
    run_on_big_stack(random_playout_positions_never_contradict_oracle_impl);
}

fn random_playout_positions_never_contradict_oracle_impl() {
    let starts = [
        "4k4/9/4G4/9/9/9/9/4r4/4K4 b G 1",
        "k6r1/9/9/9/9/9/9/6g2/6B1K b - 1",
        "9/7pp/6G2/7Pk/7p1/7S1/6B2/9/9 b - 1",
        "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1",
        "7gk/9/8P/9/9/9/9/9/7R1 b R 1",
        "4k4/3g5/4P4/9/9/9/9/4r4/4K4 b SG2p 1",
    ];
    let mut rng = XorShift(0x9E3779B97F4A7C15);
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut positions: Vec<Board> = Vec::new();
    for sfen in starts {
        for _episode in 0..24 {
            let mut board = Board::from_sfen(sfen).unwrap();
            let plies = 2 + (rng.next() % 11) as usize;
            for _ in 0..plies {
                let moves = legal_moves(&board);
                if moves.is_empty() {
                    break;
                }
                let mv = moves[(rng.next() as usize) % moves.len()];
                board = board.apply(mv);
                if seen.insert((board.hash, board.board_hash2)) {
                    positions.push(board.clone());
                }
                if positions.len() >= 220 {
                    break;
                }
            }
            if positions.len() >= 220 {
                break;
            }
        }
        if positions.len() >= 220 {
            break;
        }
    }

    let configs: &[(usize, bool, bool)] = &[
        (1, true, true),
        (8, true, false),
        (64, false, true),
        (8, false, false),
    ];
    let (mut decided, mut certified, mut downgraded) = (0usize, 0usize, 0usize);
    for (i, board) in positions.iter().enumerate() {
        let (expected, _) = oracle_solve(board, 20_000);
        let &(clusters, dom, delay) = &configs[i % configs.len()];
        let mut engine = TtSolver::with_clusters_for_test(clusters);
        engine.configure(dom, delay, 60_000, None, None);
        // Production-shaped certification control: DfpnSolver passes
        // its node-budgeted Control, so extraction steps are bounded.
        // (An unlimited control lets certificate extraction expand
        // without bound on wild playout positions and exhausts
        // memory; an Err here is what production maps to Unknown.)
        let mut ctl = Control::new(None, None, Some(150_000));
        let v = match engine.solve_verified(board, &mut ctl) {
            Ok(out) => out.verdict,
            Err(_) => TtVerifiedVerdict::Unknown,
        };
        match (&expected, &v) {
            (OracleVerdict::Mate(_), TtVerifiedVerdict::NoMate(_))
            | (OracleVerdict::NoMate, TtVerifiedVerdict::Mate(_)) => {
                panic!(
                    "certified verdict contradicts oracle on playout position \
                     {} (clusters={clusters}, dom={dom}, delay={delay})",
                    board.to_sfen()
                );
            }
            _ => {}
        }
        match &v {
            TtVerifiedVerdict::Mate(dag) => {
                certified += 1;
                assert_eq!(
                    check_proof_dag_for_controlled(
                        board,
                        dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true),
                    "fuzz: certified Mate with invalid DAG on {}",
                    board.to_sfen()
                );
            }
            TtVerifiedVerdict::NoMate(cert) => {
                certified += 1;
                assert_eq!(
                    verify_disproof_certificate(board, cert, &mut Control::unlimited()),
                    Ok(true),
                    "fuzz: certified NoMate fails re-verification on {}",
                    board.to_sfen()
                );
            }
            TtVerifiedVerdict::Unknown => {}
        }
        if !matches!(expected, OracleVerdict::Unknown) {
            decided += 1;
            if matches!(v, TtVerifiedVerdict::Unknown) {
                downgraded += 1;
            }
        }
    }
    eprintln!(
        "playout fuzz: {} positions, oracle decided {decided}, \
         certified {certified}, oracle-decided but verified-Unknown {downgraded}",
        positions.len()
    );
    assert!(positions.len() >= 100, "fuzz must cover a real sample");
    assert!(decided >= 20, "oracle must decide a non-trivial share");
}

// ---------------------------------------------------------------------------
// DfpnSolver end-to-end in the (domination off, delayed off) combination
// ---------------------------------------------------------------------------

#[test]
fn dfpn_tt_path_without_dominance_or_delay() {
    // The author's end-to-end test ran with dominance + delay enabled;
    // the plain combination must obey the same boundary.
    for sfen in CORPUS {
        let board = Board::from_sfen(sfen).unwrap();
        let (expected, _) = oracle_solve(&board, 50_000);
        let mut s = DfpnSolver::new(100_000);
        s.set_use_tt_engine(true);
        s.set_tt_mb(1);
        s.set_use_dominance(false);
        s.set_delayed_interpositions(false);
        s.set_solve_mode(SolveMode::ProofDagOnly);
        match (&expected, s.solve(&board)) {
            (OracleVerdict::NoMate, DfpnResult::Mate { .. }) => {
                panic!("DfpnSolver TT (no dom/delay) Mate contradicts oracle on {sfen}")
            }
            (OracleVerdict::Mate(_), DfpnResult::NoMate { .. }) => {
                panic!("DfpnSolver TT (no dom/delay) NoMate contradicts oracle on {sfen}")
            }
            _ => {}
        }
    }
}
