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
pub(crate) struct FrontierHints {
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
        let Some(w) = self.last[attacker as usize] else {
            return false;
        };
        // Same coloured piece and endpoints preserve promotion-zone and
        // mandatory-promotion legality of the originally generated move.
        if w.piece.color != board.turn
            || board.squares[w.from as usize] != Some(w.piece)
            || board.squares[w.mv.to as usize]
                .is_some_and(|p| p.color == board.turn || p.kind == PieceKind::King)
            || !piece_attacks_square(board, w.from, w.piece, w.mv.to)
        {
            return false;
        }
        let next = board.apply(w.mv);
        let legal =
            !in_check(&next, board.turn) && (!attacker || in_check(&next, board.turn.opp()));
        self.hits += u64::from(legal);
        legal
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movegen::{checking_moves, legal_moves};

    // Transfer real moves between sibling positions, including those where
    // the same square has different occupancy or a slider's ray is blocked.
    #[test]
    fn sibling_witnesses_match_independent_legal_move_list() {
        let mut accepted = [0; 2];
        let mut rejected = [0; 2];
        for row in include_str!("../../bench/problems_core.tsv").lines() {
            let root = Board::from_sfen(row.split('\t').nth(2).unwrap()).unwrap();
            let defences: Vec<_> = checking_moves(&root)
                .iter()
                .take(12)
                .map(|&m| root.apply(m))
                .collect();
            let attacks: Vec<_> = defences
                .iter()
                .flat_map(|b| legal_moves(b).into_iter().take(4).map(|m| b.apply(m)))
                .collect();
            for (attacker, positions) in [(false, defences), (true, attacks)] {
                let lists: Vec<_> = positions
                    .iter()
                    .map(|b| {
                        legal_moves(b)
                            .into_iter()
                            .filter(|&m| !attacker || in_check(&b.apply(m), b.turn.opp()))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                for (src, source_moves) in positions.iter().zip(&lists) {
                    for mv in source_moves.iter().filter(|m| m.from.is_some()) {
                        let mut hints = FrontierHints::default();
                        hints.remember(src, attacker, std::slice::from_ref(mv));
                        for (dst, legal) in positions.iter().zip(&lists) {
                            if src == dst {
                                continue;
                            }
                            let hit = hints.has_witness(dst, attacker);
                            // A different source piece can make the same move legally,
                            // but is deliberately outside this predictor's domain.
                            let from = mv.from.unwrap() as usize;
                            assert_eq!(
                                hit,
                                src.squares[from] == dst.squares[from] && legal.contains(mv)
                            );
                            if hit {
                                accepted[attacker as usize] += 1;
                            } else {
                                rejected[attacker as usize] += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(accepted.into_iter().chain(rejected).all(|n| n > 0));
    }

    #[cfg(feature = "research-frontier-witness")]
    #[test]
    fn frontier_hits_and_full_certificate_on_same_position() {
        use crate::dfpn::{DfpnResult, DfpnSolver};
        use crate::proof::{build_proof_with_budget, check_proof};
        let sfen = include_str!("../../bench/problems_smoke.tsv")
            .lines()
            .next()
            .unwrap()
            .split('\t')
            .nth(2)
            .unwrap();
        let board = Board::from_sfen(sfen).unwrap();
        let mut engine = DfpnSolver::new(100);
        // Frontier hints are consulted only by the legacy engine's
        // `estimate()`; the TT engine (the default since PR #57) never
        // touches them, so pin the engine this feature integrates with.
        engine.set_use_tt_engine(false);
        engine.set_proof_only(true);
        assert!(matches!(engine.solve(&board), DfpnResult::Mate { .. }));
        assert!(engine.estimate_movegen_counts().1 > 0);
        let bound = engine.last_proven_upper_bound().unwrap();
        let proof = build_proof_with_budget(&board, bound, 100_000).unwrap();
        assert!(check_proof(&board, &proof));
    }
}
