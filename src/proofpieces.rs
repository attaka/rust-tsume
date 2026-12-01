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

/// The attacker hand requirement of a proof tree, by hand-kind
/// index: for each kind, the largest number of pieces that must be
/// in hand at once along any single line of the tree, computed by
/// simulating the boards along the walk (drops consume, captures
/// replenish). This is the exact per-line requirement -- summing
/// drops over all branches would overstate it, since branches are
/// alternatives, not a sequence.
pub fn attacker_hand_requirement(board: &Board, proof: &Proof) -> [u8; 7] {
    let attacker = board.turn;
    let start = *board.hand(attacker);
    let mut need = [0u8; 7];
    fn walk(
        board: &Board,
        p: &Proof,
        attacker: Color,
        start: &[u8; 7],
        need: &mut [u8; 7],
    ) {
        match p {
            Proof::Mated => {}
            Proof::Attack { mv, child } => {
                if mv.from.is_none() {
                    if let Some(kind) = mv.drop_kind {
                        if let Some(i) = hand_index(kind) {
                            // Pieces of this kind consumed net along
                            // the path so far, plus this drop.
                            let in_hand = board.hand(attacker)[i];
                            let required = start[i] - in_hand + 1;
                            if required > need[i] {
                                need[i] = required;
                            }
                        }
                    }
                }
                walk(&board.apply(*mv), child, attacker, start, need);
            }
            Proof::Defend { replies } => {
                for (mv, sub) in replies {
                    walk(&board.apply(*mv), sub, attacker, start, need);
                }
            }
        }
    }
    walk(board, proof, attacker, &start, &mut need);
    need
}

struct Entry {
    proof: Proof,
    /// Per-kind attacker hand requirement (see
    /// [`attacker_hand_requirement`]).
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

    /// Whether any entry exists for `board`'s squares and turn
    /// (regardless of whether its hand conditions transfer).
    pub fn has(&self, board: &Board) -> bool {
        self.map.contains_key(&key(board))
    }

    /// Record a proof tree for `board`'s position.
    pub fn insert(&mut self, board: &Board, proof: Proof) {
        let attacker = board.turn;
        let entry = Entry {
            atk_used: attacker_hand_requirement(board, &proof),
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
