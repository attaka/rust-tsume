//! Tests for strict-mate certificates and the independent checker
//! (Phase 0-D): build, verify, and tamper.

use rust_tsume::board::Board;
use rust_tsume::piece::Color;
use rust_tsume::proof::{
    build_proof, build_proof_for, build_proof_for_controlled, check_proof, check_proof_for,
    check_proof_for_cancellable, proof_plies, Proof,
};
use std::sync::atomic::{AtomicBool, Ordering};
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
