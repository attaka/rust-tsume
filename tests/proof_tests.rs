//! Tests for strict-mate certificates and the independent checker
//! (Phase 0-D): build, verify, and tamper.

use rust_tsume::board::Board;
use rust_tsume::proof::{build_proof, check_proof, proof_plies, Proof};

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
