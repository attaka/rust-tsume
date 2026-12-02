use rust_tsume::board::Board;
use rust_tsume::explain::{explain_proof, render};
use rust_tsume::piece::Color;
use rust_tsume::proof::{build_proof_for, ProofDag, ProofDagNode};

const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

#[test]
fn explains_a_covering_proof_with_every_defence() {
    let board = Board::from_sfen(Z076).expect("z076");
    let proof = build_proof_for(&board, Color::Black, 9).expect("z076 proof");
    let dag = ProofDag::from_proof(&proof);
    let explanation = explain_proof(&board, &dag, Color::Black).expect("explain");
    let text = render(&explanation);

    assert!(explanation.nodes > 1, "expected a tree, got one node");
    assert!(text.contains("mate"), "no mate leaf in:\n{text}");
    assert!(text.contains("..."), "no defender reply in:\n{text}");
    assert!(
        text.contains("1. "),
        "no numbered attacker move in:\n{text}"
    );
}

#[test]
fn rejects_a_proof_that_omits_a_defence() {
    let board = Board::from_sfen(Z076).expect("z076");
    let proof = build_proof_for(&board, Color::Black, 9).expect("z076 proof");
    let mut dag = ProofDag::from_proof(&proof);
    let victim = dag
        .nodes
        .iter()
        .position(|n| matches!(n, ProofDagNode::Defend { replies } if replies.len() > 1))
        .expect("z076 proof has a branching defence");
    if let ProofDagNode::Defend { replies } = &mut dag.nodes[victim] {
        replies.pop();
    }
    assert!(
        explain_proof(&board, &dag, Color::Black).is_err(),
        "an incomplete defence set must be rejected"
    );
}

#[test]
fn rejects_a_mated_node_on_a_live_position() {
    let board = Board::from_sfen(Z076).expect("z076");
    let dag = ProofDag::new(); // root = Mated
    let err = explain_proof(&board, &dag, Color::Black).expect_err("must reject");
    assert!(
        err.contains("Mated node at ply 0"),
        "unexpected error: {err}"
    );
}

#[test]
fn rejects_wrong_root_turn() {
    let board = Board::from_sfen(Z076).expect("z076");
    let dag = ProofDag::new();
    assert!(explain_proof(&board, &dag, Color::White).is_err());
}
