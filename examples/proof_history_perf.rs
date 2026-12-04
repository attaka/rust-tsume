//! Performance / memory comparison: positional DAG checker vs the
//! history-aware checker (REQ-002; the research director's approval
//! requires this comparison to be measured and recorded).
//!
//! Builds certificates for a few positions, then times
//! `check_proof_dag_for`, `check_proof_dag_history_for` (contracts
//! A and B) over repeated runs and reports DAG size. The history
//! checker is an additional, off-hot-path verifier; these numbers
//! document its cost, they are not a hot-path budget.

use rust_tsume::board::{Board, Move};
use rust_tsume::control::Control;
use rust_tsume::movegen::legal_moves;
use rust_tsume::piece::Color;
use rust_tsume::proof::{
    build_proof_dag_for_with_control, check_proof_dag_for, ProofDag, ProofDagNode, ProofId,
};
use rust_tsume::proof_history::{check_proof_dag_history_for, HistoryContract, HistoryVerdict};
use std::time::Instant;

const P_SFEN: &str = "4S4/9/4k4/8R/4S3R/B3N3B/9/9/K2L5 b - 1";
const MATE1: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

fn build_dag(board: &Board, attacker: Color, max_plies: usize) -> ProofDag {
    let mut ctl = Control::unlimited();
    build_proof_dag_for_with_control(board, attacker, max_plies, &mut ctl)
        .dag
        .expect("certificate must build")
}

fn merge_dag(dst: &mut ProofDag, src: &ProofDag) -> ProofId {
    let offset = dst.nodes.len() as u32 - 1;
    let remap = |id: ProofId| {
        if id.0 == 0 {
            ProofId(0)
        } else {
            ProofId(id.0 + offset)
        }
    };
    for node in &src.nodes[1..] {
        match node {
            ProofDagNode::Mated => {
                dst.nodes.push(ProofDagNode::Mated);
            }
            ProofDagNode::Attack { mv, child } => {
                dst.add_attack(*mv, remap(*child));
            }
            ProofDagNode::Defend { replies } => {
                let rs: Vec<(Move, ProofId)> =
                    replies.iter().map(|(m, c)| (*m, remap(*c))).collect();
                dst.add_defend(rs);
            }
        }
    }
    remap(src.root)
}

fn round_trip_dag(b0: &Board) -> ProofDag {
    let gp = build_dag(b0, Color::Black, 5);
    let m1 = Move::from_usi("5e4d").unwrap();
    let m2 = Move::from_usi("5c5d").unwrap();
    let m3 = Move::from_usi("4d5e").unwrap();
    let m4 = Move::from_usi("5d5c").unwrap();
    let b1 = b0.apply(m1);
    let replies1 = legal_moves(&b1);
    let b2 = b1.apply(m2);
    let b3 = b2.apply(m3);
    let replies3 = legal_moves(&b3);

    fn defend_node(
        dag: &mut ProofDag,
        board_after_check: &Board,
        replies: &[Move],
        cycle_reply: Move,
        cycle_child: ProofId,
    ) -> ProofId {
        let mut out: Vec<(Move, ProofId)> = Vec::new();
        for r in replies {
            if *r == cycle_reply {
                out.push((*r, cycle_child));
            } else {
                let sub_board = board_after_check.apply(*r);
                let sub = build_dag(&sub_board, Color::Black, 9);
                let root = merge_dag(dag, &sub);
                out.push((*r, root));
            }
        }
        dag.add_defend(out)
    }

    let mut dag = ProofDag::new();
    let gp_root = merge_dag(&mut dag, &gp);
    let d2 = defend_node(&mut dag, &b3, &replies3, m4, gp_root);
    let a2 = dag.add_attack(m3, d2);
    let d1 = defend_node(&mut dag, &b1, &replies1, m2, a2);
    let a1 = dag.add_attack(m1, d1);
    dag.set_root(a1);
    dag
}

fn bench(name: &str, board: &Board, dag: &ProofDag, attacker: Color, reps: usize) {
    let nodes = dag.len();
    let bytes = dag.estimated_bytes();
    let t = Instant::now();
    let mut ok = false;
    for _ in 0..reps {
        ok = check_proof_dag_for(board, dag, attacker);
    }
    let pos_us = t.elapsed().as_micros() as f64 / reps as f64;
    assert!(ok, "{name}: positional check must accept");

    let mut line = format!("{name}: nodes={nodes} dag_bytes={bytes} positional={pos_us:.1}us");
    for contract in [HistoryContract::ContractA, HistoryContract::ContractB] {
        let t = Instant::now();
        let mut verdict = None;
        for _ in 0..reps {
            verdict = Some(check_proof_dag_history_for(board, dag, attacker, contract));
        }
        let us = t.elapsed().as_micros() as f64 / reps as f64;
        let tag = match verdict {
            Some(HistoryVerdict::Accepted { upper_bound }) => format!("accept({upper_bound})"),
            Some(HistoryVerdict::Revisit { .. }) => "revisit".to_string(),
            _ => "invalid".to_string(),
        };
        line.push_str(&format!(" {contract:?}={us:.1}us[{tag}]"));
    }
    println!("{line}");
}

fn main() {
    let reps = 200;
    let mate1 = Board::from_sfen(MATE1).unwrap();
    let mate1_dag = build_dag(&mate1, Color::Black, 1);
    bench("mate1", &mate1, &mate1_dag, Color::Black, reps);

    let p = Board::from_sfen(P_SFEN).unwrap();
    let genuine = build_dag(&p, Color::Black, 5);
    bench(
        "roundtrip_position_genuine",
        &p,
        &genuine,
        Color::Black,
        reps,
    );
    let cycle = round_trip_dag(&p);
    bench("roundtrip_position_cycle", &p, &cycle, Color::Black, reps);

    let z076 = Board::from_sfen(Z076).unwrap();
    let z076_dag = build_dag(&z076, Color::Black, 9);
    bench("z076", &z076, &z076_dag, Color::Black, reps);
}
