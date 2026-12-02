//! Proof-derived explanations (MISSION goal 5).
//!
//! Given a covering [`ProofDag`], expand it into a human-readable tree while
//! re-validating every step against the board: the attacker move must be a
//! legal checking move, every legal defence must be present exactly once, and
//! every leaf must be checkmate. The explanation is therefore not a separate
//! claim: if the certificate is incomplete or forged, expansion fails.

use crate::board::{Board, Move};
use crate::movegen::{checking_moves, is_mated, legal_moves};
use crate::piece::Color;
use crate::proof::{ProofDag, ProofDagNode, ProofId};
use std::collections::HashSet;
use std::fmt::Write;

/// One node of a validated explanation tree.
#[derive(Debug, Clone, PartialEq)]
pub enum ExplanationNode {
    /// Defender to move, checkmated.
    Mated { ply: usize },
    /// Attacker move; `child` explains the resulting defender position.
    Attack {
        ply: usize,
        mv: Move,
        child: Box<ExplanationNode>,
    },
    /// Defender position: every legal defence and its explanation, in move
    /// generator order.
    Defend {
        ply: usize,
        replies: Vec<(Move, Box<ExplanationNode>)>,
    },
}

impl ExplanationNode {
    pub fn ply(&self) -> usize {
        match self {
            ExplanationNode::Mated { ply }
            | ExplanationNode::Attack { ply, .. }
            | ExplanationNode::Defend { ply, .. } => *ply,
        }
    }
}

/// A fully validated explanation of a covering mate proof.
#[derive(Debug, Clone, PartialEq)]
pub struct Explanation {
    pub attacker: Color,
    pub root: ExplanationNode,
    /// Number of expanded explanation nodes.
    pub nodes: usize,
}

/// Expand and validate `dag` for `board`. `attacker` must be the side to move.
pub fn explain_proof(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
) -> Result<Explanation, String> {
    explain_proof_with_limit(board, dag, attacker, 500_000)
}

/// [`explain_proof`] with an explicit expansion node limit (shared DAG nodes
/// can otherwise duplicate a large proof tree).
pub fn explain_proof_with_limit(
    board: &Board,
    dag: &ProofDag,
    attacker: Color,
    limit: usize,
) -> Result<Explanation, String> {
    if board.turn != attacker {
        return Err(format!(
            "root must have the attacker to move: attacker={attacker:?}, turn={:?}",
            board.turn
        ));
    }
    let mut path = HashSet::new();
    let mut nodes = 0usize;
    let root = walk(
        board, dag, dag.root, 0, attacker, &mut path, &mut nodes, limit,
    )?;
    Ok(Explanation {
        attacker,
        root,
        nodes,
    })
}

#[allow(clippy::too_many_arguments)]
fn walk(
    board: &Board,
    dag: &ProofDag,
    id: ProofId,
    ply: usize,
    attacker: Color,
    path: &mut HashSet<ProofId>,
    nodes: &mut usize,
    limit: usize,
) -> Result<ExplanationNode, String> {
    if *nodes >= limit {
        return Err(format!("explanation node limit {limit} reached"));
    }
    *nodes += 1;
    if !path.insert(id) {
        return Err(format!("proof DAG cycle at {id:?}"));
    }
    let Some(node) = dag.nodes.get(id.0 as usize) else {
        return Err(format!("proof DAG misses node {id:?}"));
    };

    let out = match node {
        ProofDagNode::Mated => {
            if board.turn != attacker.opp() {
                return Err(format!(
                    "Mated node at ply {ply} but {:?} is to move",
                    board.turn
                ));
            }
            if !is_mated(board) {
                return Err(format!("Mated node at ply {ply} is not checkmate"));
            }
            ExplanationNode::Mated { ply }
        }
        ProofDagNode::Attack { mv, child } => {
            if board.turn != attacker {
                return Err(format!(
                    "Attack node at ply {ply} but {:?} is to move",
                    board.turn
                ));
            }
            if !checking_moves(board).contains(mv) {
                return Err(format!(
                    "attack {} at ply {ply} is not a legal checking move",
                    mv.to_usi()
                ));
            }
            let next = board.apply(*mv);
            let child = walk(&next, dag, *child, ply + 1, attacker, path, nodes, limit)?;
            ExplanationNode::Attack {
                ply,
                mv: *mv,
                child: Box::new(child),
            }
        }
        ProofDagNode::Defend { replies } => {
            if board.turn == attacker {
                return Err(format!(
                    "Defend node at ply {ply} but the attacker is to move"
                ));
            }
            let legal = legal_moves(board);
            let mut seen = HashSet::with_capacity(replies.len());
            for (mv, _) in replies {
                if !legal.contains(mv) {
                    return Err(format!("defence {} at ply {ply} is not legal", mv.to_usi()));
                }
                if !seen.insert(*mv) {
                    return Err(format!("duplicate defence {} at ply {ply}", mv.to_usi()));
                }
            }
            if replies.len() != legal.len() {
                return Err(format!(
                    "defender at ply {ply} has {} legal moves but the proof covers {}",
                    legal.len(),
                    replies.len()
                ));
            }
            let mut ordered = Vec::with_capacity(replies.len());
            for legal_mv in &legal {
                let (mv, child) = replies
                    .iter()
                    .find(|(m, _)| m == legal_mv)
                    .ok_or_else(|| format!("missing defence {} at ply {ply}", legal_mv.to_usi()))?;
                let next = board.apply(*mv);
                let child = walk(&next, dag, *child, ply + 1, attacker, path, nodes, limit)?;
                ordered.push((*mv, Box::new(child)));
            }
            ExplanationNode::Defend {
                ply,
                replies: ordered,
            }
        }
    };

    path.remove(&id);
    Ok(out)
}

/// Render a validated explanation as an indented tree.
pub fn render(explanation: &Explanation) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "attacker {:?}; {} explanation nodes",
        explanation.attacker, explanation.nodes
    );
    render_node(&explanation.root, &mut out);
    out
}

fn render_node(node: &ExplanationNode, out: &mut String) {
    let ply = node.ply();
    let indent = "  ".repeat(ply);
    match node {
        ExplanationNode::Mated { .. } => {
            let _ = writeln!(out, "{indent}mate");
        }
        ExplanationNode::Attack { mv, child, .. } => {
            let _ = writeln!(out, "{indent}{}. {}", ply / 2 + 1, mv.to_usi());
            render_node(child, out);
        }
        ExplanationNode::Defend { replies, .. } => {
            for (mv, child) in replies {
                let _ = writeln!(out, "{indent}...{}", mv.to_usi());
                render_node(child, out);
            }
        }
    }
}
