//! Regression tests for the ExactKey containment fix (Codex Rust
//! audit follow-up under REQ-002; recorded on Issue #55).
//!
//! The exact-position keys used by the contract-B oracle
//! ([`oracle_solve_as_root_visited`]), the nominal oracle
//! ([`NominalOracle::value_at`] / [`NominalOracle::strict_at`]), and
//! the certificate checkers must be pure functions of the position
//! (squares, hands, side to move). `Board`'s stored Zobrist hash
//! fields are publicly writable, so a caller can present a board
//! whose stored hash disagrees with its own position — the audit
//! flipped a single bit of the stored hash and changed a contract-B
//! verdict from `NoMate` to `Mate(0)`, because the keys copied the
//! stored hash and the tampered `visited_root` key then never
//! matched the enumerated root position.
//!
//! These tests pin the containment property: tampering with the
//! stored hash fields of *any* input board (evaluated board,
//! pre-visited root, query board, certificate root) must not change
//! any verdict or lookup result. The witness positions and expected
//! verdicts are the established contract A/B cases from
//! `tests/contract_b_tests.rs`, unchanged.

use rust_tsume::board::{Board, Move};
use rust_tsume::nominal_oracle::{NominalOracle, NominalPolicy};
use rust_tsume::oracle::{oracle_solve_as, oracle_solve_as_root_visited, OracleVerdict};
use rust_tsume::piece::Color;
use rust_tsume::proof::{check_proof_dag_for, ProofDag, ProofDagNode, ProofId};
use rust_tsume::proof_history::{check_proof_dag_history_for, HistoryContract, HistoryVerdict};

const CAP: usize = 100_000;

/// Legal 9-piece position where contracts A and B diverge
/// (Issue #124 witness, also used in `tests/contract_b_tests.rs`):
/// `1h1g` mates in 1 ply under both contracts; after `2g1g` the only
/// mating line returns to the exact root state, so the child is
/// `Mate(4)` under contract A and `NoMate` under contract B.
const CONTRACT_AB_DIVERGENT_SFEN: &str = "9/9/9/9/6ppp/6l1k/6lR1/7KP/9 b - 1";

/// The same position as `board`, with every stored Zobrist hash
/// field flipped by one bit. The position itself (squares, hands,
/// side to move) is untouched — only the derived, publicly writable
/// stored hashes disagree with it.
fn tampered(board: &Board) -> Board {
    let mut b = board.clone();
    b.hash ^= 1;
    b.board_hash ^= 1;
    b.board_hash2 ^= 1;
    b
}

fn mv(s: &str) -> Move {
    Move::from_usi(s).unwrap()
}

#[test]
fn contract_b_mated_board_equal_to_tampered_visited_root_is_nomate() {
    // The audit's exact flip. The child after `1h1g` is a mated
    // defender-to-move position: `Mate(0)` under contract A. Asked
    // under contract B with itself as the pre-visited root, it is
    // the absorbing state itself, hence `NoMate` — and that must
    // still hold when the pre-visited root board carries a tampered
    // stored hash. Before the containment fix this returned
    // `Mate(0)`: the tampered key never matched, the node was
    // expanded, and the mate leaf was reached.
    let root = Board::from_sfen(CONTRACT_AB_DIVERGENT_SFEN).unwrap();
    let mated = root.apply(mv("1h1g"));
    assert_eq!(
        oracle_solve_as(&mated, Color::Black, CAP).0,
        OracleVerdict::Mate(0)
    );
    assert_eq!(
        oracle_solve_as_root_visited(&mated, Color::Black, &mated, CAP).0,
        OracleVerdict::NoMate
    );
    assert_eq!(
        oracle_solve_as_root_visited(&mated, Color::Black, &tampered(&mated), CAP).0,
        OracleVerdict::NoMate,
        "tampered stored hash on the pre-visited root must not change the verdict"
    );
}

#[test]
fn contract_b_divergent_witness_ignores_visited_root_hash_tamper() {
    // After `2g1g`, the only mating line returns to the exact root
    // state at ply 4. Under contract B that return is a
    // first-repetition failure, so the child is `NoMate`. A tampered
    // stored hash on the pre-visited root board must not resurrect
    // the mate (before the fix this returned `Mate(4)`).
    let root = Board::from_sfen(CONTRACT_AB_DIVERGENT_SFEN).unwrap();
    let child = root.apply(mv("2g1g"));
    assert_eq!(
        oracle_solve_as(&child, Color::Black, CAP).0,
        OracleVerdict::Mate(4)
    );
    assert_eq!(
        oracle_solve_as_root_visited(&child, Color::Black, &root, CAP).0,
        OracleVerdict::NoMate
    );
    assert_eq!(
        oracle_solve_as_root_visited(&child, Color::Black, &tampered(&root), CAP).0,
        OracleVerdict::NoMate,
        "tampered stored hash on the pre-visited root must not change the verdict"
    );
    // The evaluated board's own stored hash is likewise not trusted.
    assert_eq!(
        oracle_solve_as_root_visited(&tampered(&child), Color::Black, &root, CAP).0,
        OracleVerdict::NoMate
    );
    assert_eq!(
        oracle_solve_as(&tampered(&child), Color::Black, CAP).0,
        OracleVerdict::Mate(4)
    );
}

#[test]
fn nominal_oracle_lookup_ignores_query_board_hash_tamper() {
    // `value_at` / `strict_at` look an externally supplied board up
    // in the enumerated graph's exact-key index. A tampered stored
    // hash on the query board must not make the lookup miss (before
    // the fix it returned `None` for the root itself).
    const MATE1_BLACK: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
    let board = Board::from_sfen(MATE1_BLACK).unwrap();
    for policy in NominalPolicy::all() {
        let oracle = NominalOracle::build(&board, 20_000, policy);
        let root_value = oracle.value_at(&board);
        assert!(root_value.is_some(), "root must be enumerated");
        assert_eq!(oracle.value_at(&tampered(&board)), root_value);
        assert_eq!(
            oracle.strict_at(&tampered(&board)),
            oracle.strict_at(&board)
        );
        // Same for an enumerated defender node taken from the graph.
        let node = oracle.defender_nodes().next().map(|(n, _)| n.clone());
        if let Some(node) = node {
            assert_eq!(oracle.value_at(&tampered(&node)), oracle.value_at(&node));
            assert_eq!(oracle.strict_at(&tampered(&node)), oracle.strict_at(&node));
        }
    }
}

#[test]
fn history_checker_ignores_root_hash_tamper() {
    // The detour certificate of `tests/contract_b_tests.rs`: the
    // 5-ply line `2g1g 1f2f 1g2g 2f1f 1h1g` returns to the exact root
    // at ply 4, so it is accepted under contract A and rejected as a
    // revisit under contract B. Both outcomes, and the positional
    // pre-check, must be identical for a root board whose stored
    // hashes were tampered with.
    let root = Board::from_sfen(CONTRACT_AB_DIVERGENT_SFEN).unwrap();
    let dag_detour = ProofDag {
        nodes: vec![
            ProofDagNode::Mated,
            ProofDagNode::Attack {
                mv: mv("1h1g"),
                child: ProofId(0),
            },
            ProofDagNode::Defend {
                replies: vec![(mv("2f1f"), ProofId(1))],
            },
            ProofDagNode::Attack {
                mv: mv("1g2g"),
                child: ProofId(2),
            },
            ProofDagNode::Defend {
                replies: vec![(mv("1f2f"), ProofId(3))],
            },
            ProofDagNode::Attack {
                mv: mv("2g1g"),
                child: ProofId(4),
            },
        ],
        root: ProofId(5),
    };
    let tampered_root = tampered(&root);
    assert!(check_proof_dag_for(
        &tampered_root,
        &dag_detour,
        Color::Black
    ));
    assert_eq!(
        check_proof_dag_history_for(
            &tampered_root,
            &dag_detour,
            Color::Black,
            HistoryContract::ContractA
        ),
        HistoryVerdict::Accepted { upper_bound: 5 }
    );
    assert_eq!(
        check_proof_dag_history_for(
            &tampered_root,
            &dag_detour,
            Color::Black,
            HistoryContract::ContractB
        ),
        HistoryVerdict::Revisit {
            contract: HistoryContract::ContractB,
            path: vec![mv("2g1g"), mv("1f2f"), mv("1g2g"), mv("2f1f")],
            repeated_ply: 4,
        }
    );
}
