//! Proof pieces (証明駒) cache (LONG_MATE_ROADMAP L2-2, upgraded
//! to [`Arc<ProofDag>`] and zero-allocation exact role keys in Phase C-1).
//!
//! Idea: a mate proof for a position rarely uses every piece the
//! attacker holds. If the full proof DAG is known, record the
//! attacker hand pieces it actually drops (`atk_used`) and the
//! defender's hand at the proven position (`def_hand`). The same
//! board (identical squares, turn, and attacker role) is then proven
//! again whenever
//!
//! * the attacker's current hand covers `atk_used` (extra pieces
//!   are harmless: the attacker is never forced to use them), and
//! * the defender's current hand is component-wise at most
//!   `def_hand` (the defender's legal replies now are a subset of
//!   the replies the DAG covers: board moves are unchanged, drops
//!   are a subset).
//!
//! Reuse validates covering soundness under the *current* board via
//! [`verify_proof_dag_covering`], computes the current-board upper
//! bound, and extracts a longest mating line. The DAG is a finite,
//! cycle-free certificate, so reuse has no GHI exposure.

use crate::board::{Board, Move, Z_SQ, Z_TURN};
use crate::control::{Control, StopReason};
use crate::piece::{Color, Piece, PieceKind};
use crate::proof::{
    dag_attacker_hand_requirement_controlled, verify_proof_dag_covering, Proof, ProofDag,
    VerifiedProof,
};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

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
pub fn attacker_hand_requirement_controlled(
    board: &Board,
    proof: &Proof,
    attacker: Color,
    ctl: &mut Control,
) -> Result<[u8; 7], StopReason> {
    let start = *board.hand(attacker);
    let mut need = [0u8; 7];
    fn walk(
        board: &Board,
        p: &Proof,
        attacker: Color,
        start: &[u8; 7],
        need: &mut [u8; 7],
        ctl: &mut Control,
    ) -> Result<(), StopReason> {
        ctl.step()?;
        match p {
            Proof::Mated => Ok(()),
            Proof::Attack { mv, child } => {
                if mv.from.is_none() {
                    if let Some(kind) = mv.drop_kind {
                        if let Some(i) = hand_index(kind) {
                            let in_hand = board.hand(attacker)[i] as i32;
                            let required = (start[i] as i32 - in_hand + 1).max(0) as u8;
                            if required > need[i] {
                                need[i] = required;
                            }
                        }
                    }
                }
                walk(&board.apply(*mv), child, attacker, start, need, ctl)
            }
            Proof::Defend { replies } => {
                for (mv, sub) in replies {
                    walk(&board.apply(*mv), sub, attacker, start, need, ctl)?;
                }
                Ok(())
            }
        }
    }
    walk(board, proof, attacker, &start, &mut need, ctl)?;
    Ok(need)
}

/// Unbounded wrapper around [`attacker_hand_requirement_controlled`].
pub fn attacker_hand_requirement(board: &Board, proof: &Proof, attacker: Color) -> [u8; 7] {
    let mut ctl = Control::unlimited();
    attacker_hand_requirement_controlled(board, proof, attacker, &mut ctl).unwrap_or([0u8; 7])
}

#[derive(Clone)]
struct Entry {
    dag: Arc<ProofDag>,
    /// Per-kind attacker hand requirement.
    atk_used: [u8; 7],
    def_hand: [u8; 7],
    attacker: Color,
}

/// Exact hand-erased key: `(squares, turn, attacker)` paired with a fast
/// board-only Zobrist digest (zero `to_sfen()` String allocations).
#[derive(Clone, PartialEq, Eq)]
struct BoardRoleKey {
    digest: u64,
    squares: [Option<Piece>; 81],
    turn: Color,
    attacker: Color,
}

impl BoardRoleKey {
    fn from_board(board: &Board, attacker: Color) -> Self {
        let mut h = if board.turn == Color::White {
            Z_TURN
        } else {
            0
        };
        if attacker == Color::White {
            h ^= 0x517C_C1B7_2722_0A95;
        }
        for (i, sq) in board.squares.iter().enumerate() {
            if let Some(p) = sq {
                h ^= Z_SQ[p.kind.index() * 2 + (p.color == Color::White) as usize][i];
            }
        }
        Self {
            digest: h,
            squares: board.squares,
            turn: board.turn,
            attacker,
        }
    }
}

impl Hash for BoardRoleKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.digest.hash(state);
    }
}

/// The proof-pieces cache. Owned by the solver (ROADMAP D-2's
/// direction: no global statics), persists across `solve` calls on
/// the same instance, and can be cleared explicitly.
#[derive(Default)]
pub struct ProofPieces {
    map: HashMap<BoardRoleKey, Entry>,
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

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// Whether any entry exists for `board`'s squares and turn
    /// under `attacker` (regardless of whether its hand conditions
    /// transfer).
    pub fn has(&self, board: &Board, attacker: Color) -> bool {
        self.map
            .contains_key(&BoardRoleKey::from_board(board, attacker))
    }

    /// Record a proof DAG for `board`'s position under [`Control`].
    pub fn insert_dag_controlled(
        &mut self,
        board: &Board,
        dag: Arc<ProofDag>,
        attacker: Color,
        ctl: &mut Control,
    ) -> Result<bool, StopReason> {
        let atk_used = dag_attacker_hand_requirement_controlled(board, &dag, attacker, ctl)?;
        let entry = Entry {
            atk_used,
            def_hand: *board.hand(attacker.opp()),
            dag,
            attacker,
        };
        self.map
            .insert(BoardRoleKey::from_board(board, attacker), entry);
        Ok(true)
    }

    /// Record a proof tree for `board`'s position under [`Control`].
    pub fn insert_controlled(
        &mut self,
        board: &Board,
        proof: Proof,
        attacker: Color,
        ctl: &mut Control,
    ) -> Result<bool, StopReason> {
        let dag = Arc::new(ProofDag::from_proof(&proof));
        self.insert_dag_controlled(board, dag, attacker, ctl)
    }

    /// Record a proof tree for `board`'s position.
    pub fn insert(&mut self, board: &Board, proof: Proof, attacker: Color) {
        let mut ctl = Control::unlimited();
        let _ = self.insert_controlled(board, proof, attacker, &mut ctl);
    }

    /// Single-pass controlled DAG lookup: checks role and hand dominance,
    /// validates covering soundness via [`verify_proof_dag_covering`], and
    /// returns both the [`VerifiedProof`] and the stored [`Arc<ProofDag>`].
    pub fn lookup_dag_controlled(
        &mut self,
        board: &Board,
        attacker: Color,
        ctl: &mut Control,
    ) -> Result<Option<(VerifiedProof, Arc<ProofDag>)>, StopReason> {
        ctl.check_now()?;
        let Some(entry) = self.map.get(&BoardRoleKey::from_board(board, attacker)) else {
            return Ok(None);
        };
        if entry.attacker != attacker {
            return Ok(None);
        }
        let atk_hand = board.hand(attacker);
        if entry
            .atk_used
            .iter()
            .zip(atk_hand.iter())
            .any(|(need, have)| have < need)
        {
            return Ok(None);
        }
        let def_hand = board.hand(attacker.opp());
        if entry
            .def_hand
            .iter()
            .zip(def_hand.iter())
            .any(|(then, now)| now > then)
        {
            return Ok(None);
        }
        let Some(verified) = verify_proof_dag_covering(board, &entry.dag, attacker, ctl)? else {
            return Ok(None);
        };
        self.hits += 1;
        Ok(Some((verified, Arc::clone(&entry.dag))))
    }

    /// Single-pass controlled lookup returning [`VerifiedProof`].
    pub fn lookup_controlled(
        &mut self,
        board: &Board,
        attacker: Color,
        ctl: &mut Control,
    ) -> Result<Option<VerifiedProof>, StopReason> {
        Ok(self
            .lookup_dag_controlled(board, attacker, ctl)?
            .map(|(vp, _)| vp))
    }

    /// Unbounded wrapper around [`Self::lookup_controlled`], returning
    /// `(longest_line, current_upper_bound)`.
    pub fn lookup(&mut self, board: &Board, attacker: Color) -> Option<(Vec<Move>, usize)> {
        let mut ctl = Control::unlimited();
        match self.lookup_controlled(board, attacker, &mut ctl) {
            Ok(Some(vp)) => Some((vp.pv, vp.upper_bound)),
            _ => None,
        }
    }
}
