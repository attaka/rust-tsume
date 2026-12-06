//! History-aware certificate verification for [`ProofDag`] (REQ-002;
//! implementation approved by the research director on 2026-12-04).
//!
//! The existing DAG checker ([`check_proof_dag_for`]) certifies a
//! *positional* claim: in the position game (SEMANTICS.md section 3),
//! the attacker forces mate within the DAG's longest path. It never
//! looks at the path by which a position was reached, so a
//! certificate whose lines return to a position already visited on
//! the same line is accepted, and the certified upper bound grows by
//! the length of the detour. This was confirmed experimentally: a
//! 4-ply round trip spliced on top of a genuine 5-ply proof is
//! accepted by the positional checker and the covering verifier
//! reports upper bound 9 instead of 5 (REQ-002 connection
//! experiments, experiment 3).
//!
//! This module is an independent, additional checker for the
//! *history* claim. Under the first-repetition-failure semantics, a
//! line that reaches a position already recorded on that line is a
//! failure for the attacker, so a certificate containing such a line
//! does not prove mate under the history semantics. The existing
//! checker is unchanged and remains the verifier of the positional
//! claim; this checker is not wired into the default solve path.
//!
//! # Contracts
//!
//! Each query checks its root against the prior history, then records it
//! before following any proof edge. The position-only Contract A starts
//! with empty prior history. The Contract B convenience wrapper checks a
//! fresh history game from this root, also with no earlier positions.
//!
//! Position identity is exact board data (squares, hands, side to
//! move) via [`ExactBoardKey`] — never a hash-only comparison, in
//! line with the certificate invariants of `AGENTS.md`.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::movegen::checking_moves;
use crate::piece::Color;
use crate::proof::{
    check_proof_dag_for_controlled, defend_legal_moves, is_defend_mated, ExactBoardKey, ProofDag,
    ProofDagNode, ProofId,
};
use std::collections::{HashMap, HashSet};

/// The complete position used by the history rule, independent of the
/// board's stored hash. Equality includes squares, both hands and side to move.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct HistoryPositionKey(ExactBoardKey);

impl HistoryPositionKey {
    pub fn from_board(board: &Board) -> Self {
        Self(ExactBoardKey::canonical_from_board(board))
    }
}

/// Which history contract a [`ProofDag`] certificate is checked
/// against. Both convenience wrappers start at a fresh root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryContract {
    /// Position-only query. Record the root at its initial arrival.
    ContractA,
    /// History game starting at this root with no earlier positions.
    ContractB,
}

/// Outcome of a history-aware certificate check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryVerdict {
    /// The certificate is positionally valid and every root-to-leaf
    /// path is free of recorded-position revisits under the
    /// contract, so it also proves mate under the history
    /// semantics. `upper_bound` is the longest root-to-leaf path in
    /// plies — the forced-mate upper bound under the history
    /// semantics (equal to the positional covering bound whenever
    /// this verdict is returned).
    Accepted { upper_bound: usize },
    /// The certificate is not a valid positional proof in the first
    /// place ([`check_proof_dag_for_controlled`] rejects it), so no
    /// history claim is made about it.
    PositionallyInvalid,
    /// Some root-to-leaf path reaches a position already recorded
    /// on that path. Under the history semantics the defender can
    /// force that line and the attacker fails by first repetition,
    /// so the certificate does not prove mate under `contract`.
    Revisit {
        contract: HistoryContract,
        /// Moves from the root to the repeated position, inclusive.
        /// Replaying them from the root board reaches the repeated
        /// position at `repeated_ply`.
        path: Vec<Move>,
        /// Ply at which the repeated position is reached again
        /// (always `path.len()`).
        repeated_ply: usize,
    },
}

/// Internal flow of the path-sensitive traversal.
enum Flow {
    /// Subtree certified; the value is the longest path in plies
    /// from this node down to a `Mated` leaf.
    Ok(usize),
    /// A revisit was found below this node; the moves from this
    /// node to the repeated position, inclusive.
    Revisit(Vec<Move>),
    /// Structural defect (out-of-bounds id or an id cycle on the
    /// current path). Unreachable for certificates that passed the
    /// positional pre-check; mapped to
    /// [`HistoryVerdict::PositionallyInvalid`] defensively.
    Structural,
}

/// One successful subtree result: the recorded set at entry and
/// the longest path in plies below the entry node.
type MemoEntry = (HashSet<HistoryPositionKey>, usize);

struct HistoryChecker<'a> {
    dag: &'a ProofDag,
    validate_for: Option<Color>,
    /// Successful subtree results. For each `(node, board)` a list
    /// of `(recorded set at entry, longest path)` pairs. A stored
    /// entry whose recorded set is a superset of the current one
    /// settles the current query: the subtree was already certified
    /// against every recorded position in the stored set, hence
    /// against the smaller current set as well. (Success is monotone
    /// in the recorded set; failure needs no memo because the first
    /// revisit aborts the whole check.)
    ok_memo: HashMap<(ProofId, HistoryPositionKey), Vec<MemoEntry>>,
}

impl<'a> HistoryChecker<'a> {
    /// Path-sensitive DFS. On entry, `board` is the position of
    /// node `id` and `recorded` holds the positions recorded along
    /// the current path including `board` itself.
    fn dfs(
        &mut self,
        board: &Board,
        id: ProofId,
        recorded: &mut HashSet<HistoryPositionKey>,
        on_path: &mut HashSet<ProofId>,
        ctl: &mut Control,
    ) -> Result<Flow, StopReason> {
        ctl.step()?;
        let idx = id.0 as usize;
        if idx >= self.dag.nodes.len() || !on_path.insert(id) {
            return Ok(Flow::Structural);
        }
        let memo_key = (id, HistoryPositionKey::from_board(board));
        if let Some(entries) = self.ok_memo.get(&memo_key) {
            for (stored_set, bound) in entries {
                if recorded.iter().all(|k| stored_set.contains(k)) {
                    let bound = *bound;
                    on_path.remove(&id);
                    return Ok(Flow::Ok(bound));
                }
            }
        }
        let node = &self.dag.nodes[idx];
        if let Some(attacker) = self.validate_for {
            if !valid_position_node(board, node, attacker) {
                on_path.remove(&id);
                return Ok(Flow::Structural);
            }
        }
        let flow = match node {
            ProofDagNode::Mated => Flow::Ok(0),
            ProofDagNode::Attack { mv, child } => {
                self.arrive(board, *mv, *child, recorded, on_path, ctl)?
            }
            ProofDagNode::Defend { replies } => {
                let mut flow = Flow::Ok(0);
                for (mv, sub) in replies {
                    match self.arrive(board, *mv, *sub, recorded, on_path, ctl)? {
                        Flow::Ok(b) => {
                            if let Flow::Ok(cur) = flow {
                                flow = Flow::Ok(cur.max(b));
                            }
                        }
                        other => {
                            flow = other;
                            break;
                        }
                    }
                }
                flow
            }
        };
        on_path.remove(&id);
        if let Flow::Ok(bound) = flow {
            let entries = self.ok_memo.entry(memo_key).or_default();
            // Drop stored entries dominated by the new one (their
            // recorded set is a subset, so the new entry settles a
            // superset of queries).
            entries.retain(|(stored_set, _)| !stored_set.iter().all(|k| recorded.contains(k)));
            entries.push((recorded.clone(), bound));
        }
        Ok(flow)
    }

    /// Move from `board` along `mv` into child node `child`,
    /// applying the history rule to the arrival position: reaching a
    /// position already recorded on the current path is a
    /// first-repetition failure.
    fn arrive(
        &mut self,
        board: &Board,
        mv: Move,
        child: ProofId,
        recorded: &mut HashSet<HistoryPositionKey>,
        on_path: &mut HashSet<ProofId>,
        ctl: &mut Control,
    ) -> Result<Flow, StopReason> {
        let next = board.apply(mv);
        let key = HistoryPositionKey::from_board(&next);
        if recorded.contains(&key) {
            return Ok(Flow::Revisit(vec![mv]));
        }
        recorded.insert(key);
        let flow = self.dfs(&next, child, recorded, on_path, ctl)?;
        recorded.remove(&key);
        Ok(match flow {
            Flow::Ok(b) => Flow::Ok(b + 1),
            Flow::Revisit(mut path) => {
                path.insert(0, mv);
                Flow::Revisit(path)
            }
            Flow::Structural => Flow::Structural,
        })
    }
}

fn valid_position_node(board: &Board, node: &ProofDagNode, attacker: Color) -> bool {
    match node {
        ProofDagNode::Mated => is_defend_mated(board, attacker),
        ProofDagNode::Attack { mv, .. } => {
            board.turn == attacker && checking_moves(board).contains(mv)
        }
        ProofDagNode::Defend { replies } => {
            if board.turn != attacker.opp() {
                return false;
            }
            let legal = defend_legal_moves(board);
            if legal.is_empty() || replies.len() != legal.len() {
                return false;
            }
            let mut seen = HashSet::with_capacity(replies.len());
            replies
                .iter()
                .all(|(mv, _)| legal.contains(mv) && seen.insert(*mv))
        }
    }
}

/// History-aware certificate verification for [`ProofDag`] under an
/// explicit [`Control`] context.
///
/// The certificate must first pass the positional checker
/// ([`check_proof_dag_for_controlled`]); a certificate rejected
/// there yields [`HistoryVerdict::PositionallyInvalid`]. Only then
/// is the history condition checked, path by path, under
/// `contract`. Returns `Err(reason)` if budget / deadline /
/// cancellation interrupted the check before completion.
pub fn check_proof_dag_history_for_controlled(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    contract: HistoryContract,
    ctl: &mut Control,
) -> Result<HistoryVerdict, StopReason> {
    check_from_history(board, dag, attacker, contract, HashSet::new(), true, ctl)
}

fn check_from_history(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    contract: HistoryContract,
    mut recorded: HashSet<HistoryPositionKey>,
    positional_precheck: bool,
    ctl: &mut Control,
) -> Result<HistoryVerdict, StopReason> {
    if !recorded.insert(HistoryPositionKey::from_board(board)) {
        return Ok(HistoryVerdict::Revisit {
            contract,
            path: Vec::new(),
            repeated_ply: 0,
        });
    }
    if positional_precheck && !check_proof_dag_for_controlled(board, dag, attacker, ctl)? {
        return Ok(HistoryVerdict::PositionallyInvalid);
    }
    let mut checker = HistoryChecker {
        dag,
        validate_for: (!positional_precheck).then_some(attacker),
        ok_memo: HashMap::new(),
    };
    let mut on_path = HashSet::new();
    match checker.dfs(board, dag.root, &mut recorded, &mut on_path, ctl)? {
        Flow::Ok(upper_bound) => Ok(HistoryVerdict::Accepted { upper_bound }),
        Flow::Revisit(path) => Ok(HistoryVerdict::Revisit {
            contract,
            repeated_ply: path.len(),
            path,
        }),
        Flow::Structural => Ok(HistoryVerdict::PositionallyInvalid),
    }
}

/// Checks a certificate from an explicitly supplied set of positions visited
/// before arrival at the root. Each arrival checks the complete position key
/// before inspecting the certificate node, including a mated leaf.
/// An empty set gives the position-only Contract A query. For Contract B pass
/// the actual prior history. The contract argument labels revisit diagnostics.
/// Interruption returns [`StopReason`].
pub fn check_proof_dag_with_initial_history_for_controlled(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    contract: HistoryContract,
    prior: &HashSet<HistoryPositionKey>,
    ctl: &mut Control,
) -> Result<HistoryVerdict, StopReason> {
    check_from_history(board, dag, attacker, contract, prior.clone(), false, ctl)
}

/// History-aware certificate verification for [`ProofDag`] with an
/// unlimited control context. See
/// [`check_proof_dag_history_for_controlled`].
pub fn check_proof_dag_history_for(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    contract: HistoryContract,
) -> HistoryVerdict {
    let mut ctl = Control::unlimited();
    check_proof_dag_history_for_controlled(board, dag, attacker, contract, &mut ctl)
        .unwrap_or(HistoryVerdict::PositionallyInvalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_admission_precedes_mate_leaf() {
        let board = Board::from_sfen("8k/7GR/8P/9/9/9/9/9/K8 w - 1").unwrap();
        let dag = ProofDag::new();
        let contract = HistoryContract::ContractA;
        assert_eq!(
            check_proof_dag_history_for(&board, &dag, Color::Black, contract),
            HistoryVerdict::Accepted { upper_bound: 0 },
        );
        let recorded = HashSet::from([HistoryPositionKey::from_board(&board)]);
        assert_eq!(
            check_from_history(
                &board,
                &dag,
                Color::Black,
                contract,
                recorded,
                true,
                &mut Control::unlimited(),
            ),
            Ok(HistoryVerdict::Revisit {
                contract,
                path: Vec::new(),
                repeated_ply: 0,
            }),
        );
    }
}
