//! P1 lightweight frontier arena — Stage 2 integration.
//!
//! Design: `docs/research/muse/FRONTIER_ARENA_DESIGN.md`.
//!
//! Compact append-only graph arena for `DfpnSolver` (legacy graph engine
//! path): a lossless 64-byte packed board plus scalar fields (88 bytes
//! total vs legacy `Node`'s 304 bytes), with moves and child edges in
//! shared arenas, and an exact-key `(PackedBoard, bool) -> NodeId` index.
//! The arena itself makes no soundness decisions: it stores positions
//! exactly, hands out stable append-only `u32` indices (design doc §8:
//! no in-solve GC, compaction, or renumbering), and mirrors the
//! registration rules of the graph index (design doc §2, invariants
//! I-1..I-9).

use crate::board::{Board, Move, Z_HAND, Z_SQ, Z_TURN};
use crate::piece::{Color, HandKind, Piece, PieceKind};

/// Arena index. `u32` is far above the 3,000,000 arena cap;
/// `NO_NODE` (`u32::MAX`) is the sentinel.
pub type NodeId = u32;
pub const NO_NODE: NodeId = u32::MAX;

const KIND_BY_INDEX: [PieceKind; 14] = [
    PieceKind::Pawn,
    PieceKind::Lance,
    PieceKind::Knight,
    PieceKind::Silver,
    PieceKind::Gold,
    PieceKind::Bishop,
    PieceKind::Rook,
    PieceKind::King,
    PieceKind::Tokin,
    PieceKind::PromotedLance,
    PieceKind::PromotedKnight,
    PieceKind::PromotedSilver,
    PieceKind::Horse,
    PieceKind::Dragon,
];

#[inline]
fn get_bits(words: &[u64; 8], offset: u32, len: u32) -> u64 {
    let word = (offset / 64) as usize;
    let shift = offset % 64;
    let mask = if len == 64 {
        u64::MAX
    } else {
        (1u64 << len) - 1
    };
    let mut v = (words[word] >> shift) & mask;
    if shift + len > 64 {
        let rest = shift + len - 64;
        let mask2 = (1u64 << rest) - 1;
        v |= (words[word + 1] & mask2) << (64 - shift);
    }
    v
}

#[inline]
fn set_bits(words: &mut [u64; 8], offset: u32, len: u32, value: u64) {
    let word = (offset / 64) as usize;
    let shift = offset % 64;
    let mask = if len == 64 {
        u64::MAX
    } else {
        (1u64 << len) - 1
    };
    words[word] = (words[word] & !(mask << shift)) | ((value & mask) << shift);
    if shift + len > 64 {
        let rest = shift + len - 64;
        let mask2 = (1u64 << rest) - 1;
        words[word + 1] = (words[word + 1] & !mask2) | ((value >> (64 - shift)) & mask2);
    }
}

/// Lossless 64-byte encoding of a position `(squares, hands, turn)`.
/// Bit layout: design doc §3. Canonical: spare bits are always zero,
/// so equal positions encode to byte-identical values.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PackedBoard(pub [u64; 8]);

impl PackedBoard {
    pub fn encode(board: &Board) -> PackedBoard {
        let mut words = [0u64; 8];
        for sq in 0..81u32 {
            let code = match board.squares[sq as usize] {
                None => 0u64,
                Some(p) => (p.kind.index() as u64) * 2 + u64::from(p.color == Color::White) + 1,
            };
            set_bits(&mut words, sq * 5, 5, code);
        }
        for i in 0..7u32 {
            let nb = board.hand_black[i as usize];
            let nw = board.hand_white[i as usize];
            debug_assert!(nb < 32 && nw < 32, "hand count exceeds 5-bit packing");
            set_bits(&mut words, 405 + i * 5, 5, u64::from(nb));
            set_bits(&mut words, 405 + 35 + i * 5, 5, u64::from(nw));
        }
        if board.turn == Color::White {
            set_bits(&mut words, 475, 1, 1);
        }
        PackedBoard(words)
    }

    fn squares(&self) -> [Option<Piece>; 81] {
        let mut out = [None; 81];
        for sq in 0..81u32 {
            let code = get_bits(&self.0, sq * 5, 5);
            if code > 0 {
                let v = (code - 1) as usize;
                out[sq as usize] = Some(Piece {
                    kind: KIND_BY_INDEX[v / 2],
                    color: if v % 2 == 1 {
                        Color::White
                    } else {
                        Color::Black
                    },
                });
            }
        }
        out
    }

    fn hand(&self, color: Color) -> [u8; 7] {
        let base = if color == Color::Black { 405 } else { 405 + 35 };
        let mut out = [0u8; 7];
        for i in 0..7u32 {
            out[i as usize] = get_bits(&self.0, base + i * 5, 5) as u8;
        }
        out
    }

    #[inline]
    pub fn turn(&self) -> Color {
        if get_bits(&self.0, 475, 1) == 1 {
            Color::White
        } else {
            Color::Black
        }
    }

    /// Compute the exact Zobrist `Board::hash` directly from the packed
    /// representation without constructing a full `Board`.
    pub fn zobrist_hash(&self) -> u64 {
        let mut h = 0u64;
        for sq in 0..81u32 {
            let code = get_bits(&self.0, sq * 5, 5);
            if code > 0 {
                h ^= Z_SQ[(code - 1) as usize][sq as usize];
            }
        }
        for i in 0..7u32 {
            let nb = get_bits(&self.0, 405 + i * 5, 5) as usize;
            let nw = get_bits(&self.0, 405 + 35 + i * 5, 5) as usize;
            h ^= Z_HAND[0][i as usize][nb];
            h ^= Z_HAND[1][i as usize][nw];
        }
        if get_bits(&self.0, 475, 1) == 1 {
            h ^= Z_TURN;
        }
        h
    }

    /// Rebuild the full `Board`, derived fields (`occ`, `king_sq_cache`,
    /// `hash`, `board_hash`, `board_hash2`) included, directly from the
    /// packed bitfield with zero heap allocations.
    pub fn decode(&self) -> Board {
        let squares = self.squares();
        let hand_black = self.hand(Color::Black);
        let hand_white = self.hand(Color::White);
        let turn = self.turn();
        Board::from_parts(squares, hand_black, hand_white, turn)
    }
}

/// Lossless 2-byte encoding of a `Move`. Layout: design doc §4.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PackedMove(pub u16);

impl PackedMove {
    #[inline]
    pub fn encode(mv: Move) -> PackedMove {
        match mv.from {
            None => {
                let hk = mv
                    .drop_kind
                    .expect("drop move without drop_kind")
                    .as_hand_kind()
                    .expect("drop kind is not a hand kind");
                PackedMove(0x8000 | ((hk as u16) << 7) | mv.to as u16)
            }
            Some(from) => PackedMove(
                (from as u16) | ((mv.to as u16) << 7) | if mv.promote { 1 << 14 } else { 0 },
            ),
        }
    }

    #[inline]
    pub fn decode(&self) -> Move {
        let v = self.0;
        if v & 0x8000 != 0 {
            let hk = HandKind::ALL[((v >> 7) & 0x7) as usize];
            Move {
                from: None,
                to: (v & 0x7f) as u8,
                promote: false,
                drop_kind: Some(hk.to_piece_kind()),
            }
        } else {
            Move {
                from: Some((v & 0x7f) as u8),
                to: ((v >> 7) & 0x7f) as u8,
                promote: v & 0x4000 != 0,
                drop_kind: None,
            }
        }
    }
}

/// One child edge in the shared edge arena.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ArenaEdge {
    pub mv: PackedMove,
    pub child: NodeId,
}

/// Compact arena node (design doc §5): 88 bytes vs legacy `Node`'s 304.
/// State tag in `flags` bits 0..2 mirrors `NodeState`:
/// 0 = Unexpanded, 1 = Expanded, 2 = Terminal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ArenaNode {
    pub board: PackedBoard,
    pub pn: u32,
    pub dn: u32,
    pub moves_start: u32,
    pub children_start: u32,
    pub moves_len: u16,
    pub children_len: u16,
    pub flags: u8,
}

pub const STATE_UNEXPANDED: u8 = 0;
pub const STATE_EXPANDED: u8 = 1;
pub const STATE_TERMINAL: u8 = 2;
pub const FLAG_ATTACKER: u8 = 1 << 2;
pub const FLAG_HISTORY_DEPENDENT: u8 = 1 << 3;
pub const FLAG_ESTIMATED: u8 = 1 << 4;

impl ArenaNode {
    #[inline]
    pub fn state(&self) -> u8 {
        self.flags & 0x3
    }
    #[inline]
    pub fn attacker(&self) -> bool {
        self.flags & FLAG_ATTACKER != 0
    }
    #[inline]
    pub fn history_dependent(&self) -> bool {
        self.flags & FLAG_HISTORY_DEPENDENT != 0
    }
    #[inline]
    pub fn estimated(&self) -> bool {
        self.flags & FLAG_ESTIMATED != 0
    }
    #[inline]
    pub fn set_state(&mut self, state: u8) {
        self.flags = (self.flags & !0x3) | (state & 0x3);
    }
    #[inline]
    pub fn set_history_dependent(&mut self, on: bool) {
        if on {
            self.flags |= FLAG_HISTORY_DEPENDENT;
        } else {
            self.flags &= !FLAG_HISTORY_DEPENDENT;
        }
    }
    #[inline]
    pub fn set_estimated(&mut self, on: bool) {
        if on {
            self.flags |= FLAG_ESTIMATED;
        } else {
            self.flags &= !FLAG_ESTIMATED;
        }
    }
}

/// Append-only frontier arena with exact-key registration.
/// Indices are stable for the lifetime of a search: nodes are never
/// moved, deleted, or renumbered during search (design doc §8 prohibition).
///
/// The index is a flat open-addressing table of `NodeId` (`u32`, 4 bytes
/// per slot, `NO_NODE` sentinel, <=70% load factor) that verifies exact
/// `(PackedBoard, attacker)` equality against `self.nodes[id]`. Because
/// `PackedBoard` is not duplicated inside hash buckets, the index costs
/// ~8 bytes per registered node instead of ~160 bytes for a
/// `HashMap<(PackedBoard, bool), NodeId>`.
#[derive(Default)]
pub struct FrontierArena {
    pub nodes: Vec<ArenaNode>,
    pub moves: Vec<PackedMove>,
    pub edges: Vec<ArenaEdge>,
    index_slots: Vec<NodeId>,
    index_len: usize,
}

impl FrontierArena {
    pub fn new() -> FrontierArena {
        FrontierArena::default()
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.moves.clear();
        self.edges.clear();
        self.index_slots.clear();
        self.index_len = 0;
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    #[inline]
    pub fn node(&self, id: NodeId) -> &ArenaNode {
        &self.nodes[id as usize]
    }

    #[inline]
    pub fn node_mut(&mut self, id: NodeId) -> &mut ArenaNode {
        &mut self.nodes[id as usize]
    }

    #[inline]
    pub fn get(&self, idx: usize) -> Option<&ArenaNode> {
        self.nodes.get(idx)
    }

    #[inline]
    fn hash_key(packed: &PackedBoard, attacker: bool) -> u64 {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let mut h = u64::from(attacker);
        for &w in &packed.0 {
            h = (h.rotate_left(5) ^ w).wrapping_mul(K);
        }
        h ^ (h >> 32)
    }

    fn grow_index(&mut self) {
        let new_cap = if self.index_slots.is_empty() {
            1024
        } else {
            self.index_slots.len() * 2
        };
        let mask = new_cap - 1;
        let mut new_slots = vec![NO_NODE; new_cap];
        for &id in &self.index_slots {
            if id == NO_NODE {
                continue;
            }
            let n = &self.nodes[id as usize];
            let mut pos = (Self::hash_key(&n.board, n.attacker()) as usize) & mask;
            while new_slots[pos] != NO_NODE {
                pos = (pos + 1) & mask;
            }
            new_slots[pos] = id;
        }
        self.index_slots = new_slots;
    }

    #[allow(clippy::too_many_arguments)]
    fn push_packed_node(
        &mut self,
        packed: PackedBoard,
        attacker: bool,
        pn: u32,
        dn: u32,
        state: u8,
        history_dependent: bool,
        estimated: bool,
    ) -> NodeId {
        // §6 guard: arena index must stay strictly below the u32::MAX sentinel.
        assert!(
            self.nodes.len() < NO_NODE as usize,
            "FrontierArena node count exceeded u32::MAX - 1"
        );
        let id = self.nodes.len() as NodeId;
        let mut flags = state & 0x3;
        if attacker {
            flags |= FLAG_ATTACKER;
        }
        if history_dependent {
            flags |= FLAG_HISTORY_DEPENDENT;
        }
        if estimated {
            flags |= FLAG_ESTIMATED;
        }
        self.nodes.push(ArenaNode {
            board: packed,
            pn,
            dn,
            moves_start: 0,
            children_start: 0,
            moves_len: 0,
            children_len: 0,
            flags,
        });
        id
    }

    /// Allocate a node **without** registering it (per-occurrence
    /// nodes: path-repetition leaves, GHI-unshared children — design
    /// doc §6, invariants I-3/I-4).
    pub fn alloc(&mut self, board: &Board, attacker: bool, pn: u32, dn: u32) -> NodeId {
        self.push_packed_node(
            PackedBoard::encode(board),
            attacker,
            pn,
            dn,
            STATE_UNEXPANDED,
            false,
            false,
        )
    }

    /// Allocate a node from an already-encoded `PackedBoard` with full
    /// initial state and flags, without registering it in `index`.
    #[allow(clippy::too_many_arguments)]
    pub fn alloc_packed(
        &mut self,
        packed: PackedBoard,
        attacker: bool,
        pn: u32,
        dn: u32,
        state: u8,
        history_dependent: bool,
        estimated: bool,
    ) -> NodeId {
        self.push_packed_node(
            packed,
            attacker,
            pn,
            dn,
            state,
            history_dependent,
            estimated,
        )
    }

    /// Register an already-allocated node in the exact-key graph index.
    pub fn register_packed(&mut self, packed: PackedBoard, attacker: bool, id: NodeId) {
        if self.index_slots.is_empty() || (self.index_len + 1) * 10 >= self.index_slots.len() * 7 {
            self.grow_index();
        }
        let mask = self.index_slots.len() - 1;
        let mut pos = (Self::hash_key(&packed, attacker) as usize) & mask;
        loop {
            let cur = self.index_slots[pos];
            if cur == NO_NODE {
                self.index_slots[pos] = id;
                self.index_len += 1;
                return;
            }
            let n = &self.nodes[cur as usize];
            if n.board == packed && n.attacker() == attacker {
                self.index_slots[pos] = id;
                return;
            }
            pos = (pos + 1) & mask;
        }
    }

    /// Allocate and register a node, or return the existing node for
    /// the exact same `(position, attacker)` pair. The key is the
    /// exact packed board, so a hit is a proof of identity (design
    /// doc §6, invariant I-2 strengthened).
    pub fn intern(&mut self, board: &Board, attacker: bool, pn: u32, dn: u32) -> (NodeId, bool) {
        let packed = PackedBoard::encode(board);
        if let Some(id) = self.lookup_packed(&packed, attacker) {
            return (id, false);
        }
        let id = self.push_packed_node(packed, attacker, pn, dn, STATE_UNEXPANDED, false, false);
        self.register_packed(packed, attacker, id);
        (id, true)
    }

    #[inline]
    pub fn lookup(&self, board: &Board, attacker: bool) -> Option<NodeId> {
        self.lookup_packed(&PackedBoard::encode(board), attacker)
    }

    #[inline]
    pub fn lookup_packed(&self, packed: &PackedBoard, attacker: bool) -> Option<NodeId> {
        if self.index_slots.is_empty() {
            return None;
        }
        let mask = self.index_slots.len() - 1;
        let mut pos = (Self::hash_key(packed, attacker) as usize) & mask;
        loop {
            let id = self.index_slots[pos];
            if id == NO_NODE {
                return None;
            }
            let n = &self.nodes[id as usize];
            if n.board == *packed && n.attacker() == attacker {
                return Some(id);
            }
            pos = (pos + 1) & mask;
        }
    }

    /// Decode the node's full board (all derived fields included).
    #[inline]
    pub fn board(&self, id: NodeId) -> Board {
        self.nodes[id as usize].board.decode()
    }

    #[inline]
    pub fn packed(&self, id: NodeId) -> PackedBoard {
        self.nodes[id as usize].board
    }

    /// Record the full legal-move list of a node (expansion),
    /// mirroring `NodeState::Expanded`.
    pub fn expand(&mut self, id: NodeId, moves: &[Move]) {
        assert!(
            moves.len() <= u16::MAX as usize,
            "FrontierArena::expand: move list exceeds u16::MAX"
        );
        assert!(
            self.moves.len() + moves.len() <= u32::MAX as usize,
            "FrontierArena::expand: move arena exceeds u32::MAX"
        );
        assert!(
            self.edges.len() + moves.len() <= u32::MAX as usize,
            "FrontierArena::expand: edge arena exceeds u32::MAX"
        );
        let moves_start = self.moves.len() as u32;
        let children_start = self.edges.len() as u32;
        for &mv in moves {
            self.moves.push(PackedMove::encode(mv));
        }
        self.edges.resize(
            self.edges.len() + moves.len(),
            ArenaEdge {
                mv: PackedMove(0),
                child: NO_NODE,
            },
        );
        let n = &mut self.nodes[id as usize];
        debug_assert_eq!(n.state(), STATE_UNEXPANDED);
        n.moves_start = moves_start;
        n.children_start = children_start;
        n.moves_len = moves.len() as u16;
        n.set_state(STATE_EXPANDED);
    }

    /// Append the next created child. Children are a prefix of the
    /// move list (delayed expansion), so `mv` must equal the move at
    /// position `children_len` — asserted in debug builds.
    pub fn add_child(&mut self, id: NodeId, mv: Move, child: NodeId) {
        let (expect, children_start, children_len) = {
            let n = &self.nodes[id as usize];
            debug_assert_eq!(n.state(), STATE_EXPANDED);
            debug_assert!((n.children_len as usize) < n.moves_len as usize);
            (
                self.moves[n.moves_start as usize + n.children_len as usize],
                n.children_start as usize,
                n.children_len as usize,
            )
        };
        debug_assert_eq!(expect, PackedMove::encode(mv));
        debug_assert_eq!(self.edges[children_start + children_len].child, NO_NODE);
        self.edges[children_start + children_len] = ArenaEdge {
            mv: PackedMove::encode(mv),
            child,
        };
        self.nodes[id as usize].children_len = (children_len + 1) as u16;
    }

    #[inline]
    pub fn children(&self, id: NodeId) -> &[ArenaEdge] {
        let n = &self.nodes[id as usize];
        let start = n.children_start as usize;
        &self.edges[start..start + n.children_len as usize]
    }

    #[inline]
    pub fn move_at(&self, id: NodeId, offset: usize) -> Move {
        let n = &self.nodes[id as usize];
        debug_assert!(offset < n.moves_len as usize);
        self.moves[n.moves_start as usize + offset].decode()
    }

    pub fn moves_of(&self, id: NodeId) -> Vec<Move> {
        let n = &self.nodes[id as usize];
        let start = n.moves_start as usize;
        self.moves[start..start + n.moves_len as usize]
            .iter()
            .map(|m| m.decode())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dfpn::DfpnSolver;
    use crate::movegen::legal_moves;
    use std::collections::HashMap as Map;
    use std::time::Instant;

    // Root SFENs from bench/problems_core.tsv (same strings as used
    // in tests/dfpn_tests.rs), plus double-king z086.
    const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    const Z147: &str = "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1";
    const Z027: &str = "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1";
    const Z010: &str = "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1";
    const Z206: &str =
        "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1";
    const Z086: &str = "8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1";

    struct SplitMix64(u64);
    impl SplitMix64 {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
    }

    /// Reference SFEN-based decode retained only for speed comparison tests.
    fn decode_via_sfen(packed: &PackedBoard) -> Board {
        let squares = packed.squares();
        let turn = packed.turn();
        let mut sfen = String::new();
        for rank in 0..9usize {
            let mut empty = 0;
            for file in 0..9usize {
                match squares[rank * 9 + file] {
                    None => empty += 1,
                    Some(p) => {
                        if empty > 0 {
                            sfen.push_str(&empty.to_string());
                            empty = 0;
                        }
                        if p.kind.is_promoted() {
                            sfen.push('+');
                        }
                        let c = p.kind.sfen_char();
                        sfen.push(if p.color == Color::Black {
                            c
                        } else {
                            c.to_ascii_lowercase()
                        });
                    }
                }
            }
            if empty > 0 {
                sfen.push_str(&empty.to_string());
            }
            if rank < 8 {
                sfen.push('/');
            }
        }
        sfen.push_str(match turn {
            Color::Black => " b ",
            Color::White => " w ",
        });
        let mut hand_str = String::new();
        for color in [Color::Black, Color::White] {
            let hand = packed.hand(color);
            for hk in HandKind::ALL {
                let n = hand[hk as usize];
                if n > 0 {
                    if n > 1 {
                        hand_str.push_str(&n.to_string());
                    }
                    let c = hk.to_piece_kind().sfen_char();
                    hand_str.push(if color == Color::Black {
                        c
                    } else {
                        c.to_ascii_lowercase()
                    });
                }
            }
        }
        if hand_str.is_empty() {
            sfen.push('-');
        } else {
            sfen.push_str(&hand_str);
        }
        sfen.push_str(" 1");
        Board::from_sfen(&sfen).expect("decode_via_sfen: encoded position must be valid")
    }

    /// Full observable-field equality (stronger than the `PartialEq`
    /// use in the search: derived fields are compared individually).
    fn boards_equal_full(a: &Board, b: &Board) -> bool {
        a.squares == b.squares
            && a.hand_black == b.hand_black
            && a.hand_white == b.hand_white
            && a.turn == b.turn
            && a.hash == b.hash
            && a.board_hash == b.board_hash
            && a.board_hash2 == b.board_hash2
            && a.king_sq(Color::Black) == b.king_sq(Color::Black)
            && a.king_sq(Color::White) == b.king_sq(Color::White)
            && a.occ(Color::Black) == b.occ(Color::Black)
            && a.occ(Color::White) == b.occ(Color::White)
    }

    /// H-1: harvest every node board of a real graph-engine search.
    fn harvest_solver_nodes(sfen: &str, visit_budget: u64) -> Vec<Board> {
        let root = Board::from_sfen(sfen).unwrap();
        let mut solver = DfpnSolver::new(visit_budget);
        solver.set_use_tt_engine(false);
        let _ = solver.solve(&root);
        solver
            .arena
            .nodes
            .iter()
            .map(|n| n.board.decode())
            .collect()
    }

    /// H-2: deterministic pseudo-random legal playouts; returns the
    /// positions grouped by playout (path id = group index).
    fn harvest_playouts(sfen: &str, seeds: u64, max_plies: usize) -> Vec<Vec<Board>> {
        let root = Board::from_sfen(sfen).unwrap();
        let mut groups = Vec::new();
        for s in 0..seeds {
            let mut rng = SplitMix64(0x5eed_0000 + s * 0x1_0001);
            let mut cur = root.clone();
            let mut path = vec![cur.clone()];
            for _ in 0..max_plies {
                let moves = legal_moves(&cur);
                if moves.is_empty() {
                    break;
                }
                let mv = moves[(rng.next() % moves.len() as u64) as usize];
                cur = cur.apply(mv);
                path.push(cur.clone());
            }
            groups.push(path);
        }
        groups
    }

    fn harvest_all() -> Vec<Board> {
        static CACHE: std::sync::OnceLock<Vec<Board>> = std::sync::OnceLock::new();
        CACHE.get_or_init(harvest_all_uncached).clone()
    }

    fn harvest_all_uncached() -> Vec<Board> {
        let mut boards = harvest_solver_nodes(Z076, 2_000_000);
        boards.extend(harvest_solver_nodes(Z147, 60_000));
        boards.extend(harvest_solver_nodes(Z027, 60_000));
        for (sfen, seeds) in [(Z010, 6), (Z076, 6), (Z147, 6), (Z027, 6), (Z206, 6)] {
            for path in harvest_playouts(sfen, seeds, 80) {
                boards.extend(path);
            }
        }
        boards
    }

    #[test]
    fn packed_sizes() {
        assert_eq!(std::mem::size_of::<PackedBoard>(), 64);
        assert_eq!(std::mem::size_of::<PackedMove>(), 2);
        assert_eq!(std::mem::size_of::<ArenaEdge>(), 8);
        assert_eq!(std::mem::size_of::<ArenaNode>(), 88);
    }

    /// R-1 double-king verification (z086): both `king_sq(Black)` and
    /// `king_sq(White)`, `occ`, and all Zobrist hashes round-trip
    /// losslessly through direct non-SFEN `PackedBoard::decode()` and
    /// `PackedBoard::zobrist_hash()`.
    #[test]
    fn round_trip_z086_double_king() {
        let root = Board::from_sfen(Z086).unwrap();
        assert!(
            root.king_sq(Color::Black).is_some() && root.king_sq(Color::White).is_some(),
            "z086 must have both kings on the board"
        );
        let mut boards = vec![root];
        for path in harvest_playouts(Z086, 16, 80) {
            boards.extend(path);
        }
        assert!(
            boards.len() > 500,
            "z086 harvest too small: {}",
            boards.len()
        );
        let mut double_king_count = 0usize;
        for b in &boards {
            if b.king_sq(Color::Black).is_some() && b.king_sq(Color::White).is_some() {
                double_king_count += 1;
            }
            let packed = PackedBoard::encode(b);
            let back = packed.decode();
            assert!(
                boards_equal_full(b, &back),
                "z086 round trip mismatch:\n orig {}\n back {}",
                b.to_sfen(),
                back.to_sfen()
            );
            assert_eq!(packed.zobrist_hash(), b.hash, "zobrist_hash mismatch");
            assert_eq!(PackedBoard::encode(&back), packed, "encoding not canonical");
        }
        assert!(
            double_king_count > 400,
            "expected double-king coverage in z086 playouts, got {double_king_count}"
        );
    }

    /// T-1 fast check: direct `PackedBoard::decode()` and `zobrist_hash()`
    /// agree with `decode_via_sfen()` and original `Board` across playouts
    /// of all 6 benchmark roots.
    #[test]
    fn direct_decode_matches_sfen_decode_and_zobrist_hash() {
        let mut checked = 0usize;
        for sfen in [Z010, Z076, Z147, Z027, Z206, Z086] {
            for path in harvest_playouts(sfen, 4, 60) {
                for b in &path {
                    let packed = PackedBoard::encode(b);
                    let direct = packed.decode();
                    let via_sfen = decode_via_sfen(&packed);
                    assert!(boards_equal_full(b, &direct));
                    assert!(boards_equal_full(&direct, &via_sfen));
                    assert_eq!(packed.zobrist_hash(), b.hash);
                    checked += 1;
                }
            }
        }
        assert!(checked > 1_000, "checked too few boards: {checked}");
    }

    /// T-1: encode/decode round trip over harvested positions,
    /// compared on every observable field.
    #[test]
    fn round_trip_harvested_positions() {
        let boards = harvest_all();
        assert!(boards.len() > 1_000, "harvest too small: {}", boards.len());
        for b in &boards {
            let packed = PackedBoard::encode(b);
            let back = packed.decode();
            assert!(
                boards_equal_full(b, &back),
                "round trip mismatch:\n orig {}\n back {}",
                b.to_sfen(),
                back.to_sfen()
            );
            assert_eq!(packed.zobrist_hash(), b.hash, "zobrist_hash mismatch");
            assert_eq!(PackedBoard::encode(&back), packed, "encoding not canonical");
        }
    }

    /// T-2: distinct positions never share an encoding; one-field
    /// mutations always change it.
    #[test]
    fn distinct_positions_have_distinct_encodings() {
        let boards = harvest_all();
        let mut seen: Map<PackedBoard, Board> = Map::new();
        for b in &boards {
            let packed = PackedBoard::encode(b);
            match seen.get(&packed) {
                Some(prev) => assert!(
                    boards_equal_full(prev, b),
                    "collision: {} vs {}",
                    prev.to_sfen(),
                    b.to_sfen()
                ),
                None => {
                    seen.insert(packed, b.clone());
                }
            }
        }
        // Targeted mutations of the z076 root.
        let root = Board::from_sfen(Z076).unwrap();
        let base = PackedBoard::encode(&root);
        let mut flipped = root.clone();
        flipped.turn = Color::White;
        assert_ne!(PackedBoard::encode(&flipped), base);
        let mut hand_plus = root.clone();
        hand_plus.hand_black[0] += 1;
        assert_ne!(PackedBoard::encode(&hand_plus), base);
        let mut piece_removed = root.clone();
        let sq = (0..81)
            .find(|&i| piece_removed.squares[i].is_some())
            .unwrap();
        piece_removed.squares[sq] = None;
        assert_ne!(PackedBoard::encode(&piece_removed), base);
    }

    /// T-3: the same position reached through different move orders
    /// (transpositions in independent playouts) encodes identically
    /// and interns to the same node; distinct positions and the
    /// attacker flag are distinguished.
    #[test]
    fn transpositions_intern_to_same_node() {
        let mut groups = Vec::new();
        for sfen in [Z010, Z076, Z147, Z027, Z206] {
            groups.extend(harvest_playouts(sfen, 24, 80));
        }
        let mut first_seen: Map<PackedBoard, (usize, Board)> = Map::new();
        let mut transpositions = 0usize;
        let mut arena = FrontierArena::new();
        for (path_id, path) in groups.iter().enumerate() {
            for b in path {
                let packed = PackedBoard::encode(b);
                let (id1, created) = arena.intern(b, true, 1, 1);
                assert_eq!(arena.lookup(b, true), Some(id1));
                if created {
                    assert!(!first_seen.contains_key(&packed));
                    first_seen.insert(packed, (path_id, b.clone()));
                } else if let Some((first_path, first_board)) = first_seen.get(&packed) {
                    if *first_path != path_id {
                        transpositions += 1;
                        assert!(boards_equal_full(first_board, b));
                        let (id2, created2) = arena.intern(b, true, 1, 1);
                        assert_eq!(id1, id2);
                        assert!(!created2);
                    }
                }
                // The attacker flag is part of identity (I-7).
                let (id_other, _) = arena.intern(b, false, 1, 1);
                assert_ne!(id_other, id1);
            }
        }
        assert!(
            transpositions > 0,
            "no transpositions found in playouts; harvesting is not exercising revisit identity"
        );
        // alloc never returns a registered id and never repeats.
        let root = Board::from_sfen(Z076).unwrap();
        let a = arena.alloc(&root, true, 1, 1);
        let b2 = arena.alloc(&root, true, 1, 1);
        assert_ne!(a, b2);
        let registered = arena.lookup(&root, true).unwrap();
        assert!(registered != a && registered != b2);
    }

    /// T-4: every legal move of every harvested position round-trips.
    #[test]
    fn move_round_trip_on_harvested_positions() {
        let boards = harvest_all();
        let mut n_moves = 0usize;
        let mut n_drops = 0usize;
        let mut n_promotes = 0usize;
        for b in &boards {
            for mv in legal_moves(b) {
                assert_eq!(PackedMove::encode(mv).decode(), mv);
                n_moves += 1;
                if mv.from.is_none() {
                    n_drops += 1;
                }
                if mv.promote {
                    n_promotes += 1;
                }
            }
        }
        assert!(n_moves > 10_000, "too few moves checked: {n_moves}");
        assert!(
            n_drops > 0 && n_promotes > 0,
            "drops/promotions not covered"
        );
    }

    /// T-5: expansion bookkeeping preserves the prefix invariant.
    #[test]
    fn arena_expansion_prefix_invariant() {
        let root = Board::from_sfen(Z010).unwrap();
        let moves = legal_moves(&root);
        assert!(moves.len() > 4);
        let mut arena = FrontierArena::new();
        let (id, _) = arena.intern(&root, true, 1, 1);
        arena.expand(id, &moves);
        assert_eq!(arena.moves_of(id), moves);
        let child_board = root.apply(moves[0]);
        let (c0, _) = arena.intern(&child_board, false, 1, 1);
        arena.add_child(id, moves[0], c0);
        let child_board1 = root.apply(moves[1]);
        let (c1, _) = arena.intern(&child_board1, false, 1, 1);
        arena.add_child(id, moves[1], c1);
        let children = arena.children(id);
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].mv.decode(), moves[0]);
        assert_eq!(children[0].child, c0);
        assert_eq!(children[1].mv.decode(), moves[1]);
        assert_eq!(children[1].child, c1);
        assert!(boards_equal_full(&arena.board(c0), &child_board));
        assert_eq!(arena.nodes[id as usize].children_len, 2);
        assert_eq!(arena.nodes[id as usize].moves_len as usize, moves.len());
    }

    /// Accessors and flag constants of the API surface.
    #[test]
    fn arena_flags_and_accessors() {
        let root = Board::from_sfen(Z076).unwrap();
        let mut arena = FrontierArena::new();
        assert!(arena.is_empty());
        let (id, created) = arena.intern(&root, true, 3, 4);
        assert!(created && !arena.is_empty());
        assert_eq!(arena.packed(id), PackedBoard::encode(&root));
        let node = arena.nodes[id as usize];
        assert_eq!(node.state(), STATE_UNEXPANDED);
        assert!(node.attacker());
        assert!(!node.history_dependent());
        assert!(!node.estimated());
        assert_eq!((node.pn, node.dn), (3, 4));
        // Flag manipulation round-trips through the accessors.
        let mut n2 = node;
        n2.set_state(STATE_TERMINAL);
        n2.set_history_dependent(true);
        n2.set_estimated(true);
        assert_eq!(n2.state(), STATE_TERMINAL);
        assert!(n2.attacker() && n2.history_dependent() && n2.estimated());
    }

    #[cfg(target_os = "linux")]
    fn rss_bytes() -> usize {
        let statm = std::fs::read_to_string("/proc/self/statm").unwrap();
        let resident_pages: usize = statm.split_whitespace().nth(1).unwrap().parse().unwrap();
        resident_pages * 4096
    }

    #[cfg(target_os = "macos")]
    fn rss_bytes() -> usize {
        #[repr(C, packed(4))]
        struct MachTaskBasicInfo {
            virtual_size: u64,
            resident_size: u64,
            resident_size_max: u64,
            user_time_sec: i32,
            user_time_usec: i32,
            system_time_sec: i32,
            system_time_usec: i32,
            policy: i32,
            suspend_count: i32,
        }
        const MACH_TASK_BASIC_INFO: u32 = 20;
        const MACH_TASK_BASIC_INFO_COUNT: u32 =
            (std::mem::size_of::<MachTaskBasicInfo>() / std::mem::size_of::<u32>()) as u32;
        extern "C" {
            static mach_task_self_: u32;
            fn task_info(
                target_task: u32,
                flavor: u32,
                task_info_out: *mut MachTaskBasicInfo,
                task_info_out_cnt: *mut u32,
            ) -> i32;
        }
        unsafe {
            let mut info: MachTaskBasicInfo = std::mem::zeroed();
            let mut count = MACH_TASK_BASIC_INFO_COUNT;
            let kr = task_info(mach_task_self_, MACH_TASK_BASIC_INFO, &mut info, &mut count);
            assert_eq!(kr, 0, "task_info(MACH_TASK_BASIC_INFO) failed: {kr}");
            let resident = info.resident_size;
            resident as usize
        }
    }

    #[allow(dead_code)]
    #[derive(Clone)]
    enum LegacyNodeState {
        Unexpanded,
        Expanded {
            moves: Vec<Move>,
            children: Vec<(Move, usize)>,
        },
        Terminal,
    }

    #[allow(dead_code)]
    #[derive(Clone)]
    struct LegacyNode {
        board: Board,
        attacker: bool,
        pn: u32,
        dn: u32,
        state: LegacyNodeState,
        history_dependent: bool,
        estimated: bool,
    }

    /// Prerequisite measurement: direct `PackedBoard::decode()` vs SFEN
    /// decode vs `Board::clone()` and `PackedBoard::zobrist_hash()`.
    /// Run with:
    /// `cargo test --release --lib -- --ignored --nocapture decode_speed_comparison`
    #[test]
    #[ignore]
    fn decode_speed_comparison() {
        use std::hint::black_box;

        let mut boards = Vec::new();
        for sfen in [Z010, Z076, Z147, Z027, Z206, Z086] {
            for path in harvest_playouts(sfen, 4, 50) {
                boards.extend(path);
            }
        }
        let packed: Vec<PackedBoard> = boards.iter().map(PackedBoard::encode).collect();
        let rounds = 200usize;
        let total = packed.len() * rounds;

        let t0 = Instant::now();
        let mut acc_direct = 0u64;
        for _ in 0..rounds {
            for p in &packed {
                acc_direct ^= black_box(black_box(p).decode()).hash;
            }
        }
        let direct_ns = t0.elapsed().as_nanos() as f64 / total as f64;

        let t1 = Instant::now();
        let mut acc_sfen = 0u64;
        for _ in 0..rounds {
            for p in &packed {
                acc_sfen ^= black_box(decode_via_sfen(black_box(p))).hash;
            }
        }
        let sfen_ns = t1.elapsed().as_nanos() as f64 / total as f64;

        let t2 = Instant::now();
        let mut acc_clone = 0u64;
        for _ in 0..rounds {
            for b in &boards {
                acc_clone ^= black_box(black_box(b).clone()).hash;
            }
        }
        let clone_ns = t2.elapsed().as_nanos() as f64 / total as f64;

        let t3 = Instant::now();
        let mut acc_hash = 0u64;
        for _ in 0..rounds {
            for p in &packed {
                acc_hash ^= black_box(black_box(p).zobrist_hash());
            }
        }
        let hash_ns = t3.elapsed().as_nanos() as f64 / total as f64;

        assert_eq!(acc_direct, acc_sfen);
        assert_eq!(acc_direct, acc_clone);
        assert_eq!(acc_direct, acc_hash);
        println!(
            "DECODE_SPEED n={total} direct_ns={direct_ns:.1} sfen_ns={sfen_ns:.1} clone_ns={clone_ns:.1} zobrist_ns={hash_ns:.1} speedup_vs_sfen={:.2}x",
            sfen_ns / direct_ns
        );
    }

    /// Memory comparison at 500k distinct registered nodes INCLUDING
    /// `index`, `moves`, and `edges` (macOS & Linux compatible).
    /// Run with:
    /// `cargo test --release --lib -- --ignored --nocapture memory_500k_nodes --test-threads=1`
    #[test]
    #[ignore]
    fn memory_500k_nodes() {
        let template = Board::from_sfen(Z076).unwrap();
        let sample_moves = legal_moves(&template);
        let n = 500_000usize;
        let expand_every = 4usize; // 25% expanded (typical df-pn frontier ratio)
        let n_edges = sample_moves.len().min(8);

        let base = rss_bytes();
        let mut arena = FrontierArena::new();
        for i in 0..n {
            // Distinct packed board per node so every entry registers in `index`.
            let mut packed = PackedBoard::encode(&template);
            packed.0[7] ^= (i as u64) << 28; // spare high bits [28..64), disjoint from hand_white/turn
            let id = arena.alloc_packed(packed, true, 1, 1, STATE_UNEXPANDED, false, true);
            arena.register_packed(packed, true, id);
            if i % expand_every == 0 {
                arena.expand(id, &sample_moves[..n_edges]);
                for &mv in &sample_moves[..n_edges.min(4)] {
                    arena.add_child(id, mv, id);
                }
            }
        }
        let arena_rss = rss_bytes().saturating_sub(base);
        let arena_index_len = arena.index_len;
        let arena_index_slots = arena.index_slots.len();
        let arena_moves_len = arena.moves.len();
        let arena_edges_len = arena.edges.len();
        assert_eq!(arena.len(), n);
        assert_eq!(arena_index_len, n);
        drop(arena);

        let mut legacy_nodes: Vec<LegacyNode> = Vec::new();
        let mut legacy_index: Map<u64, usize> = Map::new();
        for i in 0..n {
            let mut b = template.clone();
            b.hash ^= i as u64;
            let state = if i % expand_every == 0 {
                let mvs = sample_moves[..n_edges].to_vec();
                let ch = sample_moves[..n_edges.min(4)]
                    .iter()
                    .map(|&mv| (mv, i))
                    .collect();
                LegacyNodeState::Expanded {
                    moves: mvs,
                    children: ch,
                }
            } else {
                LegacyNodeState::Unexpanded
            };
            legacy_nodes.push(LegacyNode {
                board: b,
                attacker: true,
                pn: 1,
                dn: 1,
                state,
                history_dependent: false,
                estimated: true,
            });
            legacy_index.insert(i as u64, i);
        }
        let legacy_rss = rss_bytes().saturating_sub(base);
        assert_eq!(legacy_nodes.len(), n);
        assert_eq!(legacy_index.len(), n);
        println!(
            "MEM_FULL n={n} arena_rss_mb={:.1} legacy_rss_mb={:.1} reduction={:.2}x (index_slots={arena_index_slots} arena_moves={arena_moves_len} arena_edges={arena_edges_len} size_of: ArenaNode={}, LegacyNode={})",
            arena_rss as f64 / (1024.0 * 1024.0),
            legacy_rss as f64 / (1024.0 * 1024.0),
            legacy_rss as f64 / arena_rss.max(1) as f64,
            std::mem::size_of::<ArenaNode>(),
            std::mem::size_of::<LegacyNode>()
        );
    }

    #[test]
    fn interleaved_add_child_does_not_corrupt_sibling_edges() {
        let b1 = Board::from_sfen("8k/9/7G1/9/9/9/9/9/K7R b - 1").unwrap();
        let b2 = Board::from_sfen("8k/9/7G1/9/9/9/9/9/K7R b G 1").unwrap();
        let m1a = Move::from_usi("2c1b").unwrap();
        let m1b = Move::from_usi("2c2b").unwrap();
        let m2a = Move::from_usi("G*1b").unwrap();
        let m2b = Move::from_usi("2c1b").unwrap();

        let mut arena = FrontierArena::new();
        let p1 = arena.alloc(&b1, true, 1, 1);
        let p2 = arena.alloc(&b2, true, 1, 1);
        let c1a = arena.alloc(&b1, false, 1, 1);
        let c1b = arena.alloc(&b1, false, 1, 1);
        let c2a = arena.alloc(&b2, false, 1, 1);
        let c2b = arena.alloc(&b2, false, 1, 1);

        arena.expand(p1, &[m1a, m1b]);
        arena.expand(p2, &[m2a, m2b]);

        // Interleave add_child across p1 and p2.
        arena.add_child(p1, m1a, c1a);
        arena.add_child(p2, m2a, c2a);
        arena.add_child(p1, m1b, c1b);
        arena.add_child(p2, m2b, c2b);

        let p1_children: Vec<NodeId> = arena.children(p1).iter().map(|e| e.child).collect();
        let p2_children: Vec<NodeId> = arena.children(p2).iter().map(|e| e.child).collect();
        assert_eq!(p1_children, vec![c1a, c1b]);
        assert_eq!(p2_children, vec![c2a, c2b]);
    }
}
