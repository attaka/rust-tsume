use crate::board::{file_of, make_sq, rank_of, Board, Move, Square};
use crate::movegen::{attackers_of, is_mated, legal_moves};
use crate::piece::{Color, HandKind, Piece, PieceKind};
use crate::proof::{ProofDag, ProofDagNode, ProofId};

/// Maximum number of board squares in a partial-board footprint.
pub const MAX_MASK_POPCOUNT: u32 = 48;
/// Maximum number of occupied pieces stored inside a `ProofLemma`.
pub const MAX_LEMMA_PIECES: usize = 36;
/// Standard maximum piece counts per `HandKind::ALL` (`[P, L, N, S, G, B, R]`).
pub const MAX_HAND: [u8; 7] = [18, 4, 4, 4, 4, 2, 2];

const KING_NEIGHBORS: [u128; 81] = build_king_neighbors();

const fn build_king_neighbors() -> [u128; 81] {
    let mut table = [0u128; 81];
    let mut sq = 0usize;
    while sq < 81 {
        let f = (sq % 9) as i32;
        let r = (sq / 9) as i32;
        let mut mask = 0u128;
        let mut df = -1;
        while df <= 1 {
            let mut dr = -1;
            while dr <= 1 {
                if df != 0 || dr != 0 {
                    let nf = f + df;
                    let nr = r + dr;
                    if nf >= 0 && nf < 9 && nr >= 0 && nr < 9 {
                        let nsq = (nr * 9 + nf) as usize;
                        mask |= 1u128 << nsq;
                    }
                }
                dr += 1;
            }
            df += 1;
        }
        table[sq] = mask;
        sq += 1;
    }
    table
}

#[inline]
pub fn sq_bit(sq: Square) -> u128 {
    1u128 << sq
}

#[inline]
pub fn between_bb(a: Square, b: Square) -> u128 {
    let fa = file_of(a);
    let ra = rank_of(a);
    let fb = file_of(b);
    let rb = rank_of(b);
    let df = fb - fa;
    let dr = rb - ra;
    if !(df == 0 || dr == 0 || df.abs() == dr.abs()) {
        return 0;
    }
    let sf = df.signum();
    let sr = dr.signum();
    let mut f = fa + sf;
    let mut r = ra + sr;
    let mut mask = 0u128;
    while f != fb || r != rb {
        if let Some(sq) = make_sq(f, r) {
            mask |= sq_bit(sq);
        }
        f += sf;
        r += sr;
    }
    mask
}

#[inline]
pub fn hand_geq_arr(a: &[u8; 7], b: &[u8; 7]) -> bool {
    a[0] >= b[0]
        && a[1] >= b[1]
        && a[2] >= b[2]
        && a[3] >= b[3]
        && a[4] >= b[4]
        && a[5] >= b[5]
        && a[6] >= b[6]
}

#[inline]
pub fn merge_proof_hand(a: [u8; 7], b: [u8; 7]) -> [u8; 7] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
        a[4].max(b[4]),
        a[5].max(b[5]),
        a[6].max(b[6]),
    ]
}

#[inline]
pub fn intersect_max_and_hand(a: [u8; 7], b: [u8; 7]) -> [u8; 7] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
        a[4].min(b[4]),
        a[5].min(b[5]),
        a[6].min(b[6]),
    ]
}

#[inline]
pub fn pawn_files_mask(board: &Board, color: Color) -> u16 {
    let mut occ = board.occ(color);
    let mut mask = 0u16;
    while occ != 0 {
        let sq = occ.trailing_zeros() as Square;
        occ &= occ - 1;
        if let Some(p) = board.squares[sq as usize] {
            if p.kind == PieceKind::Pawn {
                mask |= 1u16 << (file_of(sq) as u32);
            }
        }
    }
    mask
}

/// Pure bitboard check: does `piece` of `piece.color` on `from` attack `target`
/// under occupancy `occ`? Used with `occ ^ sq_bit(ksq)` for X-ray/pin masks.
fn piece_attacks_sq_with_occ(from: Square, piece: Piece, target: Square, occ: u128) -> bool {
    if from == target {
        return false;
    }
    let ff = file_of(from);
    let rf = rank_of(from);
    let ft = file_of(target);
    let rt = rank_of(target);
    let df = ft - ff;
    let dr = rt - rf;
    let fwd = piece.color.forward();

    match piece.kind {
        PieceKind::Pawn => df == 0 && dr == fwd,
        PieceKind::Knight => df.abs() == 1 && dr == 2 * fwd,
        PieceKind::Silver => {
            (df.abs() == 1 && dr == fwd) || (df == 0 && dr == fwd) || (df.abs() == 1 && dr == -fwd)
        }
        PieceKind::Gold
        | PieceKind::Tokin
        | PieceKind::PromotedLance
        | PieceKind::PromotedKnight
        | PieceKind::PromotedSilver => {
            (df.abs() <= 1 && dr == fwd) || (df.abs() == 1 && dr == 0) || (df == 0 && dr == -fwd)
        }
        PieceKind::King => df.abs() <= 1 && dr.abs() <= 1,
        PieceKind::Lance => df == 0 && dr.signum() == fwd && (between_bb(from, target) & occ) == 0,
        PieceKind::Bishop => df.abs() == dr.abs() && (between_bb(from, target) & occ) == 0,
        PieceKind::Rook => (df == 0 || dr == 0) && (between_bb(from, target) & occ) == 0,
        PieceKind::Horse => {
            (df.abs() <= 1 && dr.abs() <= 1)
                || (df.abs() == dr.abs() && (between_bb(from, target) & occ) == 0)
        }
        PieceKind::Dragon => {
            (df.abs() <= 1 && dr.abs() <= 1)
                || ((df == 0 || dr == 0) && (between_bb(from, target) & occ) == 0)
        }
    }
}

fn find_attacker_without_sq(
    board: &Board,
    target: Square,
    by: Color,
    ignored_sq: Square,
) -> Option<Square> {
    let occ = board.occ_all() & !sq_bit(ignored_sq);
    let mut pieces = board.occ(by) & !sq_bit(ignored_sq);
    while pieces != 0 {
        let sq = pieces.trailing_zeros() as Square;
        pieces &= pieces - 1;
        if let Some(p) = board.squares[sq as usize] {
            if piece_attacks_sq_with_occ(sq, p, target, occ) {
                return Some(sq);
            }
        }
    }
    None
}

#[inline]
fn ray_to_first_blocker(sq: Square, df: i32, dr: i32, occ: u128) -> u128 {
    let mut f = file_of(sq) + df;
    let mut r = rank_of(sq) + dr;
    let mut mask = 0u128;
    while let Some(nsq) = make_sq(f, r) {
        let b = sq_bit(nsq);
        mask |= b;
        if (occ & b) != 0 {
            break;
        }
        f += df;
        r += dr;
    }
    mask
}

/// Mask of all squares from which a defender piece on board could legally reach `sq`.
pub fn defender_ray_mask(board: &Board, sq: Square, defender: Color) -> u128 {
    let occ = board.occ_all();
    let mut mask = sq_bit(sq) | KING_NEIGHBORS[sq as usize];

    // Defender knight jumps forward `2 * defender.forward()` to `sq`, so its source is `-2 * fwd`.
    let kf = file_of(sq);
    let kr = rank_of(sq) - 2 * defender.forward();
    for df in [-1, 1] {
        if let Some(ksq) = make_sq(kf + df, kr) {
            mask |= sq_bit(ksq);
        }
    }

    const DIRS: [(i32, i32); 8] = [
        (0, -1),
        (0, 1),
        (-1, 0),
        (1, 0),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];
    for (df, dr) in DIRS {
        mask |= ray_to_first_blocker(sq, df, dr, occ);
    }
    mask
}

/// Mask explaining why defender king cannot move to `sq` (occupied by defender piece or attacked by attacker).
pub fn escape_block_mask(board: &Board, sq: Square, ksq: Square, attacker: Color) -> u128 {
    let defender = attacker.opp();
    if board.squares[sq as usize].is_some_and(|p| p.color == defender) {
        return sq_bit(sq);
    }
    if let Some(att_sq) = find_attacker_without_sq(board, sq, attacker, ksq) {
        return sq_bit(sq) | sq_bit(att_sq) | between_bb(att_sq, sq);
    }
    sq_bit(sq) | KING_NEIGHBORS[sq as usize]
}

/// Closure mask at an AND node (defender in check), including checker rays, king escape blocks,
/// defender reachability rays, and pin-ray soundness.
pub fn and_node_closure_mask(board: &Board, attacker: Color, escaped_to_bb: u128) -> u128 {
    let defender = attacker.opp();
    let Some(ksq) = board.king_sq(defender) else {
        return 0;
    };
    let occ = board.occ_all();
    let mut mask = sq_bit(ksq);

    let checkers = attackers_of(board, ksq, attacker);
    for &csq in &checkers {
        mask |= sq_bit(csq) | between_bb(ksq, csq);
    }

    let mut around = KING_NEIGHBORS[ksq as usize];
    while around != 0 {
        let sq = around.trailing_zeros() as Square;
        around &= around - 1;
        if (escaped_to_bb & sq_bit(sq)) == 0 {
            mask |= escape_block_mask(board, sq, ksq, attacker);
        } else {
            mask |= sq_bit(sq);
        }
    }

    if checkers.len() == 1 {
        let csq = checkers[0];
        mask |= defender_ray_mask(board, csq, defender);
        let mut between = between_bb(ksq, csq);
        while between != 0 {
            let bsq = between.trailing_zeros() as Square;
            between &= between - 1;
            mask |= defender_ray_mask(board, bsq, defender);
        }
    }

    // Pin soundness: if a single defender piece shields an attacker slider along a ray from `ksq`,
    // keep the entire ray through the pinner in `mask` so that piece remains pinned.
    const DIRS: [(i32, i32); 8] = [
        (0, -1),
        (0, 1),
        (-1, 0),
        (1, 0),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];
    let kf = file_of(ksq);
    let kr = rank_of(ksq);
    for (df, dr) in DIRS {
        let mut f = kf + df;
        let mut r = kr + dr;
        let mut first_def: Option<Square> = None;
        while let Some(nsq) = make_sq(f, r) {
            if let Some(p) = board.squares[nsq as usize] {
                if first_def.is_none() {
                    if p.color == defender {
                        first_def = Some(nsq);
                    } else {
                        break;
                    }
                } else {
                    if p.color == attacker {
                        if let Some(dsq) = first_def {
                            if piece_attacks_sq_with_occ(nsq, p, ksq, occ & !sq_bit(dsq)) {
                                mask |= between_bb(ksq, nsq) | sq_bit(nsq);
                            }
                        }
                    }
                    break;
                }
            }
            f += df;
            r += dr;
        }
    }

    mask
}

/// Record defender drop-interposition constraints (hand == 0 caps and nifu pawn-file requirements).
pub fn record_interposition_constraints(
    board: &Board,
    attacker: Color,
    max_and_hand: &mut [u8; 7],
    req_and_pawn_files: &mut u16,
) {
    let defender = attacker.opp();
    let Some(ksq) = board.king_sq(defender) else {
        return;
    };
    let checkers = attackers_of(board, ksq, attacker);
    if checkers.len() != 1 {
        return;
    }
    let csq = checkers[0];
    let between = between_bb(ksq, csq);
    if between == 0 {
        return;
    }

    let def_hand = board.hand(defender);
    let def_pfiles = pawn_files_mask(board, defender);
    let dead_pawn_rank = if defender == Color::Black { 0 } else { 8 };

    for (k, &hk) in HandKind::ALL.iter().enumerate() {
        match hk {
            HandKind::Pawn => {
                let mut b = between;
                let mut any_legal_drop = false;
                let mut nifu_blocked_files = 0u16;
                while b != 0 {
                    let bsq = b.trailing_zeros() as Square;
                    b &= b - 1;
                    let r = rank_of(bsq);
                    if r == dead_pawn_rank {
                        continue;
                    }
                    let fbit = 1u16 << (file_of(bsq) as u32);
                    if (def_pfiles & fbit) == 0 {
                        any_legal_drop = true;
                    } else {
                        nifu_blocked_files |= fbit;
                    }
                }
                // Record every nifu-blocked file even when another square
                // allowed a legal drop: removing that pawn in a matched
                // position would expose an unproven pawn interposition.
                *req_and_pawn_files |= nifu_blocked_files;
                if !any_legal_drop {
                    continue;
                }
            }
            HandKind::Lance => {
                let mut b = between;
                let mut ok = false;
                while b != 0 {
                    let bsq = b.trailing_zeros() as Square;
                    b &= b - 1;
                    if rank_of(bsq) != dead_pawn_rank {
                        ok = true;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
            }
            HandKind::Knight => {
                let mut b = between;
                let mut ok = false;
                while b != 0 {
                    let bsq = b.trailing_zeros() as Square;
                    b &= b - 1;
                    let r = rank_of(bsq);
                    let rank_ok = if defender == Color::Black {
                        r >= 2
                    } else {
                        r <= 6
                    };
                    if rank_ok {
                        ok = true;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
            }
            _ => {}
        }

        if def_hand[k] == 0 {
            max_and_hand[k] = 0;
        }
    }
}

#[inline]
pub fn proof_hand_before_or_move(
    board_before: &Board,
    mv: Move,
    child_proof_hand: [u8; 7],
) -> [u8; 7] {
    let mut h = child_proof_hand;
    if let Some(dk) = mv.drop_kind {
        if let Some(hk) = dk.as_hand_kind() {
            let k = hk as usize;
            h[k] = h[k].saturating_add(1).min(MAX_HAND[k]);
        }
    } else if let Some(cap) = board_before.squares[mv.to as usize] {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let k = hk as usize;
            h[k] = h[k].saturating_sub(1);
        }
    }
    h
}

#[inline]
pub fn adjust_max_and_hand_before_and_move(
    board_before: &Board,
    mv: Move,
    max_and_hand: &mut [u8; 7],
) -> bool {
    if let Some(dk) = mv.drop_kind {
        if let Some(hk) = dk.as_hand_kind() {
            let k = hk as usize;
            if max_and_hand[k] < MAX_HAND[k] {
                max_and_hand[k] += 1;
            }
        }
    } else if let Some(cap) = board_before.squares[mv.to as usize] {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let k = hk as usize;
            if max_and_hand[k] == 0 {
                return false;
            }
            max_and_hand[k] -= 1;
        }
    }
    true
}

/// Partial-board mate proof dependency descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Footprint {
    pub mask: u128,
    pub no_or_pawn_files: u16,
    pub req_and_pawn_files: u16,
    pub proof_hand: [u8; 7],
    pub max_and_hand: [u8; 7],
    pub valid: bool,
}

impl Footprint {
    #[inline]
    pub fn invalid() -> Self {
        Self {
            mask: 0,
            no_or_pawn_files: 0,
            req_and_pawn_files: 0,
            proof_hand: [0u8; 7],
            max_and_hand: MAX_HAND,
            valid: false,
        }
    }

    /// Bind this footprint to exact pieces on `board` to form a matchable `ProofLemma`.
    pub fn bind(self, board: &Board, attacker: Color, best_mv: Option<Move>) -> Option<ProofLemma> {
        if !self.valid || board.turn != attacker || board.king_sq(attacker).is_some() {
            return None;
        }
        let best_mv = best_mv?;
        if best_mv.drop_kind == Some(PieceKind::Pawn) {
            return None;
        }
        let mask_pop = self.mask.count_ones();
        if mask_pop > MAX_MASK_POPCOUNT {
            return None;
        }
        let occ_masked = board.occ_all() & self.mask;
        let num_pieces = occ_masked.count_ones() as usize;
        if num_pieces > MAX_LEMMA_PIECES {
            return None;
        }
        let mut sqs = [0u8; MAX_LEMMA_PIECES];
        let mut pcs = [None; MAX_LEMMA_PIECES];
        let mut bb = occ_masked;
        let mut idx = 0usize;
        while bb != 0 {
            let sq = bb.trailing_zeros() as Square;
            bb &= bb - 1;
            sqs[idx] = sq;
            pcs[idx] = board.squares[sq as usize];
            idx += 1;
        }
        Some(ProofLemma {
            mask: self.mask,
            occ_masked,
            proof_hand: self.proof_hand,
            max_and_hand: self.max_and_hand,
            no_or_pawn_files: self.no_or_pawn_files,
            req_and_pawn_files: self.req_and_pawn_files,
            best_mv,
            num_pieces: num_pieces as u8,
            mask_popcount: mask_pop as u8,
            hit_count: 0,
            sqs,
            pcs,
        })
    }
}

/// Compute exact footprint at a mated AND-node leaf (no legal evasions).
pub fn compute_checkmate_leaf_footprint(board: &Board, attacker: Color) -> Footprint {
    if board.turn != attacker.opp() || board.king_sq(attacker).is_some() || !is_mated(board) {
        return Footprint::invalid();
    }
    let mask = and_node_closure_mask(board, attacker, 0);
    if mask.count_ones() > MAX_MASK_POPCOUNT
        || (board.occ_all() & mask).count_ones() as usize > MAX_LEMMA_PIECES
    {
        return Footprint::invalid();
    }
    let mut max_and_hand = MAX_HAND;
    let mut req_and_pawn_files = 0u16;
    record_interposition_constraints(board, attacker, &mut max_and_hand, &mut req_and_pawn_files);
    Footprint {
        mask,
        no_or_pawn_files: 0,
        req_and_pawn_files,
        proof_hand: [0u8; 7],
        max_and_hand,
        valid: true,
    }
}

/// Backpropagate footprint across one attacker check move at an OR node.
pub fn backprop_or_footprint(
    board_before: &Board,
    attacker: Color,
    mv: Move,
    child_fp: Footprint,
) -> Footprint {
    if !child_fp.valid || board_before.turn != attacker || board_before.king_sq(attacker).is_some()
    {
        return Footprint::invalid();
    }
    if mv.drop_kind == Some(PieceKind::Pawn) {
        return Footprint::invalid();
    }
    let mut mask = child_fp.mask | sq_bit(mv.to);
    if let Some(from) = mv.from {
        mask |= sq_bit(from) | between_bb(from, mv.to);
    }
    if mask.count_ones() > MAX_MASK_POPCOUNT
        || (board_before.occ_all() & mask).count_ones() as usize > MAX_LEMMA_PIECES
    {
        return Footprint::invalid();
    }
    Footprint {
        mask,
        no_or_pawn_files: child_fp.no_or_pawn_files,
        req_and_pawn_files: child_fp.req_and_pawn_files,
        proof_hand: proof_hand_before_or_move(board_before, mv, child_fp.proof_hand),
        max_and_hand: child_fp.max_and_hand,
        valid: true,
    }
}

/// Extract a sound partial-board `Footprint` from a verified `ProofDag`.
pub fn extract_footprint_from_dag(
    board: &Board,
    dag: &ProofDag,
    id: ProofId,
    attacker: Color,
    budget: &mut usize,
) -> Footprint {
    let mut visiting = Vec::new();
    extract_footprint_from_dag_rec(board, dag, id, attacker, budget, &mut visiting)
}

fn extract_footprint_from_dag_rec(
    board: &Board,
    dag: &ProofDag,
    id: ProofId,
    attacker: Color,
    budget: &mut usize,
    visiting: &mut Vec<ProofId>,
) -> Footprint {
    if *budget == 0 || board.king_sq(attacker).is_some() {
        return Footprint::invalid();
    }
    let Some(node) = dag.nodes.get(id.0 as usize) else {
        return Footprint::invalid();
    };
    if visiting.contains(&id) {
        return Footprint::invalid();
    }
    *budget -= 1;
    visiting.push(id);

    let res = match node {
        ProofDagNode::Mated => compute_checkmate_leaf_footprint(board, attacker),
        ProofDagNode::Attack { mv, child } => {
            if board.turn != attacker || mv.drop_kind == Some(PieceKind::Pawn) {
                visiting.pop();
                return Footprint::invalid();
            }
            let mut next = board.clone();
            let undo = next.make_move(*mv);
            let child_fp =
                extract_footprint_from_dag_rec(&next, dag, *child, attacker, budget, visiting);
            next.unmake_move(*mv, undo);
            backprop_or_footprint(board, attacker, *mv, child_fp)
        }
        ProofDagNode::Defend { replies } => {
            if board.turn != attacker.opp() {
                visiting.pop();
                return Footprint::invalid();
            }
            let legal = legal_moves(board);
            if legal.is_empty() {
                visiting.pop();
                return compute_checkmate_leaf_footprint(board, attacker);
            }

            let mut escaped_to_bb = 0u128;
            let mut merged_mask = 0u128;
            let mut merged_no_or_pfiles = 0u16;
            let mut merged_req_and_pfiles = 0u16;
            let mut merged_hand = [0u8; 7];
            let mut merged_max_and_hand = MAX_HAND;

            let mut work = board.clone();
            for mv in legal {
                let Some(&(_, child_id)) = replies.iter().find(|&&(rm, _)| rm == mv) else {
                    visiting.pop();
                    return Footprint::invalid();
                };
                if let Some(from) = mv.from {
                    if board.squares[from as usize].is_some_and(|p| p.kind == PieceKind::King) {
                        escaped_to_bb |= sq_bit(mv.to);
                    }
                }
                let undo = work.make_move(mv);
                let mut child_fp = extract_footprint_from_dag_rec(
                    &work, dag, child_id, attacker, budget, visiting,
                );
                work.unmake_move(mv, undo);

                if !child_fp.valid {
                    visiting.pop();
                    return Footprint::invalid();
                }
                if !adjust_max_and_hand_before_and_move(board, mv, &mut child_fp.max_and_hand) {
                    visiting.pop();
                    return Footprint::invalid();
                }
                if mv.drop_kind == Some(PieceKind::Pawn) {
                    child_fp.req_and_pawn_files &= !(1u16 << (file_of(mv.to) as u32));
                }

                merged_mask |= child_fp.mask | sq_bit(mv.to);
                if let Some(from) = mv.from {
                    merged_mask |= sq_bit(from) | between_bb(from, mv.to);
                }
                merged_no_or_pfiles |= child_fp.no_or_pawn_files;
                merged_req_and_pfiles |= child_fp.req_and_pawn_files;
                merged_hand = merge_proof_hand(merged_hand, child_fp.proof_hand);
                merged_max_and_hand =
                    intersect_max_and_hand(merged_max_and_hand, child_fp.max_and_hand);

                if merged_mask.count_ones() > MAX_MASK_POPCOUNT {
                    visiting.pop();
                    return Footprint::invalid();
                }
            }

            record_interposition_constraints(
                board,
                attacker,
                &mut merged_max_and_hand,
                &mut merged_req_and_pfiles,
            );
            merged_mask |= and_node_closure_mask(board, attacker, escaped_to_bb);
            let valid = merged_mask.count_ones() <= MAX_MASK_POPCOUNT
                && (board.occ_all() & merged_mask).count_ones() as usize <= MAX_LEMMA_PIECES;
            Footprint {
                mask: merged_mask,
                no_or_pawn_files: merged_no_or_pfiles,
                req_and_pawn_files: merged_req_and_pfiles,
                proof_hand: merged_hand,
                max_and_hand: merged_max_and_hand,
                valid,
            }
        }
    };
    visiting.pop();
    res
}

/// Stored partial-board mate lemma bound to exact pieces on `mask`.
#[derive(Debug, Clone, Copy)]
pub struct ProofLemma {
    pub mask: u128,
    pub occ_masked: u128,
    pub proof_hand: [u8; 7],
    pub max_and_hand: [u8; 7],
    pub no_or_pawn_files: u16,
    pub req_and_pawn_files: u16,
    pub best_mv: Move,
    pub num_pieces: u8,
    pub mask_popcount: u8,
    pub hit_count: u32,
    pub sqs: [u8; MAX_LEMMA_PIECES],
    pub pcs: [Option<Piece>; MAX_LEMMA_PIECES],
}

impl ProofLemma {
    #[inline]
    pub fn matches(&self, board: &Board, attacker: Color) -> bool {
        if board.turn != attacker || board.king_sq(attacker).is_some() {
            return false;
        }
        let cur_atk = board.hand(attacker);
        let cur_def = board.hand(attacker.opp());
        if !hand_geq_arr(cur_atk, &self.proof_hand) || !hand_geq_arr(&self.max_and_hand, cur_def) {
            return false;
        }
        if (board.occ_all() & self.mask) != self.occ_masked {
            return false;
        }
        if self.no_or_pawn_files != 0
            && (pawn_files_mask(board, attacker) & self.no_or_pawn_files) != 0
        {
            return false;
        }
        if self.req_and_pawn_files != 0
            && (pawn_files_mask(board, attacker.opp()) & self.req_and_pawn_files)
                != self.req_and_pawn_files
        {
            return false;
        }
        for i in 0..self.num_pieces as usize {
            if board.squares[self.sqs[i] as usize] != self.pcs[i] {
                return false;
            }
        }
        true
    }
}

const MAX_LEMMAS_PER_BUCKET: usize = 32;

#[derive(Clone, Default)]
struct LemmaBucket {
    items: Vec<ProofLemma>,
    next_slot: usize,
}

/// Bucketed by `(attacker_color, defender_king_sq)` partial-board proof cache.
#[derive(Clone)]
pub struct LemmaTable {
    buckets: Vec<LemmaBucket>,
    pub stores: u64,
    pub hits: u64,
}

impl Default for LemmaTable {
    fn default() -> Self {
        Self::new()
    }
}

impl LemmaTable {
    pub fn new() -> Self {
        Self {
            buckets: vec![LemmaBucket::default(); 2 * 81],
            stores: 0,
            hits: 0,
        }
    }

    pub fn clear(&mut self) {
        for b in &mut self.buckets {
            b.items.clear();
            b.next_slot = 0;
        }
        self.stores = 0;
        self.hits = 0;
    }

    #[inline]
    fn bucket_idx(attacker: Color, ksq: Square) -> usize {
        (attacker as usize) * 81 + (ksq as usize)
    }

    pub fn lookup(&mut self, board: &Board, attacker: Color) -> Option<&ProofLemma> {
        let idx = self.find_match_idx(board, attacker)?;
        let ksq = board.king_sq(attacker.opp())?;
        let bucket = &mut self.buckets[Self::bucket_idx(attacker, ksq)];
        bucket.items[idx].hit_count = bucket.items[idx].hit_count.saturating_add(1);
        self.hits += 1;
        Some(&bucket.items[idx])
    }

    pub fn lookup_fp(&self, board: &Board, attacker: Color) -> Option<Footprint> {
        let idx = self.find_match_idx(board, attacker)?;
        let ksq = board.king_sq(attacker.opp())?;
        let lemma = &self.buckets[Self::bucket_idx(attacker, ksq)].items[idx];
        Some(Footprint {
            mask: lemma.mask,
            no_or_pawn_files: lemma.no_or_pawn_files,
            req_and_pawn_files: lemma.req_and_pawn_files,
            proof_hand: lemma.proof_hand,
            max_and_hand: lemma.max_and_hand,
            valid: true,
        })
    }

    fn find_match_idx(&self, board: &Board, attacker: Color) -> Option<usize> {
        if board.turn != attacker || board.king_sq(attacker).is_some() {
            return None;
        }
        let ksq = board.king_sq(attacker.opp())?;
        let bucket = &self.buckets[Self::bucket_idx(attacker, ksq)];
        if bucket.items.is_empty() {
            return None;
        }

        let cur_atk = board.hand(attacker);
        let cur_def = board.hand(attacker.opp());
        let occ = board.occ_all();
        let mut pfiles_loaded = false;
        let mut or_pfiles = 0u16;
        let mut and_pfiles = 0u16;

        for (i, lemma) in bucket.items.iter().enumerate() {
            if !hand_geq_arr(cur_atk, &lemma.proof_hand)
                || !hand_geq_arr(&lemma.max_and_hand, cur_def)
            {
                continue;
            }
            if (occ & lemma.mask) != lemma.occ_masked {
                continue;
            }
            if lemma.no_or_pawn_files != 0 || lemma.req_and_pawn_files != 0 {
                if !pfiles_loaded {
                    or_pfiles = pawn_files_mask(board, attacker);
                    and_pfiles = pawn_files_mask(board, attacker.opp());
                    pfiles_loaded = true;
                }
                if (or_pfiles & lemma.no_or_pawn_files) != 0
                    || (and_pfiles & lemma.req_and_pawn_files) != lemma.req_and_pawn_files
                {
                    continue;
                }
            }
            let mut exact = true;
            for k in 0..lemma.num_pieces as usize {
                if board.squares[lemma.sqs[k] as usize] != lemma.pcs[k] {
                    exact = false;
                    break;
                }
            }
            if exact {
                return Some(i);
            }
        }
        None
    }

    pub fn store(&mut self, board: &Board, attacker: Color, fp: Footprint, best_mv: Move) -> bool {
        let Some(ksq) = board.king_sq(attacker.opp()) else {
            return false;
        };
        let Some(lemma) = fp.bind(board, attacker, Some(best_mv)) else {
            return false;
        };
        let bucket = &mut self.buckets[Self::bucket_idx(attacker, ksq)];
        for ex in &bucket.items {
            if ex.occ_masked == lemma.occ_masked
                && ex.mask == lemma.mask
                && ex.num_pieces == lemma.num_pieces
                && (0..lemma.num_pieces as usize)
                    .all(|i| ex.sqs[i] == lemma.sqs[i] && ex.pcs[i] == lemma.pcs[i])
                && hand_geq_arr(&lemma.proof_hand, &ex.proof_hand)
                && hand_geq_arr(&ex.max_and_hand, &lemma.max_and_hand)
                && ex.no_or_pawn_files == lemma.no_or_pawn_files
                && ex.req_and_pawn_files == lemma.req_and_pawn_files
            {
                return false;
            }
        }
        if bucket.items.len() < MAX_LEMMAS_PER_BUCKET {
            bucket.items.push(lemma);
        } else {
            let mut slot = bucket.next_slot;
            bucket.next_slot = (bucket.next_slot + 1) % MAX_LEMMAS_PER_BUCKET;
            for (i, it) in bucket.items.iter().enumerate() {
                if it.hit_count == 0 && it.mask_popcount > bucket.items[slot].mask_popcount {
                    slot = i;
                }
            }
            bucket.items[slot] = lemma;
        }
        self.stores += 1;
        true
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use crate::proof::{ProofDag, ProofId};

    #[test]
    fn extract_footprint_rejects_out_of_bounds_and_cyclic_dag() {
        let board = Board::from_sfen("8k/9/7G1/9/9/9/9/9/8R b - 1").unwrap();
        let dag = ProofDag::new();
        let mut budget = 100;
        let oob = extract_footprint_from_dag(&board, &dag, ProofId(999), Color::Black, &mut budget);
        assert!(!oob.valid);

        let mut cyc = ProofDag::new();
        let mv = Move::from_usi("2c1b").unwrap();
        let id = cyc.add_attack(mv, ProofId(1));
        assert_eq!(id, ProofId(1));
        let mut budget2 = 100;
        let fp = extract_footprint_from_dag(&board, &cyc, id, Color::Black, &mut budget2);
        assert!(!fp.valid);
    }

    #[test]
    fn record_interposition_constraints_keeps_nifu_file_when_other_square_is_legal() {
        // White king on 5a, Black bishop checking from 2d along 4b and 3c.
        // White has a pawn on file 4 (4e), so pawn drop on 4b is nifu while 3c is legal.
        let board = Board::from_sfen("4k4/9/9/7B1/5p3/9/9/9/9 w p 1").unwrap();
        let mut req_and_pawn_files = 0u16;
        let mut max_and_hand = [255u8; 7];
        record_interposition_constraints(
            &board,
            Color::Black,
            &mut max_and_hand,
            &mut req_and_pawn_files,
        );
        let p_sq = board
            .squares
            .iter()
            .position(|s| {
                matches!(
                    s,
                    Some(p) if p.color == Color::White && p.kind == PieceKind::Pawn
                )
            })
            .unwrap() as u8;
        let fbit = 1u16 << (file_of(p_sq) as u32);
        assert_ne!(
            req_and_pawn_files & fbit,
            0,
            "nifu-blocked file must stay recorded even when another interposition square is legal"
        );
    }
}
