//! A remembered board move is only a suggestion for proving non-emptiness.
//! Never use a miss to conclude mate or infer a proof from the source node.
use crate::board::{Board, Move, Square};
use crate::movegen::{in_check, piece_attacks_square};
use crate::piece::{Piece, PieceKind};

#[derive(Clone, Copy)]
struct Witness {
    piece: Piece,
    from: Square,
    mv: Move,
}

#[derive(Default)]
pub(super) struct FrontierHints {
    last: [Option<Witness>; 2],
    pub hits: u64,
    pub generated: u64,
}

impl FrontierHints {
    pub fn remember(&mut self, board: &Board, attacker: bool, moves: &[Move]) {
        if let Some((&mv, from)) = moves.iter().find_map(|mv| Some((mv, mv.from?))) {
            self.last[attacker as usize] = Some(Witness {
                piece: board.squares[from as usize].unwrap(),
                from,
                mv,
            });
        }
    }

    pub fn has_witness(&mut self, board: &Board, attacker: bool) -> bool {
        let Some(w) = self.last[attacker as usize] else { return false };
        // Same coloured piece and endpoints preserve promotion-zone and
        // mandatory-promotion legality of the originally generated move.
        if w.piece.color != board.turn
            || board.squares[w.from as usize] != Some(w.piece)
            || board.squares[w.mv.to as usize].is_some_and(|p| p.color == board.turn || p.kind == PieceKind::King)
            || !piece_attacks_square(board, w.from, w.piece, w.mv.to)
        {
            return false;
        }
        let next = board.apply(w.mv);
        let legal = !in_check(&next, board.turn) && (!attacker || in_check(&next, board.turn.opp()));
        self.hits += u64::from(legal);
        legal
    }
}
