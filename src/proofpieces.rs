//! Proof pieces (証明駒) cache (LONG_MATE_ROADMAP L2-2, first
//! half: the proof direction).
//!
//! Idea: a mate proof for a position rarely uses every piece the
//! attacker holds. If the full proof tree is known, record the
//! attacker hand pieces it actually drops (`atk_used`) and the
//! defender's hand at the proven position (`def_hand`). The same
//! board (identical squares and side to move) is then proven again
//! whenever
//!
//! * the attacker's current hand covers `atk_used` (extra pieces
//!   are harmless: the attacker is never forced to use them), and
//! * the defender's current hand is component-wise at most
//!   `def_hand` (the defender's legal replies now are a subset of
//!   the replies the tree covers: board moves are unchanged, drops
//!   are a subset).
//!
//! Reuse extracts one mating line from the stored tree under the
//! *current* board, following replies that are legal now, and the
//! caller re-verifies the line. The tree is a finite, path-free
//! object, so reuse has no GHI exposure.
//!
//! The disproof direction (反証駒) is deliberately not implemented
//! here: a bounded "no mate within N plies" search does NOT yield
//! a reusable disproof -- the defender's escape must work against
//! an unbounded attacker. A sound disproof-pieces entry needs an
//! unbounded defender strategy (a graph strategy, as extracted
//! from the oracle's fixed point), not a depth-bounded tree. See
//! DESIGN.md / LONG_MATE_ROADMAP.md L2-2 notes.

use crate::board::{Board, Move};
use crate::movegen::{checking_moves, in_check, legal_moves};
use crate::piece::{Color, PieceKind};
use crate::proof::Proof;
use std::collections::HashMap;

fn hand_index(kind: PieceKind) -> Option<usize> {
    match kind {
        PieceKind::Pawn => Some(0),
        PieceKind::Lance => Some(1),
        PieceKind::Knight => Some(2),
        PieceKind::Silver => Some(3),
        PieceKind::Gold => Some(4),
        PieceKind::Bishop => Some(5),
        PieceKind::Rook => Some(6),
        _ => None,
    }
}

/// Attacker hand pieces dropped anywhere in the proof tree, by
/// hand-kind index.
pub fn attacker_drops_used(proof: &Proof) -> [u8; 7] {
    let mut used = [0u8; 7];
    fn walk(p: &Proof, used: &mut [u8; 7]) {
        match p {
            Proof::Mated => {}
            Proof::Attack { mv, child } => {
                if mv.from.is_none() {
                    if let Some(kind) = mv.drop_kind {
                        if let Some(i) = hand_index(kind) {
                            used[i] += 1;
                        }
                    }
                }
                walk(child, used);
            }
            Proof::Defend { replies } => {
                for (_, sub) in replies {
                    walk(sub, used);
                }
            }
        }
    }
    walk(proof, &mut used);
    used
}

struct Entry {
    proof: Proof,
    atk_used: [u8; 7],
    def_hand: [u8; 7],
    attacker: Color,
}

/// Cache key: the position with both hands emptied. Two positions
/// that differ only in hands share a key; the entry's conditions
/// decide whether the proof transfers.
fn key(board: &Board) -> String {
    let mut b = board.clone();
    b.hand_black = [0; 7];
    b.hand_white = [0; 7];
    b.to_sfen()
}

/// Extract one mating line from `proof` under the current `board`,
/// choosing at each defender node a stored reply that is legal
/// now. Returns `None` if the tree does not yield a legal line
/// under the current hands.
fn extract_line(board: &Board, proof: &Proof, attacker: Color) -> Option<Vec<Move>> {
    fn rec(board: &Board, proof: &Proof, attacker: Color, line: &mut Vec<Move>) -> bool {
        match proof {
            Proof::Mated => {
                board.turn == attacker.opp()
                    && in_check(board, board.turn)
                    && legal_moves(board).is_empty()
            }
            Proof::Attack { mv, child } => {
                if board.turn != attacker || !checking_moves(board).contains(mv) {
                    return false;
                }
                line.push(*mv);
                if rec(&board.apply(*mv), child, attacker, line) {
                    true
                } else {
                    line.pop();
                    false
                }
            }
            Proof::Defend { replies } => {
                if board.turn != attacker.opp() {
                    return false;
                }
                let legal = legal_moves(board);
                for (mv, sub) in replies {
                    if !legal.contains(mv) {
                        continue;
                    }
                    line.push(*mv);
                    if rec(&board.apply(*mv), sub, attacker, line) {
                        return true;
                    }
                    line.pop();
                }
                false
            }
        }
    }
    let mut line = Vec::new();
    if rec(board, proof, attacker, &mut line) {
        Some(line)
    } else {
        None
    }
}

/// The proof-pieces cache. Owned by the solver (ROADMAP D-2's
/// direction: no global statics), persists across `solve` calls on
/// the same instance, and can be cleared explicitly.
#[derive(Default)]
pub struct ProofPieces {
    map: HashMap<String, Entry>,
    hits: u64,
}

impl ProofPieces {
    pub fn new() -> ProofPieces {
        ProofPieces::default()
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// Record a proof tree for `board`'s position.
    pub fn insert(&mut self, board: &Board, proof: Proof) {
        let attacker = board.turn;
        let entry = Entry {
            atk_used: attacker_drops_used(&proof),
            def_hand: *board.hand(attacker.opp()),
            proof,
            attacker,
        };
        self.map.insert(key(board), entry);
    }

    /// If a stored proof transfers to `board`, return a mating
    /// line valid under `board`'s current hands.
    pub fn lookup(&mut self, board: &Board) -> Option<Vec<Move>> {
        let entry = self.map.get(&key(board))?;
        if entry.attacker != board.turn {
            return None;
        }
        let atk_hand = board.hand(board.turn);
        if entry
            .atk_used
            .iter()
            .zip(atk_hand.iter())
            .any(|(need, have)| have < need)
        {
            return None;
        }
        let def_hand = board.hand(board.turn.opp());
        if entry
            .def_hand
            .iter()
            .zip(def_hand.iter())
            .any(|(then, now)| now > then)
        {
            return None;
        }
        let line = extract_line(board, &entry.proof, entry.attacker)?;
        self.hits += 1;
        Some(line)
    }
}
