//! Tests for the history-aware certificate checker
//! (`rust_tsume::proof_history`, REQ-002; approved 2026-12-04).
//!
//! The central fixture is the round-trip detour of the REQ-002
//! connection experiments (experiment 3): a synthetic position `P`
//! with a genuine 5-ply proof, and a spliced certificate that first
//! plays a 4-ply round trip back to `P` and then attaches the
//! genuine proof. The positional checker accepts the spliced
//! certificate and the covering bound inflates from 5 to 9. The
//! history checker rejects the detour at ply 4 under either fresh
//! query, since the first arrival at the root was recorded.

use rust_tsume::board::{Board, Move};
use rust_tsume::control::Control;
use rust_tsume::movegen::legal_moves;
use rust_tsume::piece::Color;
use rust_tsume::proof::{
    build_proof_dag_for_with_control, check_proof_dag_for, verify_proof_dag_covering, ProofDag,
    ProofDagNode, ProofId,
};
use rust_tsume::proof_history::{
    check_proof_dag_history_for, check_proof_dag_with_initial_history_for_controlled,
    HistoryContract, HistoryPositionKey, HistoryVerdict,
};
use std::collections::HashSet;

/// Synthetic experiment position (not a composed problem): forced
/// mate in 5 with a 4-ply round trip back to itself.
const P_SFEN: &str = "4S4/9/4k4/8R/4S3R/B3N3B/9/9/K2L5 b - 1";
const MATE1: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
const MATE1_W: &str = "1r7/9/9/9/9/9/p8/9/K8 w g 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

fn build_dag(board: &Board, attacker: Color, max_plies: usize) -> ProofDag {
    let mut ctl = Control::unlimited();
    build_proof_dag_for_with_control(board, attacker, max_plies, &mut ctl)
        .dag
        .expect("certificate must build")
}

fn covering_bound(board: &Board, dag: &ProofDag, attacker: Color) -> usize {
    verify_proof_dag_covering(board, dag, attacker, &mut Control::unlimited())
        .expect("covering check must not be interrupted")
        .expect("certificate must cover")
        .upper_bound
}

/// Append `src`'s nodes (except the shared MATED_ID 0) into `dst`,
/// returning the remapped root id. Mirrors the experiment harness.
fn merge_dag(dst: &mut ProofDag, src: &ProofDag) -> ProofId {
    assert!(matches!(src.nodes[0], ProofDagNode::Mated));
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

/// The genuine 5-ply proof DAG for P.
fn genuine_proof() -> (Board, ProofDag) {
    let b0 = Board::from_sfen(P_SFEN).unwrap();
    let dag = build_dag(&b0, Color::Black, 5);
    (b0, dag)
}

/// The round-trip certificate: 5e4d 5c5d 4d5e 5d5c returns to P,
/// where the genuine proof is attached. Returns the board, the DAG,
/// and the first Defend node id (for tampering tests).
fn round_trip_certificate() -> (Board, ProofDag, ProofId) {
    let (b0, gp) = genuine_proof();
    let m1 = Move::from_usi("5e4d").unwrap();
    let m2 = Move::from_usi("5c5d").unwrap();
    let m3 = Move::from_usi("4d5e").unwrap();
    let m4 = Move::from_usi("5d5c").unwrap();
    let b1 = b0.apply(m1);
    let replies1 = legal_moves(&b1);
    let b2 = b1.apply(m2);
    let b3 = b2.apply(m3);
    let replies3 = legal_moves(&b3);
    assert_eq!(
        b3.apply(m4).to_sfen(),
        b0.to_sfen(),
        "round trip restores P"
    );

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
    (b0, dag, d1)
}

#[test]
fn genuine_proof_accepted_under_both_contracts() {
    let (b0, dag) = genuine_proof();
    assert!(check_proof_dag_for(&b0, &dag, Color::Black));
    assert_eq!(covering_bound(&b0, &dag, Color::Black), 5);
    for contract in [HistoryContract::ContractA, HistoryContract::ContractB] {
        assert_eq!(
            check_proof_dag_history_for(&b0, &dag, Color::Black, contract),
            HistoryVerdict::Accepted { upper_bound: 5 },
            "genuine proof must be history-clean under {contract:?}"
        );
    }
}

#[test]
fn round_trip_rejected_under_contract_b() {
    let (b0, dag, _d1) = round_trip_certificate();
    // Control: the positional checker accepts the spliced
    // certificate and the covering bound inflates 5 -> 9. This is
    // the gap the history checker exists to close.
    assert!(check_proof_dag_for(&b0, &dag, Color::Black));
    assert_eq!(covering_bound(&b0, &dag, Color::Black), 9);
    // Under contract B the root is recorded from the start, so the
    // return to P at ply 4 is a first-repetition failure.
    let verdict = check_proof_dag_history_for(&b0, &dag, Color::Black, HistoryContract::ContractB);
    match verdict {
        HistoryVerdict::Revisit {
            contract,
            path,
            repeated_ply,
        } => {
            assert_eq!(contract, HistoryContract::ContractB);
            assert_eq!(repeated_ply, 4);
            let usi: Vec<String> = path.iter().map(|m| m.to_usi()).collect();
            assert_eq!(usi, ["5e4d", "5c5d", "4d5e", "5d5c"]);
        }
        other => panic!("expected Revisit under contract B, got {other:?}"),
    }
}

#[test]
fn contract_a_rejects_return_to_root_but_accepts_fresh_suffix() {
    let (b0, mut dag, d1) = round_trip_certificate();
    assert_eq!(covering_bound(&b0, &dag, Color::Black), 9);
    let path = ["5e4d", "5c5d", "4d5e", "5d5c"].map(|usi| Move::from_usi(usi).unwrap());
    assert_eq!(
        check_proof_dag_history_for(&b0, &dag, Color::Black, HistoryContract::ContractA),
        HistoryVerdict::Revisit {
            contract: HistoryContract::ContractA,
            path: path.to_vec(),
            repeated_ply: 4,
        }
    );
    let suffix = b0.apply(path[0]);
    dag.set_root(d1);
    assert_eq!(
        check_proof_dag_history_for(&suffix, &dag, Color::Black, HistoryContract::ContractA),
        HistoryVerdict::Accepted { upper_bound: 8 }
    );
}

#[test]
fn explicit_history_distinguishes_fresh_and_continuation_queries() {
    let (b0, mut dag, d1) = round_trip_certificate();
    let path = ["5e4d", "5c5d", "4d5e", "5d5c"].map(|usi| Move::from_usi(usi).unwrap());
    let board = b0.apply(path[0]);
    dag.set_root(d1);
    let check = |contract, prior: &HashSet<_>| {
        check_proof_dag_with_initial_history_for_controlled(
            &board,
            &dag,
            Color::Black,
            contract,
            prior,
            &mut Control::unlimited(),
        )
        .unwrap()
    };
    let unrelated = Board::from_sfen(MATE1).unwrap();
    let unrelated = HistoryPositionKey::from_board(&unrelated);
    assert_eq!(
        check(HistoryContract::ContractA, &HashSet::new()),
        HistoryVerdict::Accepted { upper_bound: 8 }
    );
    assert_eq!(
        check(
            HistoryContract::ContractB,
            &HashSet::from([unrelated, unrelated])
        ),
        HistoryVerdict::Accepted { upper_bound: 8 }
    );
    let initial = HistoryPositionKey::from_board(&b0);
    assert_eq!(
        check(
            HistoryContract::ContractB,
            &HashSet::from([initial, initial, unrelated])
        ),
        HistoryVerdict::Revisit {
            contract: HistoryContract::ContractB,
            path: path[1..].to_vec(),
            repeated_ply: 3,
        }
    );
}

#[test]
fn explicit_history_checks_mate_arrival_before_leaf_processing() {
    let board = Board::from_sfen(MATE1).unwrap();
    let dag = build_dag(&board, Color::Black, 1);
    let ProofDagNode::Attack { mv, .. } = dag.nodes[dag.root.0 as usize] else {
        panic!("expected one-ply proof");
    };
    let mut leaf = board.apply(mv);
    let key = HistoryPositionKey::from_board(&leaf);
    leaf.hash ^= 1;
    let prior = HashSet::from([HistoryPositionKey::from_board(&leaf)]);
    assert!(prior.contains(&key));
    let contract = HistoryContract::ContractB;
    assert_eq!(
        check_proof_dag_with_initial_history_for_controlled(
            &board,
            &dag,
            Color::Black,
            contract,
            &prior,
            &mut Control::unlimited(),
        ),
        Ok(HistoryVerdict::Revisit {
            contract,
            path: vec![mv],
            repeated_ply: 1
        })
    );
    assert_eq!(
        check_proof_dag_with_initial_history_for_controlled(
            &leaf,
            &ProofDag::new(),
            Color::Black,
            contract,
            &prior,
            &mut Control::unlimited(),
        ),
        Ok(HistoryVerdict::Revisit {
            contract,
            path: vec![],
            repeated_ply: 0
        })
    );
}

#[test]
fn small_mate_certificates_accepted_with_covering_bound() {
    for (sfen, plies) in [(MATE1, 1), (MATE1_W, 1), (Z076, 9)] {
        let b = Board::from_sfen(sfen).unwrap();
        let attacker = b.turn;
        let dag = build_dag(&b, attacker, plies);
        assert!(check_proof_dag_for(&b, &dag, attacker));
        let bound = covering_bound(&b, &dag, attacker);
        for contract in [HistoryContract::ContractA, HistoryContract::ContractB] {
            assert_eq!(
                check_proof_dag_history_for(&b, &dag, attacker, contract),
                HistoryVerdict::Accepted { upper_bound: bound },
                "{sfen} must be history-clean under {contract:?}"
            );
        }
    }
}

#[test]
fn tampered_certificates_are_positionally_invalid() {
    let (b0, dag, d1) = round_trip_certificate();
    // (a2) ID cycle: a Defend reply points back to the root id.
    let mut cyc = dag.clone();
    if let ProofDagNode::Defend { replies } = &mut cyc.nodes[d1.0 as usize] {
        replies[0].1 = cyc.root;
    }
    assert!(!check_proof_dag_for(&b0, &cyc, Color::Black));
    // (g) Wrong root board: the certificate checked against the
    // position after the first move (defender to move).
    let b1 = b0.apply(Move::from_usi("5e4d").unwrap());
    assert!(!check_proof_dag_for(&b1, &dag, Color::Black));
    for bad in [&cyc, &dag] {
        let board = if std::ptr::eq(bad, &cyc) { &b0 } else { &b1 };
        for contract in [HistoryContract::ContractA, HistoryContract::ContractB] {
            assert_eq!(
                check_proof_dag_history_for(board, bad, Color::Black, contract),
                HistoryVerdict::PositionallyInvalid,
                "tampered certificate must not yield a history verdict under {contract:?}"
            );
        }
    }
}

/// Independent naive evaluator used only by the differential test
/// below. It re-implements both layers from the definitions —
/// positional validity (checking moves, exact defence coverage,
/// true mate leaves) and the history rule — with plain recursion
/// and string position keys, sharing no code with the production
/// checker (in particular, none of its memoisation logic).
mod naive {
    use super::*;
    use std::collections::BTreeSet;

    #[derive(Debug, PartialEq, Eq)]
    pub enum Naive {
        Accept(usize),
        PositionalInvalid,
        Revisit,
    }

    fn pos_key(b: &Board) -> String {
        // SFEN without the move-number field: position identity is
        // squares + hands + side to move.
        let s = b.to_sfen();
        s.rsplit_once(' ')
            .map(|(head, _)| head.to_string())
            .unwrap_or(s)
    }

    pub fn eval(
        board: &Board,
        dag: &ProofDag,
        attacker: Color,
        contract: HistoryContract,
    ) -> Naive {
        let mut recorded = BTreeSet::from([pos_key(board)]);
        let mut on_path = BTreeSet::new();
        rec(
            board,
            dag.root,
            dag,
            attacker,
            contract,
            &mut recorded,
            &mut on_path,
        )
    }

    fn rec(
        board: &Board,
        id: ProofId,
        dag: &ProofDag,
        attacker: Color,
        contract: HistoryContract,
        recorded: &mut BTreeSet<String>,
        on_path: &mut BTreeSet<u32>,
    ) -> Naive {
        use rust_tsume::movegen::{checking_moves, in_check, legal_moves};
        let idx = id.0 as usize;
        if idx >= dag.nodes.len() || !on_path.insert(id.0) {
            return Naive::PositionalInvalid;
        }
        let out = match &dag.nodes[idx] {
            ProofDagNode::Mated => {
                if board.turn == attacker.opp()
                    && in_check(board, board.turn)
                    && legal_moves(board).is_empty()
                {
                    Naive::Accept(0)
                } else {
                    Naive::PositionalInvalid
                }
            }
            ProofDagNode::Attack { mv, child } => {
                if board.turn != attacker || !checking_moves(board).contains(mv) {
                    Naive::PositionalInvalid
                } else {
                    arrive(
                        board, *mv, *child, dag, attacker, contract, recorded, on_path, true,
                    )
                }
            }
            ProofDagNode::Defend { replies } => {
                if board.turn != attacker.opp() {
                    Naive::PositionalInvalid
                } else {
                    let legal = legal_moves(board);
                    let mut names: Vec<String> = replies.iter().map(|(m, _)| m.to_usi()).collect();
                    names.sort();
                    let mut legal_names: Vec<String> = legal.iter().map(|m| m.to_usi()).collect();
                    legal_names.sort();
                    if legal.is_empty() || names != legal_names {
                        Naive::PositionalInvalid
                    } else {
                        let mut best = 0;
                        let mut verdict = Naive::Accept(0);
                        for (mv, sub) in replies {
                            match arrive(
                                board, *mv, *sub, dag, attacker, contract, recorded, on_path, false,
                            ) {
                                Naive::Accept(b) => best = best.max(b),
                                other => {
                                    verdict = other;
                                    break;
                                }
                            }
                        }
                        if verdict == Naive::Accept(0) {
                            Naive::Accept(best)
                        } else {
                            verdict
                        }
                    }
                }
            }
        };
        on_path.remove(&id.0);
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn arrive(
        board: &Board,
        mv: Move,
        child: ProofId,
        dag: &ProofDag,
        attacker: Color,
        contract: HistoryContract,
        recorded: &mut BTreeSet<String>,
        on_path: &mut BTreeSet<u32>,
        _from_attack: bool,
    ) -> Naive {
        let next = board.apply(mv);
        let key = pos_key(&next);
        if recorded.contains(&key) {
            return Naive::Revisit;
        }
        recorded.insert(key.clone());
        let out = rec(&next, child, dag, attacker, contract, recorded, on_path);
        recorded.remove(&key);
        match out {
            Naive::Accept(b) => Naive::Accept(b + 1),
            other => other,
        }
    }
}

/// Try to splice a 4-ply round trip on top of `genuine` at its
/// root: find checking moves m1, m3 and replies m2, m4 that return
/// exactly to the root position, and attach builder subproofs for
/// every non-cycle reply (the same construction as the P fixture,
/// driven by search so it applies to any root with a round trip).
/// The spliced certificate is positionally valid by construction;
/// under contract B it must be rejected (the root is pre-recorded).
fn try_splice_round_trip(board: &Board, genuine: &ProofDag, attacker: Color) -> Option<ProofDag> {
    use rust_tsume::movegen::checking_moves;
    fn pos_key(b: &Board) -> String {
        let s = b.to_sfen();
        s.rsplit_once(' ').map(|(h, _)| h.to_string()).unwrap_or(s)
    }
    #[allow(clippy::too_many_arguments)]
    fn defend_node(
        dag: &mut ProofDag,
        board_after_check: &Board,
        replies: &[Move],
        cycle_reply: Move,
        cycle_child: ProofId,
        attacker: Color,
        budget: usize,
        cache: &mut std::collections::HashMap<String, Option<ProofDag>>,
    ) -> Option<ProofId> {
        let mut out: Vec<(Move, ProofId)> = Vec::new();
        for r in replies {
            if *r == cycle_reply {
                out.push((*r, cycle_child));
            } else {
                let sub_board = board_after_check.apply(*r);
                let key = pos_key(&sub_board);
                let sub = match cache.get(&key) {
                    Some(hit) => hit.clone()?,
                    None => {
                        let mut ctl = Control::unlimited();
                        let built = build_proof_dag_for_with_control(
                            &sub_board, attacker, budget, &mut ctl,
                        )
                        .dag;
                        cache.insert(key, built.clone());
                        built?
                    }
                };
                let root = merge_dag(dag, &sub);
                out.push((*r, root));
            }
        }
        Some(dag.add_defend(out))
    }

    let root_key = pos_key(board);
    let budget = 9;
    let mut cache: std::collections::HashMap<String, Option<ProofDag>> =
        std::collections::HashMap::new();
    for m1 in checking_moves(board) {
        let b1 = board.apply(m1);
        for m2 in legal_moves(&b1) {
            let b2 = b1.apply(m2);
            if b2.turn != attacker {
                continue;
            }
            for m3 in checking_moves(&b2) {
                let b3 = b2.apply(m3);
                for m4 in legal_moves(&b3) {
                    if pos_key(&b3.apply(m4)) != root_key {
                        continue;
                    }
                    let mut dag = ProofDag::new();
                    let gp_root = merge_dag(&mut dag, genuine);
                    let Some(d2) = defend_node(
                        &mut dag,
                        &b3,
                        &legal_moves(&b3),
                        m4,
                        gp_root,
                        attacker,
                        budget,
                        &mut cache,
                    ) else {
                        continue;
                    };
                    let a2 = dag.add_attack(m3, d2);
                    let Some(d1) = defend_node(
                        &mut dag,
                        &b1,
                        &legal_moves(&b1),
                        m2,
                        a2,
                        attacker,
                        budget,
                        &mut cache,
                    ) else {
                        continue;
                    };
                    let a1 = dag.add_attack(m1, d1);
                    dag.set_root(a1);
                    return Some(dag);
                }
            }
        }
    }
    None
}

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Random playouts from the fixture positions yield small positions
/// near a mating net; for every proof DAG the builder completes,
/// the production history checker must agree with the naive
/// evaluator — on the genuine certificates, and on randomly
/// rewired mutations of them (which create revisits below the root
/// and positional defects the naive evaluator classifies
/// independently).
#[test]
fn differential_against_naive_evaluator_on_random_small_positions() {
    let mut checked = 0usize;
    let mut splices = 0usize;
    let mut splice_b_rejects = 0usize;
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    for (root_sfen, playout_max, build_plies) in [(P_SFEN, 8usize, 5usize), (Z076, 6, 7)] {
        let root = Board::from_sfen(root_sfen).unwrap();
        for seed in 0..40u64 {
            rng ^= seed.wrapping_mul(0xD1B5_4A32_D192_ED03);
            let mut b = root.clone();
            let steps = (splitmix(&mut rng) as usize) % (playout_max + 1);
            for _ in 0..steps {
                let legal = legal_moves(&b);
                if legal.is_empty() {
                    break;
                }
                let mv = legal[(splitmix(&mut rng) as usize) % legal.len()];
                b = b.apply(mv);
            }
            let attacker = b.turn;
            let mut ctl = Control::unlimited();
            let Some(dag) =
                build_proof_dag_for_with_control(&b, attacker, build_plies, &mut ctl).dag
            else {
                continue;
            };
            let mut variants = vec![dag.clone()];
            if let Some(spliced) = try_splice_round_trip(&b, &dag, attacker) {
                splices += 1;
                if matches!(
                    check_proof_dag_history_for(&b, &spliced, attacker, HistoryContract::ContractB),
                    HistoryVerdict::Revisit { .. }
                ) {
                    splice_b_rejects += 1;
                }
                variants.push(spliced);
            }
            // Random single-edge rewirings: adversarial mutations.
            for _ in 0..24 {
                let mut m = dag.clone();
                let defend_ids: Vec<usize> = m
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| matches!(n, ProofDagNode::Defend { replies } if !replies.is_empty()))
                    .map(|(i, _)| i)
                    .collect();
                if defend_ids.is_empty() || m.nodes.len() < 2 {
                    break;
                }
                let di = defend_ids[(splitmix(&mut rng) as usize) % defend_ids.len()];
                let new_child = ProofId((splitmix(&mut rng) as usize % m.nodes.len()) as u32);
                if let ProofDagNode::Defend { replies } = &mut m.nodes[di] {
                    let ri = (splitmix(&mut rng) as usize) % replies.len();
                    replies[ri].1 = new_child;
                }
                variants.push(m);
            }
            for variant in &variants {
                for contract in [HistoryContract::ContractA, HistoryContract::ContractB] {
                    let prod = check_proof_dag_history_for(&b, variant, attacker, contract);
                    let naive = naive::eval(&b, variant, attacker, contract);
                    match (&prod, &naive) {
                        (
                            HistoryVerdict::Accepted { upper_bound },
                            naive::Naive::Accept(nb),
                        ) => assert_eq!(
                            upper_bound, nb,
                            "bound mismatch ({root_sfen}, {contract:?})"
                        ),
                        (HistoryVerdict::PositionallyInvalid, naive::Naive::PositionalInvalid) => {}
                        (HistoryVerdict::Revisit { .. }, naive::Naive::Revisit) => {}
                        _ => panic!(
                            "verdict mismatch ({root_sfen}, {contract:?}): production={prod:?} naive={naive:?}"
                        ),
                    }
                    checked += 1;
                }
            }
        }
    }
    assert!(
        splices >= 1 && splice_b_rejects >= 1,
        "the round-trip splice must be exercised and rejected under B (splices={splices}, rejects={splice_b_rejects})"
    );
    assert!(
        checked >= 20,
        "differential test must exercise a non-trivial number of certificates, got {checked}"
    );
}

#[test]
fn contract_b_acceptance_implies_contract_a_on_fixtures() {
    let (b0, genuine) = genuine_proof();
    let (_, cycle, _) = round_trip_certificate();
    let z076 = Board::from_sfen(Z076).unwrap();
    let z076_dag = build_dag(&z076, Color::Black, 9);
    let cases: [(&Board, &ProofDag, Color); 3] = [
        (&b0, &genuine, Color::Black),
        (&b0, &cycle, Color::Black),
        (&z076, &z076_dag, Color::Black),
    ];
    for (board, dag, attacker) in cases {
        let a = check_proof_dag_history_for(board, dag, attacker, HistoryContract::ContractA);
        let b = check_proof_dag_history_for(board, dag, attacker, HistoryContract::ContractB);
        if let HistoryVerdict::Accepted { upper_bound } = b {
            assert_eq!(
                a,
                HistoryVerdict::Accepted { upper_bound },
                "B-acceptance must imply A-acceptance with the same bound"
            );
        }
        if matches!(a, HistoryVerdict::Revisit { .. }) {
            assert!(
                matches!(b, HistoryVerdict::Revisit { .. }),
                "A-rejection must imply B-rejection"
            );
        }
    }
}
