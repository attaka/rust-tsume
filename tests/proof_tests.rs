//! Tests for strict-mate certificates and the independent checker
//! (Phase 0-D): build, verify, and tamper.

use rust_tsume::board::Board;
use rust_tsume::control::{Control, StopReason};
use rust_tsume::piece::Color;
use rust_tsume::proof::{
    build_proof, build_proof_dag_for_with_control, build_proof_for, build_proof_for_controlled,
    build_proof_for_with_control, check_proof, check_proof_dag, check_proof_for,
    check_proof_for_cancellable, clone_proof_controlled, proof_plies, proof_plies_controlled,
    verify_proof_covering, verify_proof_dag_covering, verify_proof_dag_strict, Proof, ProofDag,
    ProofDagNode, ProofId,
};
use rust_tsume::proofpieces::{attacker_hand_requirement_controlled, ProofPieces};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MATE1: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
const MATE1_W: &str = "1r7/9/9/9/9/9/p8/9/K8 w g 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

#[test]
fn certificate_for_mate_in_one_verifies() {
    for sfen in [MATE1, MATE1_W] {
        let b = Board::from_sfen(sfen).unwrap();
        let proof = build_proof(&b, 1).expect("mate in 1 must have a certificate");
        assert!(check_proof(&b, &proof));
        assert_eq!(proof_plies(&proof), 1);
    }
}

#[test]
fn certificate_for_z076_strict_mate_verifies() {
    // The full strict proof tree of z076 (9 plies): every defence
    // at every node is enumerated and checked independently.
    let b = Board::from_sfen(Z076).unwrap();
    let proof = build_proof(&b, 9).expect("z076 must have a certificate");
    assert!(check_proof(&b, &proof));
    assert_eq!(proof_plies(&proof), 9);
}

#[test]
fn checker_rejects_a_missing_defence() {
    let b = Board::from_sfen(Z076).unwrap();
    let proof = build_proof(&b, 9).unwrap();
    // Remove one reply from the first Defend node: the certificate
    // no longer covers every legal defence and must be rejected.
    fn drop_one_reply(p: &Proof) -> Proof {
        match p {
            Proof::Attack { mv, child } => Proof::Attack {
                mv: *mv,
                child: Box::new(drop_one_reply(child)),
            },
            Proof::Defend { replies } => {
                assert!(replies.len() >= 2, "need a branching defence node");
                Proof::Defend {
                    replies: replies[1..].to_vec(),
                }
            }
            Proof::Mated => Proof::Mated,
        }
    }
    assert!(!check_proof(&b, &drop_one_reply(&proof)));
}

#[test]
fn checker_rejects_wrong_claims() {
    let b = Board::from_sfen(MATE1).unwrap();
    // "Mated" at the root: the attacker is to move, not mated.
    assert!(!check_proof(&b, &Proof::Mated));
    // A certificate built for a different position must not verify
    // here (positions are compared as full data, not hashes).
    let other = Board::from_sfen(MATE1_W).unwrap();
    let proof_other = build_proof(&other, 1).unwrap();
    assert!(!check_proof(&b, &proof_other));
}

#[test]
fn no_certificate_within_too_few_plies() {
    // z076 needs 9 plies strictly; a 7-ply budget finds nothing.
    // (Builder failure is not a no-mate proof -- see SEMANTICS.md.)
    let b = Board::from_sfen(Z076).unwrap();
    assert!(build_proof(&b, 7).is_none());
}

/// Phase 0.1-1: the builder takes the attacker explicitly.
/// Case 1 (attacker to move, Black attacker): z076 root.
#[test]
fn build_proof_for_attacker_to_move_black() {
    let b = Board::from_sfen(Z076).unwrap();
    let proof = build_proof_for(&b, Color::Black, 9).expect("z076 certificate");
    assert!(matches!(proof, Proof::Attack { .. }));
    assert!(check_proof_for(&b, &proof, Color::Black));
}

/// Case 2 (defender to move, Black attacker): the position after
/// z076's first move. The turn-based builder would certify the
/// wrong side here; the explicit-attacker builder must produce a
/// Defend-rooted tree that validates for Black.
#[test]
fn build_proof_for_defender_to_move_black() {
    let b = Board::from_sfen(Z076).unwrap();
    let root = build_proof_for(&b, Color::Black, 9).unwrap();
    let first = match &root {
        Proof::Attack { mv, .. } => *mv,
        _ => panic!("root must be Attack"),
    };
    let b2 = b.apply(first);
    assert_eq!(b2.turn, Color::White);
    let proof = build_proof_for(&b2, Color::Black, 8).expect("defender-start certificate");
    assert!(matches!(proof, Proof::Defend { .. }));
    assert!(check_proof_for(&b2, &proof, Color::Black));
    // The old turn-based entry point must not yield a Black-valid
    // certificate for this board (it builds for White instead).
    if let Some(wrong) = build_proof(&b2, 8) {
        assert!(!check_proof_for(&b2, &wrong, Color::Black));
    }
}

/// Case 3 (attacker to move, White attacker): the mirrored
/// mate-in-1.
#[test]
fn build_proof_for_attacker_to_move_white() {
    let b = Board::from_sfen(MATE1_W).unwrap();
    let proof = build_proof_for(&b, Color::White, 1).expect("white mate-in-1 certificate");
    assert!(check_proof_for(&b, &proof, Color::White));
}

/// Case 4 (defender to move, White attacker): after White's
/// mating move the Black king is mated; the builder must return
/// the Mated leaf for a Black-to-move board under White attack.
#[test]
fn build_proof_for_defender_to_move_white() {
    let b = Board::from_sfen(MATE1_W).unwrap();
    let root = build_proof_for(&b, Color::White, 1).unwrap();
    let first = match &root {
        Proof::Attack { mv, .. } => *mv,
        _ => panic!("root must be Attack"),
    };
    let b2 = b.apply(first);
    assert_eq!(b2.turn, Color::Black);
    let proof = build_proof_for(&b2, Color::White, 0).expect("mated leaf");
    assert!(matches!(proof, Proof::Mated));
    assert!(check_proof_for(&b2, &proof, Color::White));
}

/// Phase 0.1-3: cancellation is polled during the build, and the
/// outcome reports the nodes actually consumed.
#[test]
fn build_proof_controlled_cancellation_and_accounting() {
    let b = Board::from_sfen(Z076).unwrap();
    // Pre-set stop flag: the build must abort and say so.
    let stop = AtomicBool::new(true);
    let out = build_proof_for_controlled(&b, Color::Black, 9, 4_000_000, Some(&stop), None);
    assert!(out.cancelled);
    assert!(out.proof.is_none());
    // Past deadline: same.
    let past = Instant::now() - Duration::from_secs(1);
    let out = build_proof_for_controlled(&b, Color::Black, 9, 4_000_000, None, Some(past));
    assert!(out.cancelled);
    assert!(out.proof.is_none());
    // Unimpeded: proof found, and the consumed count is the real
    // usage, well below the full allowance.
    let out = build_proof_for_controlled(&b, Color::Black, 9, 4_000_000, None, None);
    assert!(!out.cancelled);
    assert!(out.proof.is_some());
    assert!(out.nodes_used > 0 && out.nodes_used < 4_000_000);
}

/// Phase 0.1-3: the checker is cancellable too.
#[test]
fn check_proof_cancellable_reports_cancellation() {
    let b = Board::from_sfen(Z076).unwrap();
    let proof = build_proof(&b, 9).unwrap();
    let stop = AtomicBool::new(true);
    assert_eq!(
        check_proof_for_cancellable(&b, &proof, Color::Black, Some(&stop), None),
        None
    );
    stop.store(false, Ordering::Relaxed);
    assert_eq!(
        check_proof_for_cancellable(&b, &proof, Color::Black, Some(&stop), None),
        Some(true)
    );
}

#[test]
fn control_distinguishes_stop_reasons_across_proof_operations() {
    let b = Board::from_sfen(Z076).unwrap();
    let proof = build_proof(&b, 9).unwrap();

    // NodeBudget vs Cancelled vs Deadline on verify_proof_covering
    let mut ctl_budget = Control::new(None, None, Some(3));
    assert_eq!(
        verify_proof_covering(&b, &proof, Color::Black, &mut ctl_budget),
        Err(StopReason::NodeBudget)
    );

    let stop = AtomicBool::new(true);
    let mut ctl_cancel = Control::new(Some(&stop), None, None);
    assert_eq!(
        verify_proof_covering(&b, &proof, Color::Black, &mut ctl_cancel),
        Err(StopReason::Cancelled)
    );

    let past = Instant::now() - Duration::from_secs(1);
    let mut ctl_deadline = Control::new(None, Some(past), None);
    assert_eq!(
        verify_proof_covering(&b, &proof, Color::Black, &mut ctl_deadline),
        Err(StopReason::Deadline)
    );

    // clone_proof_controlled, proof_plies_controlled, attacker_hand_requirement_controlled
    let mut ctl_clone = Control::new(None, None, Some(2));
    assert_eq!(
        clone_proof_controlled(&proof, &mut ctl_clone),
        Err(StopReason::NodeBudget)
    );

    let mut ctl_plies = Control::new(None, None, Some(2));
    assert_eq!(
        proof_plies_controlled(&proof, &mut ctl_plies),
        Err(StopReason::NodeBudget)
    );

    let mut ctl_hand = Control::new(None, None, Some(2));
    assert_eq!(
        attacker_hand_requirement_controlled(&b, &proof, Color::Black, &mut ctl_hand),
        Err(StopReason::NodeBudget)
    );

    // Normal unlimited verification succeeds with upper_bound == 9
    let mut ctl_ok = Control::unlimited();
    let verified = verify_proof_covering(&b, &proof, Color::Black, &mut ctl_ok)
        .unwrap()
        .expect("z076 verifies");
    assert_eq!(verified.upper_bound, 9);
    assert_eq!(verified.pv.len(), 9);
    assert!(verified.visited_nodes > 0);

    // build_proof_for_with_control distinguishes NodeBudget (not cancelled) vs failure
    let mut ctl_build_budget = Control::new(None, None, Some(5));
    let out_budget = build_proof_for_with_control(&b, Color::Black, 9, &mut ctl_build_budget);
    assert!(out_budget.proof.is_none());
    assert!(!out_budget.cancelled);
    assert_eq!(out_budget.stop_reason, Some(StopReason::NodeBudget));
    assert!(out_budget.nodes_used > 1);

    let mut ctl_build_fail = Control::unlimited();
    let out_fail = build_proof_for_with_control(&b, Color::Black, 7, &mut ctl_build_fail);
    assert!(out_fail.proof.is_none());
    assert!(!out_fail.cancelled);
    assert_eq!(out_fail.stop_reason, None);
}

#[test]
fn build_proof_for_with_control_mid_run_cancellation() {
    let b = Board::from_sfen(Z076).unwrap();
    let stop = AtomicBool::new(false);
    let stop_bg = &stop;
    // Build with a thread that flips `stop` mid-execution on a larger max_plies
    // or verify `stop` flipped asynchronously interrupts `build_proof_for_with_control`.
    let out = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(5));
            stop_bg.store(true, Ordering::Relaxed);
        });
        let mut ctl = Control::new(Some(&stop), None, Some(10_000_000));
        build_proof_for_with_control(&b, Color::Black, 15, &mut ctl)
    });
    // Either cancelled mid-flight (nodes_used > 1) or completed very quickly if <5ms;
    // ensure it never returns a bogus non-cancelled stop_reason.
    if out.cancelled {
        assert!(out.proof.is_none());
        assert_eq!(out.stop_reason, Some(StopReason::Cancelled));
    } else {
        assert!(out.proof.is_some());
    }
}

#[test]
fn build_proof_for_with_control_reports_build_and_clone_stats() {
    let b = Board::from_sfen(Z076).unwrap();
    let mut ctl = Control::new(None, None, Some(2_000_000));
    let out = build_proof_for_with_control(&b, Color::Black, 9, &mut ctl);
    assert!(out.proof.is_some());
    assert!(out.stats.build_calls > 0);
    assert!(out.stats.clone_calls > 0);
    assert!(out.stats.clone_nodes >= out.stats.clone_calls);
    assert!(out.nodes_used >= out.stats.build_calls + out.stats.clone_nodes);
}

#[test]
fn proof_dag_checker_accepts_shared_dag_and_rejects_cycles_oob_and_missing_defences() {
    let b = Board::from_sfen(Z076).unwrap();
    let mut ctl = Control::new(None, None, Some(500_000));
    let out = build_proof_dag_for_with_control(&b, Color::Black, 9, &mut ctl);
    let dag = out.dag.expect("z076 should produce a ProofDag");
    assert!(check_proof_dag(&b, &dag));

    // Shared ProofId references (e.g. multiple branches pointing to MATED_ID / memoized nodes)
    // mean unique arena nodes can be referenced multiple times.
    let mut refs_to_mated = 0usize;
    for node in &dag.nodes {
        match node {
            ProofDagNode::Attack { child, .. } if *child == ProofDag::MATED_ID => {
                refs_to_mated += 1;
            }
            ProofDagNode::Defend { replies } => {
                refs_to_mated += replies
                    .iter()
                    .filter(|(_, cid)| *cid == ProofDag::MATED_ID)
                    .count();
            }
            _ => {}
        }
    }
    assert!(refs_to_mated >= 2, "expected shared references to MATED_ID");

    // 1. Out-of-bounds ProofId must be rejected cleanly.
    let mut oob = dag.clone();
    if let Some(ProofDagNode::Attack { child, .. }) = oob.nodes.get_mut(oob.root.0 as usize) {
        *child = ProofId(99_999);
    } else {
        panic!("expected Attack node at z076 root");
    }
    assert!(!check_proof_dag(&b, &oob));

    // 2. Cyclic ProofId pointing back to root must be rejected without overflowing stack.
    let mut cyclic = dag.clone();
    let root_id = cyclic.root;
    if let Some(ProofDagNode::Attack { child, .. }) = cyclic.nodes.get_mut(root_id.0 as usize) {
        *child = root_id;
    }
    assert!(!check_proof_dag(&b, &cyclic));

    // 3. Missing defender evasion on a node reachable from root must be rejected cleanly.
    let mut missing_def = dag;
    let mut cur = missing_def.root;
    let mut target_idx: Option<usize> = None;
    let mut steps = 0usize;
    while steps < 100 {
        steps += 1;
        match &missing_def.nodes[cur.0 as usize] {
            ProofDagNode::Attack { child, .. } => cur = *child,
            ProofDagNode::Defend { replies } => {
                if replies.len() > 1 {
                    target_idx = Some(cur.0 as usize);
                    break;
                }
                if let Some((_, next)) = replies.first() {
                    cur = *next;
                } else {
                    break;
                }
            }
            ProofDagNode::Mated => break,
        }
    }
    let idx = target_idx.expect("expected a reachable Defend node with >= 2 replies in z076");
    if let ProofDagNode::Defend { replies } = &mut missing_def.nodes[idx] {
        replies.pop();
    }
    assert!(!check_proof_dag(&b, &missing_def));
}

#[test]
fn build_proof_dag_for_with_control_matches_z076_and_verifies() {
    let b = Board::from_sfen(Z076).unwrap();
    let mut ctl = Control::new(None, None, Some(500_000));
    let out = build_proof_dag_for_with_control(&b, Color::Black, 9, &mut ctl);
    let dag = out.dag.expect("z076 ProofDag should build");
    assert!(out.stop_reason.is_none());
    assert!(out.nodes_used > 0);
    assert!(check_proof_dag(&b, &dag));

    let mut ver_ctl = Control::unlimited();
    let verified = verify_proof_dag_covering(&b, &dag, Color::Black, &mut ver_ctl)
        .unwrap()
        .expect("z076 ProofDag covering check should succeed");
    assert_eq!(verified.upper_bound, 9);
    assert_eq!(verified.pv.len(), 9);

    // Round-trip through ProofPieces DAG cache.
    let mut ppt = ProofPieces::new();
    let mut ins_ctl = Control::unlimited();
    assert!(ppt
        .insert_dag_controlled(&b, Arc::new(dag), Color::Black, &mut ins_ctl)
        .unwrap());
    let mut lkp_ctl = Control::unlimited();
    let (reused_vp, reused_dag) = ppt
        .lookup_dag_controlled(&b, Color::Black, &mut lkp_ctl)
        .unwrap()
        .expect("z076 ProofDag lookup should hit");
    assert_eq!(reused_vp.upper_bound, 9);
    assert!(check_proof_dag(&b, &reused_dag));
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "2 MiB stack check requires a release build"
)]
fn covering_verifiers_respect_depth_cap_on_two_mib_stack() {
    use rust_tsume::board::Move;
    use rust_tsume::movegen::{checking_moves, legal_moves};

    let board = Board::from_sfen("k8/9/9/9/9/9/9/9/1R6K b - 1").unwrap();
    let mut position = board.clone();
    let mut line = Vec::new();
    // Repeat a legal rook check and king evasion cycle to exercise the
    // recursion limit. The chain has no valid mating leaf.
    let moves = ["8i9i", "9a8a", "9i8i", "8a9a"];
    for ply in 0..3201 {
        let mv = Move::from_usi(moves[ply % 4]).unwrap();
        if ply % 2 == 0 {
            assert!(checking_moves(&position).contains(&mv));
        } else {
            // The verifier must descend this reply before checking any siblings.
            assert_eq!(legal_moves(&position).first(), Some(&mv), "ply {ply}");
        }
        line.push(mv);
        position = position.apply(mv);
    }

    for depth in [2047, 2048, 2049, 3201] {
        let mut tree = Proof::Mated;
        let mut dag = ProofDag::new();
        let mut root = dag.add_defend(Vec::new());
        for (ply, &mv) in line[..depth].iter().enumerate().rev() {
            if ply % 2 == 0 {
                tree = Proof::Attack {
                    mv,
                    child: Box::new(tree),
                };
                root = dag.add_attack(mv, root);
            } else {
                tree = Proof::Defend {
                    replies: vec![(mv, tree)],
                };
                root = dag.add_defend(vec![(mv, root)]);
            }
        }
        dag.set_root(root);

        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(2 * 1024 * 1024)
                .spawn_scoped(scope, || {
                    let expected_visits = (depth.min(2048) + 1) as u64;
                    let mut ctl = Control::unlimited();
                    assert!(matches!(
                        verify_proof_covering(&board, &tree, board.turn, &mut ctl),
                        Ok(None)
                    ));
                    assert_eq!(ctl.nodes_used(), expected_visits, "tree depth {depth}");
                    let mut ctl = Control::unlimited();
                    assert!(matches!(
                        verify_proof_dag_covering(&board, &dag, board.turn, &mut ctl),
                        Ok(None)
                    ));
                    assert_eq!(ctl.nodes_used(), expected_visits, "DAG depth {depth}");
                })
                .unwrap()
                .join()
                .unwrap();
        });
    }
}

#[test]
fn verify_proof_dag_strict_matches_check_plus_covering_and_rejects_forgeries() {
    let b = Board::from_sfen(Z076).unwrap();
    let mut ctl = Control::new(None, None, Some(500_000));
    let dag = build_proof_dag_for_with_control(&b, Color::Black, 9, &mut ctl)
        .dag
        .expect("z076 ProofDag should build");

    // Positive control: matches check_proof_dag + verify_proof_dag_covering.
    let vp_strict = verify_proof_dag_strict(&b, &dag, Color::Black, &mut Control::unlimited())
        .unwrap()
        .expect("valid z076 DAG must pass strict verifier");
    let vp_cov = verify_proof_dag_covering(&b, &dag, Color::Black, &mut Control::unlimited())
        .unwrap()
        .expect("valid z076 DAG must pass covering verifier");
    assert_eq!(vp_strict.upper_bound, vp_cov.upper_bound);
    assert_eq!(vp_strict.pv.len(), vp_strict.upper_bound);
    assert!(rust_tsume::solver::verify_pv(&b, &vp_strict.pv));

    // 1. Duplicate defence reply on a reachable Defend node (strict rejects).
    let mut dup_def = dag.clone();
    let mut cur = dup_def.root;
    let mut def_idx = None;
    for _ in 0..100 {
        match &dup_def.nodes[cur.0 as usize] {
            ProofDagNode::Attack { child, .. } => cur = *child,
            ProofDagNode::Defend { replies } => {
                if replies.len() >= 2 {
                    def_idx = Some(cur.0 as usize);
                    break;
                }
                if let Some((_, next)) = replies.first() {
                    cur = *next;
                } else {
                    break;
                }
            }
            ProofDagNode::Mated => break,
        }
    }
    let idx = def_idx.expect("z076 DAG must have a reachable branching Defend node");
    if let ProofDagNode::Defend { replies } = &mut dup_def.nodes[idx] {
        let first = replies[0];
        replies.pop();
        replies.push(first);
    }
    assert_eq!(
        verify_proof_dag_strict(&b, &dup_def, Color::Black, &mut Control::unlimited()).unwrap(),
        None,
        "duplicate reply must be rejected by strict verifier"
    );

    // 2. Extra bogus reply appended (strict rejects replies.len() != legal.len()).
    let mut extra_def = dag.clone();
    if let ProofDagNode::Defend { replies } = &mut extra_def.nodes[idx] {
        let first = replies[0];
        replies.push(first);
    }
    assert_eq!(
        verify_proof_dag_strict(&b, &extra_def, Color::Black, &mut Control::unlimited()).unwrap(),
        None,
        "extra reply must be rejected by strict verifier"
    );

    // 3. Cycle and out-of-bounds ProofId.
    let mut cyclic = dag.clone();
    let root_id = cyclic.root;
    if let Some(ProofDagNode::Attack { child, .. }) = cyclic.nodes.get_mut(root_id.0 as usize) {
        *child = root_id;
    }
    assert_eq!(
        verify_proof_dag_strict(&b, &cyclic, Color::Black, &mut Control::unlimited()).unwrap(),
        None
    );

    // 4. Control budget / cancellation propagation.
    let mut tiny_ctl = Control::new(None, None, Some(2));
    assert_eq!(
        verify_proof_dag_strict(&b, &dag, Color::Black, &mut tiny_ctl),
        Err(StopReason::NodeBudget)
    );
    let stop = AtomicBool::new(true);
    let mut stop_ctl = Control::new(Some(&stop), None, None);
    assert_eq!(
        verify_proof_dag_strict(&b, &dag, Color::Black, &mut stop_ctl),
        Err(StopReason::Cancelled)
    );
}
