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
use crate::proof::{check_proof_covering, proof_plies, Proof};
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
pub fn attacker_hand_requirement(board: &Board, proof: &Proof, attacker: Color) -> [u8; 7] {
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
                            // the path so far, plus this drop. The
                            // hand can exceed the start when captures
                            // along the path replenished it (the drop
                            // is then fueled by a capture, not by the
                            // initial hand, and the requirement is 0):
                            // compute in i32 and clamp -- the old u8
                            // subtraction underflowed here (review
                            // round 3, P0).
                            let in_hand = board.hand(attacker)[i] as i32;
                            let required = (start[i] as i32 - in_hand + 1).max(0) as u8;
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

/// Cache key: the position with both hands emptied, plus the
/// attacker. Two positions that differ only in hands share a key;
/// the entry's conditions decide whether the proof transfers. The
/// attacker is part of the key (plan 0-2): the same squares and
/// turn can be harvested under either attacker (sou-gyoku), and
/// their entries must not overwrite each other.
fn key(board: &Board, attacker: Color) -> String {
    let mut b = board.clone();
    b.hand_black = [0; 7];
    b.hand_white = [0; 7];
    let mut s = b.to_sfen();
    s.push_str(match attacker {
        Color::Black => "#atk-b",
        Color::White => "#atk-w",
    });
    s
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
                // Under a shrunken defender hand a Defend node can
                // have no legal reply left at all: the defender is
                // mated without moving, and the line ends here
                // (mirrors the covering checker's rule).
                {
                    let legal0 = legal_moves(board);
                    if legal0.is_empty() {
                        return in_check(board, board.turn);
                    }
                }
                // The extracted line is the proof's longest line:
                // try the defender's replies longest-subtree first
                // (Phase 0.1-2). Taking the first legal reply made
                // the presented line depend on storage order and
                // could show a shorter defence than the proof's
                // bound.
                let legal = legal_moves(board);
                let mut cands: Vec<&(Move, Proof)> = replies
                    .iter()
                    .filter(|(mv, _)| legal.contains(mv))
                    .collect();
                cands.sort_by_key(|(_, sub)| std::cmp::Reverse(proof_plies(sub)));
                for (mv, sub) in cands {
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
    /// under `attacker` (regardless of whether its hand conditions
    /// transfer).
    pub fn has(&self, board: &Board, attacker: Color) -> bool {
        self.map.contains_key(&key(board, attacker))
    }

    /// Record a proof tree for `board`'s position. `attacker` is
    /// the attacking side of the search that produced the tree,
    /// stated explicitly: harvested nodes include defender-to-move
    /// positions, where `board.turn` is the *defender* -- taking
    /// the roles from `board.turn` swapped the hand conditions of
    /// those entries (review round 3, P1).
    pub fn insert(&mut self, board: &Board, proof: Proof, attacker: Color) {
        let entry = Entry {
            atk_used: attacker_hand_requirement(board, &proof, attacker),
            def_hand: *board.hand(attacker.opp()),
            proof,
            attacker,
        };
        self.map.insert(key(board, attacker), entry);
    }

    /// If a stored proof transfers to `board`, return a mating
    /// line valid under `board`'s current hands, together with the
    /// stored tree's longest line in plies. The extracted line is
    /// the tree's longest line (extraction prefers the defender's
    /// longest replies), so the two agree at the root; the bound
    /// is still reported separately because it -- not any single
    /// line -- is the quantity bounded re-searches must use -- callers that re-run a bounded shortest search
    /// must use the latter as the bound, or the search correctly
    /// reports "no mate" within the shorter line's length even
    /// though the proof is valid (plan 0-4: the length of one
    /// extracted line and the strict length of the position are
    /// different quantities). `attacker` is the attacking side of
    /// the current search; entries recorded under a different
    /// attacker never transfer.
    pub fn lookup(&mut self, board: &Board, attacker: Color) -> Option<(Vec<Move>, usize)> {
        let entry = self.map.get(&key(board, attacker))?;
        if entry.attacker != attacker {
            return None;
        }
        let atk_hand = board.hand(attacker);
        if entry
            .atk_used
            .iter()
            .zip(atk_hand.iter())
            .any(|(need, have)| have < need)
        {
            return None;
        }
        let def_hand = board.hand(attacker.opp());
        if entry
            .def_hand
            .iter()
            .zip(def_hand.iter())
            .any(|(then, now)| now > then)
        {
            return None;
        }
        // Soundness of reuse (plan 0-3, refined by Phase 0.1-5):
        // the hand-dominance conditions above do NOT by themselves
        // guarantee that the stored tree still proves a forced
        // mate at this position, so validate the *whole tree*
        // against the current position before extracting a line.
        // The validation is the covering checker: at every Defend
        // node, every *current* legal defence must have a stored
        // sub-certificate (the subset argument in proof.rs shows
        // the current defences are a subset of the stored ones
        // when the defender's hand shrank), stored replies that
        // are illegal now are skipped, and every attacker move
        // must be a legal checking move *now* -- which is where a
        // pawn drop that became uchifuzume is caught. A tree that
        // does not validate is simply not reused; the caller
        // searches instead.
        if !check_proof_covering(board, &entry.proof, attacker) {
            return None;
        }
        let line = extract_line(board, &entry.proof, entry.attacker)?;
        let plies = proof_plies(&entry.proof);
        self.hits += 1;
        Some((line, plies))
    }
}
