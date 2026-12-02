use std::ops::{Deref, DerefMut};

use crate::board::{Board, Move, Square};
use crate::piece::{Color, HandKind, Piece, PieceKind};

const STEP_PAWN_B: &[(i32, i32)] = &[(0, -1)];
const STEP_PAWN_W: &[(i32, i32)] = &[(0, 1)];
const STEP_KNIGHT_B: &[(i32, i32)] = &[(-1, -2), (1, -2)];
const STEP_KNIGHT_W: &[(i32, i32)] = &[(-1, 2), (1, 2)];
const STEP_SILVER_B: &[(i32, i32)] = &[(0, -1), (-1, -1), (1, -1), (-1, 1), (1, 1)];
const STEP_SILVER_W: &[(i32, i32)] = &[(0, 1), (-1, 1), (1, 1), (-1, -1), (1, -1)];
const STEP_GOLD_B: &[(i32, i32)] = &[(0, -1), (-1, -1), (1, -1), (-1, 0), (1, 0), (0, 1)];
const STEP_GOLD_W: &[(i32, i32)] = &[(0, 1), (-1, 1), (1, 1), (-1, 0), (1, 0), (0, -1)];
const STEP_KING: &[(i32, i32)] = &[
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];
const STEP_HORSE: &[(i32, i32)] = &[(-1, 0), (1, 0), (0, -1), (0, 1)];
const STEP_DRAGON: &[(i32, i32)] = &[(-1, -1), (1, -1), (-1, 1), (1, 1)];

const ALL_SQ: u128 = (1u128 << 81) - 1;

const DIR_N: usize = 0; // (0, -1) decreasing
const DIR_S: usize = 1; // (0, +1) increasing
const DIR_W: usize = 2; // (-1, 0) decreasing
const DIR_E: usize = 3; // (+1, 0) increasing
const DIR_NW: usize = 4; // (-1, -1) decreasing
const DIR_NE: usize = 5; // (+1, -1) decreasing
const DIR_SW: usize = 6; // (-1, +1) increasing
const DIR_SE: usize = 7; // (+1, +1) increasing

const DIR_DELTAS: [(i32, i32); 8] = [
    (0, -1),
    (0, 1),
    (-1, 0),
    (1, 0),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

const FILE_BB: [u128; 9] = {
    let mut t = [0u128; 9];
    let mut f = 0usize;
    while f < 9 {
        let mut r = 0usize;
        let mut bb = 0u128;
        while r < 9 {
            bb |= 1u128 << (r * 9 + f);
            r += 1;
        }
        t[f] = bb;
        f += 1;
    }
    t
};

const RANK_BB: [u128; 9] = {
    let mut t = [0u128; 9];
    let mut r = 0usize;
    while r < 9 {
        let mut f = 0usize;
        let mut bb = 0u128;
        while f < 9 {
            bb |= 1u128 << (r * 9 + f);
            f += 1;
        }
        t[r] = bb;
        r += 1;
    }
    t
};

const PROMO_ZONE: [u128; 2] = [
    RANK_BB[0] | RANK_BB[1] | RANK_BB[2],
    RANK_BB[6] | RANK_BB[7] | RANK_BB[8],
];

const DEAD_MASK: [[u128; 14]; 2] = {
    let mut t = [[0u128; 14]; 2];
    t[0][0] = RANK_BB[0]; // Black Pawn
    t[0][1] = RANK_BB[0]; // Black Lance
    t[0][2] = RANK_BB[0] | RANK_BB[1]; // Black Knight
    t[1][0] = RANK_BB[8]; // White Pawn
    t[1][1] = RANK_BB[8]; // White Lance
    t[1][2] = RANK_BB[7] | RANK_BB[8]; // White Knight
    t
};

const fn build_step_table(offsets: &[(i32, i32)]) -> [u128; 81] {
    let mut t = [0u128; 81];
    let mut sq = 0usize;
    while sq < 81 {
        let f0 = (sq % 9) as i32;
        let r0 = (sq / 9) as i32;
        let mut bb = 0u128;
        let mut i = 0usize;
        while i < offsets.len() {
            let nf = f0 + offsets[i].0;
            let nr = r0 + offsets[i].1;
            if nf >= 0 && nf < 9 && nr >= 0 && nr < 9 {
                bb |= 1u128 << ((nr * 9 + nf) as usize);
            }
            i += 1;
        }
        t[sq] = bb;
        sq += 1;
    }
    t
}

const PAWN_ATT: [[u128; 81]; 2] = [build_step_table(STEP_PAWN_B), build_step_table(STEP_PAWN_W)];
const KNIGHT_ATT: [[u128; 81]; 2] = [
    build_step_table(STEP_KNIGHT_B),
    build_step_table(STEP_KNIGHT_W),
];
const SILVER_ATT: [[u128; 81]; 2] = [
    build_step_table(STEP_SILVER_B),
    build_step_table(STEP_SILVER_W),
];
const GOLD_ATT: [[u128; 81]; 2] = [build_step_table(STEP_GOLD_B), build_step_table(STEP_GOLD_W)];
const KING_ATT: [u128; 81] = build_step_table(STEP_KING);
const HORSE_STEP_ATT: [u128; 81] = build_step_table(STEP_HORSE);
const DRAGON_STEP_ATT: [u128; 81] = build_step_table(STEP_DRAGON);

const RAY_BB: [[u128; 81]; 8] = {
    let mut t = [[0u128; 81]; 8];
    let mut d = 0usize;
    while d < 8 {
        let (df, dr) = DIR_DELTAS[d];
        let mut sq = 0usize;
        while sq < 81 {
            let mut cf = (sq % 9) as i32 + df;
            let mut cr = (sq / 9) as i32 + dr;
            let mut bb = 0u128;
            while cf >= 0 && cf < 9 && cr >= 0 && cr < 9 {
                bb |= 1u128 << ((cr * 9 + cf) as usize);
                cf += df;
                cr += dr;
            }
            t[d][sq] = bb;
            sq += 1;
        }
        d += 1;
    }
    t
};

const ORTH_RAYS_BB: [u128; 81] = {
    let mut t = [0u128; 81];
    let mut sq = 0usize;
    while sq < 81 {
        t[sq] = RAY_BB[DIR_N][sq] | RAY_BB[DIR_S][sq] | RAY_BB[DIR_W][sq] | RAY_BB[DIR_E][sq];
        sq += 1;
    }
    t
};

const DIAG_RAYS_BB: [u128; 81] = {
    let mut t = [0u128; 81];
    let mut sq = 0usize;
    while sq < 81 {
        t[sq] = RAY_BB[DIR_NW][sq] | RAY_BB[DIR_NE][sq] | RAY_BB[DIR_SW][sq] | RAY_BB[DIR_SE][sq];
        sq += 1;
    }
    t
};

const BETWEEN_BB: [[u128; 81]; 81] = {
    let mut t = [[0u128; 81]; 81];
    let mut a = 0usize;
    while a < 81 {
        let (af, ar) = ((a % 9) as i32, (a / 9) as i32);
        let mut b = 0usize;
        while b < 81 {
            if a != b {
                let (bf, br) = ((b % 9) as i32, (b / 9) as i32);
                let df = bf - af;
                let dr = br - ar;
                if df == 0 || dr == 0 || df.abs() == dr.abs() {
                    let sdf = df.signum();
                    let sdr = dr.signum();
                    let mut cf = af + sdf;
                    let mut cr = ar + sdr;
                    let mut bb = 0u128;
                    while !(cf == bf && cr == br) {
                        bb |= 1u128 << ((cr * 9 + cf) as usize);
                        cf += sdf;
                        cr += sdr;
                    }
                    t[a][b] = bb;
                }
            }
            b += 1;
        }
        a += 1;
    }
    t
};

const LINE_BB: [[u128; 81]; 81] = {
    let mut t = [[0u128; 81]; 81];
    let mut a = 0usize;
    while a < 81 {
        let (af, ar) = ((a % 9) as i32, (a / 9) as i32);
        let mut b = 0usize;
        while b < 81 {
            if a != b {
                let (bf, br) = ((b % 9) as i32, (b / 9) as i32);
                let df = bf - af;
                let dr = br - ar;
                if df == 0 || dr == 0 || df.abs() == dr.abs() {
                    let sdf = df.signum();
                    let sdr = dr.signum();
                    let mut bb = 1u128 << a;
                    let mut cf = af + sdf;
                    let mut cr = ar + sdr;
                    while cf >= 0 && cf < 9 && cr >= 0 && cr < 9 {
                        bb |= 1u128 << ((cr * 9 + cf) as usize);
                        cf += sdf;
                        cr += sdr;
                    }
                    let mut cf = af - sdf;
                    let mut cr = ar - sdr;
                    while cf >= 0 && cf < 9 && cr >= 0 && cr < 9 {
                        bb |= 1u128 << ((cr * 9 + cf) as usize);
                        cf -= sdf;
                        cr -= sdr;
                    }
                    t[a][b] = bb;
                }
            }
            b += 1;
        }
        a += 1;
    }
    t
};

const DUMMY_MOVE: Move = Move {
    from: None,
    to: 0,
    promote: false,
    drop_kind: None,
};

/// Fixed-inline-capacity stack move list (spills seamlessly to `Vec` if >128 moves).
#[derive(Clone, Debug)]
pub struct MoveList {
    inline: [Move; 128],
    len: usize,
    overflow: Vec<Move>,
}

impl MoveList {
    #[inline]
    pub fn new() -> Self {
        Self {
            inline: [DUMMY_MOVE; 128],
            len: 0,
            overflow: Vec::new(),
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
        self.overflow.clear();
    }

    #[inline]
    pub fn truncate(&mut self, new_len: usize) {
        if self.overflow.is_empty() {
            if new_len < self.len {
                self.len = new_len;
            }
        } else if new_len <= 128 {
            self.inline[..new_len].copy_from_slice(&self.overflow[..new_len]);
            self.len = new_len;
            self.overflow.clear();
        } else if new_len < self.overflow.len() {
            self.overflow.truncate(new_len);
        }
    }

    #[inline]
    pub fn push(&mut self, mv: Move) {
        if self.overflow.is_empty() {
            if self.len < 128 {
                self.inline[self.len] = mv;
                self.len += 1;
            } else {
                self.overflow.extend_from_slice(&self.inline);
                self.overflow.push(mv);
            }
        } else {
            self.overflow.push(mv);
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        if self.overflow.is_empty() {
            self.len
        } else {
            self.overflow.len()
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn as_slice(&self) -> &[Move] {
        if self.overflow.is_empty() {
            &self.inline[..self.len]
        } else {
            &self.overflow
        }
    }

    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [Move] {
        if self.overflow.is_empty() {
            &mut self.inline[..self.len]
        } else {
            &mut self.overflow
        }
    }

    #[inline]
    pub fn into_vec(self) -> Vec<Move> {
        if self.overflow.is_empty() {
            self.inline[..self.len].to_vec()
        } else {
            self.overflow
        }
    }
}

impl Default for MoveList {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for MoveList {
    type Target = [Move];
    #[inline]
    fn deref(&self) -> &[Move] {
        self.as_slice()
    }
}

impl DerefMut for MoveList {
    #[inline]
    fn deref_mut(&mut self) -> &mut [Move] {
        self.as_mut_slice()
    }
}

#[inline]
fn ray_inc_bb(sq: usize, dir: usize, occ: u128) -> u128 {
    let ray = RAY_BB[dir][sq];
    let blockers = ray & occ;
    if blockers == 0 {
        ray
    } else {
        let first = blockers.trailing_zeros() as usize;
        ray ^ RAY_BB[dir][first]
    }
}

#[inline]
fn ray_dec_bb(sq: usize, dir: usize, occ: u128) -> u128 {
    let ray = RAY_BB[dir][sq];
    let blockers = ray & occ;
    if blockers == 0 {
        ray
    } else {
        let first = (127 - blockers.leading_zeros()) as usize;
        ray ^ RAY_BB[dir][first]
    }
}

#[inline]
fn rook_att_bb(sq: Square, occ: u128) -> u128 {
    let s = sq as usize;
    ray_dec_bb(s, DIR_N, occ)
        | ray_inc_bb(s, DIR_S, occ)
        | ray_dec_bb(s, DIR_W, occ)
        | ray_inc_bb(s, DIR_E, occ)
}

#[inline]
fn bishop_att_bb(sq: Square, occ: u128) -> u128 {
    let s = sq as usize;
    ray_dec_bb(s, DIR_NW, occ)
        | ray_dec_bb(s, DIR_NE, occ)
        | ray_inc_bb(s, DIR_SW, occ)
        | ray_inc_bb(s, DIR_SE, occ)
}

#[inline]
fn lance_att_bb(sq: Square, color: Color, occ: u128) -> u128 {
    let s = sq as usize;
    if color == Color::Black {
        ray_dec_bb(s, DIR_N, occ)
    } else {
        ray_inc_bb(s, DIR_S, occ)
    }
}

#[inline]
pub(crate) fn king_att_bb(sq: Square) -> u128 {
    KING_ATT[sq as usize]
}

#[inline]
pub(crate) fn piece_att_bb(sq: Square, piece: Piece, occ: u128) -> u128 {
    let s = sq as usize;
    let c = (piece.color == Color::White) as usize;
    match piece.kind {
        PieceKind::Pawn => PAWN_ATT[c][s],
        PieceKind::Lance => lance_att_bb(sq, piece.color, occ),
        PieceKind::Knight => KNIGHT_ATT[c][s],
        PieceKind::Silver => SILVER_ATT[c][s],
        k if k.is_gold_like() => GOLD_ATT[c][s],
        PieceKind::Bishop => bishop_att_bb(sq, occ),
        PieceKind::Rook => rook_att_bb(sq, occ),
        PieceKind::King => KING_ATT[s],
        PieceKind::Horse => bishop_att_bb(sq, occ) | HORSE_STEP_ATT[s],
        PieceKind::Dragon => rook_att_bb(sq, occ) | DRAGON_STEP_ATT[s],
        _ => unreachable!(),
    }
}

/// Fast boolean check: does any `by`-coloured piece attack `target` under occupancy `occ`?
#[inline(always)]
fn has_attackers_occ(board: &Board, target: Square, by: Color, occ: u128) -> bool {
    let t = target as usize;
    let opp = by.opp();
    let o_idx = (opp == Color::White) as usize;
    let by_occ = board.occ(by);
    let step = (PAWN_ATT[o_idx][t] & board.piece_bb(by, PieceKind::Pawn))
        | (KNIGHT_ATT[o_idx][t] & board.piece_bb(by, PieceKind::Knight))
        | (SILVER_ATT[o_idx][t] & board.piece_bb(by, PieceKind::Silver))
        | (GOLD_ATT[o_idx][t] & board.gold_like_bb(by))
        | (KING_ATT[t] & board.piece_bb(by, PieceKind::King))
        | (HORSE_STEP_ATT[t] & board.piece_bb(by, PieceKind::Horse))
        | (DRAGON_STEP_ATT[t] & board.piece_bb(by, PieceKind::Dragon));
    if step != 0 {
        return true;
    }

    let rook_or_dragon =
        (board.kind_bb(PieceKind::Rook) | board.kind_bb(PieceKind::Dragon)) & by_occ;
    let bishop_or_horse =
        (board.kind_bb(PieceKind::Bishop) | board.kind_bb(PieceKind::Horse)) & by_occ;
    let lance = board.kind_bb(PieceKind::Lance) & by_occ;
    let l_ray = if by == Color::Black {
        RAY_BB[DIR_S][t]
    } else {
        RAY_BB[DIR_N][t]
    };
    let mut snipers =
        (ORTH_RAYS_BB[t] & rook_or_dragon) | (DIAG_RAYS_BB[t] & bishop_or_horse) | (l_ray & lance);
    while snipers != 0 {
        let s = snipers.trailing_zeros() as usize;
        snipers &= snipers - 1;
        if (BETWEEN_BB[t][s] & occ) == 0 {
            return true;
        }
    }
    false
}

/// Bitboard of all `by`-coloured pieces that attack `target` under occupancy `occ`.
#[inline(always)]
fn attackers_bb_occ(board: &Board, target: Square, by: Color, occ: u128) -> u128 {
    let t = target as usize;
    let opp = by.opp();
    let o_idx = (opp == Color::White) as usize;
    let by_occ = board.occ(by);
    let rook_or_dragon =
        (board.kind_bb(PieceKind::Rook) | board.kind_bb(PieceKind::Dragon)) & by_occ;
    let bishop_or_horse =
        (board.kind_bb(PieceKind::Bishop) | board.kind_bb(PieceKind::Horse)) & by_occ;

    let mut att = (PAWN_ATT[o_idx][t] & board.piece_bb(by, PieceKind::Pawn))
        | (KNIGHT_ATT[o_idx][t] & board.piece_bb(by, PieceKind::Knight))
        | (SILVER_ATT[o_idx][t] & board.piece_bb(by, PieceKind::Silver))
        | (GOLD_ATT[o_idx][t] & board.gold_like_bb(by))
        | (KING_ATT[t] & board.piece_bb(by, PieceKind::King))
        | (HORSE_STEP_ATT[t] & board.piece_bb(by, PieceKind::Horse))
        | (DRAGON_STEP_ATT[t] & board.piece_bb(by, PieceKind::Dragon));

    let lance = board.kind_bb(PieceKind::Lance) & by_occ;
    let l_ray = if by == Color::Black {
        RAY_BB[DIR_S][t]
    } else {
        RAY_BB[DIR_N][t]
    };
    let mut snipers =
        (ORTH_RAYS_BB[t] & rook_or_dragon) | (DIAG_RAYS_BB[t] & bishop_or_horse) | (l_ray & lance);
    while snipers != 0 {
        let s = snipers.trailing_zeros() as usize;
        snipers &= snipers - 1;
        if (BETWEEN_BB[t][s] & occ) == 0 {
            att |= 1u128 << s;
        }
    }
    att
}

/// Bitboard of all `by`-coloured pieces that attack `target`.
#[inline]
pub fn attackers_bb(board: &Board, target: Square, by: Color) -> u128 {
    attackers_bb_occ(board, target, by, board.occ_all())
}

/// Bitboard of `blockers_color` pieces on `board` that are the sole piece
/// between `target` and a sliding piece belonging to `sniper_color`.
#[inline]
fn slider_blockers_bb(
    board: &Board,
    target: Square,
    sniper_color: Color,
    blockers_color: Color,
) -> u128 {
    let t = target as usize;
    let occ_all = board.occ_all();
    let keep = board.occ(blockers_color);
    let s_occ = board.occ(sniper_color);
    let rook_or_dragon =
        (board.kind_bb(PieceKind::Rook) | board.kind_bb(PieceKind::Dragon)) & s_occ;
    let bishop_or_horse =
        (board.kind_bb(PieceKind::Bishop) | board.kind_bb(PieceKind::Horse)) & s_occ;
    let lances = board.kind_bb(PieceKind::Lance) & s_occ;
    let l_ray = if sniper_color == Color::Black {
        RAY_BB[DIR_S][t]
    } else {
        RAY_BB[DIR_N][t]
    };

    let mut snipers =
        (ORTH_RAYS_BB[t] & rook_or_dragon) | (DIAG_RAYS_BB[t] & bishop_or_horse) | (l_ray & lances);
    let mut blockers = 0u128;
    while snipers != 0 {
        let s = snipers.trailing_zeros() as usize;
        snipers &= snipers - 1;
        let between = BETWEEN_BB[t][s] & occ_all;
        if between != 0 && (between & (between - 1)) == 0 {
            blockers |= between & keep;
        }
    }
    blockers
}

/// All squares a piece on `sq` attacks / can move to, ignoring promotion,
/// own-king safety, and the prohibition on capturing a king is NOT applied
/// here (attack detection needs to include the king square).
pub fn piece_destinations(board: &Board, sq: Square, piece: Piece) -> Vec<Square> {
    let mut bb = piece_att_bb(sq, piece, board.occ_all()) & !board.occ(piece.color);
    let mut out = Vec::with_capacity(bb.count_ones() as usize);
    while bb != 0 {
        let to = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        out.push(to);
    }
    out
}

/// Reference implementation (allocates); kept for equivalence tests.
pub fn is_attacked_bruteforce(board: &Board, target: Square, by: Color) -> bool {
    for sq in 0..81u8 {
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && piece_destinations(board, sq, p).contains(&target) {
                return true;
            }
        }
    }
    false
}

/// Does the piece on `from` attack `target`? Allocation-free.
#[inline]
pub fn piece_attacks_square(board: &Board, from: Square, piece: Piece, target: Square) -> bool {
    let f = from as usize;
    let t_bit = 1u128 << target;
    let c = (piece.color == Color::White) as usize;
    match piece.kind {
        PieceKind::Pawn => (PAWN_ATT[c][f] & t_bit) != 0,
        PieceKind::Knight => (KNIGHT_ATT[c][f] & t_bit) != 0,
        PieceKind::Silver => (SILVER_ATT[c][f] & t_bit) != 0,
        k if k.is_gold_like() => (GOLD_ATT[c][f] & t_bit) != 0,
        PieceKind::King => (KING_ATT[f] & t_bit) != 0,
        PieceKind::Lance => {
            let l_ray = if piece.color == Color::Black {
                RAY_BB[DIR_N][f]
            } else {
                RAY_BB[DIR_S][f]
            };
            (l_ray & t_bit) != 0 && (BETWEEN_BB[f][target as usize] & board.occ_all()) == 0
        }
        PieceKind::Bishop => {
            (DIAG_RAYS_BB[f] & t_bit) != 0
                && (BETWEEN_BB[f][target as usize] & board.occ_all()) == 0
        }
        PieceKind::Rook => {
            (ORTH_RAYS_BB[f] & t_bit) != 0
                && (BETWEEN_BB[f][target as usize] & board.occ_all()) == 0
        }
        PieceKind::Horse => {
            (HORSE_STEP_ATT[f] & t_bit) != 0
                || ((DIAG_RAYS_BB[f] & t_bit) != 0
                    && (BETWEEN_BB[f][target as usize] & board.occ_all()) == 0)
        }
        PieceKind::Dragon => {
            (DRAGON_STEP_ATT[f] & t_bit) != 0
                || ((ORTH_RAYS_BB[f] & t_bit) != 0
                    && (BETWEEN_BB[f][target as usize] & board.occ_all()) == 0)
        }
        _ => false,
    }
}

#[inline(always)]
pub fn is_attacked(board: &Board, target: Square, by: Color) -> bool {
    // Match the reference semantics: a square occupied by the attacker's
    // own piece is never a "destination", hence never attacked.
    if (board.occ(by) & (1u128 << target)) != 0 {
        return false;
    }
    has_attackers_occ(board, target, by, board.occ_all())
}

#[inline]
pub fn in_check(board: &Board, color: Color) -> bool {
    match board.king_sq(color) {
        Some(ksq) => is_attacked(board, ksq, color.opp()),
        None => false,
    }
}

/// Promotion variants for a board move.
#[inline]
fn push_move_variants(out: &mut MoveList, from: Square, to: Square, piece: Piece) {
    let mover = piece.color;
    let can_promote = piece.kind.promoted().is_some();
    let m_idx = (mover == Color::White) as usize;
    let zone = ((PROMO_ZONE[m_idx] & ((1u128 << from) | (1u128 << to))) != 0) && can_promote;
    if zone {
        if (DEAD_MASK[m_idx][piece.kind.index()] & (1u128 << to)) != 0 {
            out.push(Move {
                from: Some(from),
                to,
                promote: true,
                drop_kind: None,
            });
        } else {
            out.push(Move {
                from: Some(from),
                to,
                promote: false,
                drop_kind: None,
            });
            out.push(Move {
                from: Some(from),
                to,
                promote: true,
                drop_kind: None,
            });
        }
    } else {
        out.push(Move {
            from: Some(from),
            to,
            promote: false,
            drop_kind: None,
        });
    }
}

/// Basic drop legality on an empty square: dead rank and nifu.
#[inline]
fn drop_square_ok(board: &Board, mover: Color, hk: HandKind, to: Square) -> bool {
    let kind = hk.to_piece_kind();
    let m_idx = (mover == Color::White) as usize;
    if (DEAD_MASK[m_idx][kind.index()] & (1u128 << to)) != 0 {
        return false;
    }
    if hk == HandKind::Pawn {
        let f = (to % 9) as usize;
        if (board.piece_bb(mover, PieceKind::Pawn) & FILE_BB[f]) != 0 {
            return false;
        }
    }
    true
}

fn push_legal_pseudo_board_moves(board: &Board, out: &mut MoveList) {
    let mover = board.turn;
    let occ_all = board.occ_all();
    let own_occ = board.occ(mover);
    let opp_king = board.piece_bb(mover.opp(), PieceKind::King);
    let mut bb = own_occ;
    while bb != 0 {
        let sq = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        let Some(piece) = board.squares[sq as usize] else {
            continue;
        };
        let mut dests = piece_att_bb(sq, piece, occ_all) & !own_occ & !opp_king;
        while dests != 0 {
            let to = dests.trailing_zeros() as Square;
            dests &= dests - 1;
            push_move_variants(out, sq, to, piece);
        }
    }
}

fn push_legal_pseudo_drops(board: &Board, out: &mut MoveList) {
    let mover = board.turn;
    let m_idx = (mover == Color::White) as usize;
    let empty = ALL_SQ & !board.occ_all();
    let pawns = board.piece_bb(mover, PieceKind::Pawn);
    for hk in HandKind::ALL {
        if board.hand(mover)[hk as usize] == 0 {
            continue;
        }
        let kind = hk.to_piece_kind();
        let mut mask = empty & !DEAD_MASK[m_idx][kind.index()];
        if hk == HandKind::Pawn && pawns != 0 {
            for f in 0..9usize {
                if (pawns & FILE_BB[f]) != 0 {
                    mask &= !FILE_BB[f];
                }
            }
        }
        while mask != 0 {
            let to = mask.trailing_zeros() as Square;
            mask &= mask - 1;
            out.push(Move {
                from: None,
                to,
                promote: false,
                drop_kind: Some(kind),
            });
        }
    }
}

/// Squares of `by`-coloured pieces that attack `target`.
pub fn attackers_of(board: &Board, target: Square, by: Color) -> Vec<Square> {
    let mut bb = attackers_bb(board, target, by);
    let mut out = Vec::with_capacity(bb.count_ones() as usize);
    while bb != 0 {
        let sq = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        out.push(sq);
    }
    out
}

#[inline(always)]
fn king_escape_safe(board: &Board, to: Square, mover: Color, ksq: Square) -> bool {
    let opp = mover.opp();
    // If mover somehow has a second king on the board, keep exact make/unmake semantics.
    if (board.piece_bb(mover, PieceKind::King) & !(1u128 << ksq)) != 0 {
        let mut work = board.clone();
        work.make_move(Move {
            from: Some(ksq),
            to,
            promote: false,
            drop_kind: None,
        });
        return !in_check(&work, mover);
    }
    let occ_without_king = board.occ_all() & !(1u128 << ksq);
    !has_attackers_occ(board, to, opp, occ_without_king)
}

#[inline(always)]
fn pinned_move_legal(
    board: &Board,
    from: Square,
    to: Square,
    mover: Color,
    ksq: Square,
    pinned: u128,
) -> bool {
    // If mover somehow has multiple kings, exact fallback.
    if (board.piece_bb(mover, PieceKind::King) & !(1u128 << ksq)) != 0 {
        let mut work = board.clone();
        work.make_move(Move {
            from: Some(from),
            to,
            promote: false,
            drop_kind: None,
        });
        return !in_check(&work, mover);
    }
    (pinned & (1u128 << from)) == 0 || (LINE_BB[ksq as usize][from as usize] & (1u128 << to)) != 0
}

/// Push evasion moves (into `real` and `inter`) without heap allocation.
pub fn evasion_moves_into(board: &Board, real: &mut MoveList, inter: &mut MoveList) {
    real.clear();
    inter.clear();
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return;
    };
    let opp = mover.opp();
    let checkers = attackers_bb(board, ksq, opp);
    if checkers == 0 {
        legal_moves_into(board, real);
        return;
    }

    let own_occ = board.occ(mover);
    let opp_king = board.piece_bb(opp, PieceKind::King);
    let k_bit = 1u128 << ksq;

    // King escapes (real defences).
    let mut k_dests = KING_ATT[ksq as usize] & !own_occ & !opp_king;
    while k_dests != 0 {
        let to = k_dests.trailing_zeros() as Square;
        k_dests &= k_dests - 1;
        if king_escape_safe(board, to, mover, ksq) {
            real.push(Move {
                from: Some(ksq),
                to,
                promote: false,
                drop_kind: None,
            });
        }
    }

    // Single-checker captures and interpositions.
    if checkers.count_ones() == 1 {
        let csq = checkers.trailing_zeros() as Square;
        let pinned = slider_blockers_bb(board, ksq, opp, mover);
        let has_opp_king = board.king_sq(opp).is_some();

        // Captures of the checking piece (real defences).
        let mut cap_bb = attackers_bb(board, csq, mover) & !k_bit;
        while cap_bb != 0 {
            let sq = cap_bb.trailing_zeros() as Square;
            cap_bb &= cap_bb - 1;
            if pinned_move_legal(board, sq, csq, mover, ksq, pinned) {
                if let Some(p) = board.squares[sq as usize] {
                    push_move_variants(real, sq, csq, p);
                }
            }
        }

        // Interpositions along the sliding check ray (empty squares strictly between csq and ksq).
        let cpiece = board.squares[csq as usize].unwrap();
        let between = if matches!(
            cpiece.kind,
            PieceKind::Lance
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            BETWEEN_BB[csq as usize][ksq as usize]
        } else {
            0u128
        };
        if between != 0 {
            let pawns = board.piece_bb(mover, PieceKind::Pawn);
            let m_idx = (mover == Color::White) as usize;
            let mut nifu_cols = 0u16;
            if pawns != 0 {
                for f in 0..9usize {
                    if (pawns & FILE_BB[f]) != 0 {
                        nifu_cols |= 1u16 << f;
                    }
                }
            }
            let mut b_bb = between;
            while b_bb != 0 {
                let bsq = b_bb.trailing_zeros() as Square;
                b_bb &= b_bb - 1;
                let mut mv_bb = attackers_bb(board, bsq, mover) & !k_bit;
                while mv_bb != 0 {
                    let sq = mv_bb.trailing_zeros() as Square;
                    mv_bb &= mv_bb - 1;
                    if pinned_move_legal(board, sq, bsq, mover, ksq, pinned) {
                        if let Some(p) = board.squares[sq as usize] {
                            push_move_variants(inter, sq, bsq, p);
                        }
                    }
                }
                let b_bit = 1u128 << bsq;
                let b_file = (bsq % 9) as usize;
                for hk in HandKind::ALL {
                    if board.hand(mover)[hk as usize] == 0 {
                        continue;
                    }
                    let kind = hk.to_piece_kind();
                    if (DEAD_MASK[m_idx][kind.index()] & b_bit) != 0 {
                        continue;
                    }
                    if hk == HandKind::Pawn && (nifu_cols & (1u16 << b_file)) != 0 {
                        continue;
                    }
                    let mv = Move {
                        from: None,
                        to: bsq,
                        promote: false,
                        drop_kind: Some(kind),
                    };
                    if hk != HandKind::Pawn || !has_opp_king || !is_uchifuzume(board, mv) {
                        inter.push(mv);
                    }
                }
            }
        }
    }
}

/// Evasion moves for the side to move, which must be in check (every
/// defender node in tsume search is). Returns `(real, interpositions)`:
/// real defences are king moves and captures of the checking piece;
/// interpositions are moves and drops landing on the ray between a
/// sliding checker and the king. Their union is exactly the legal
/// move set of an in-check position, but generated directly instead
/// of filtering the full pseudo-legal list (which is dominated by
/// drops on irrelevant squares). When the side to move is not in
/// check, falls back to `(legal_moves, [])`.
pub fn evasion_moves(board: &Board) -> (Vec<Move>, Vec<Move>) {
    let mut real = MoveList::new();
    let mut inter = MoveList::new();
    evasion_moves_into(board, &mut real, &mut inter);
    (real.into_vec(), inter.into_vec())
}

/// Legal captures by the side to move of the piece on `target`
/// (board moves only; drops never capture). Generated directly from
/// the attackers of `target` instead of filtering the full legal
/// move list, which is dominated by drops on irrelevant squares.
pub fn captures_on(board: &Board, target: Square) -> Vec<Move> {
    let mover = board.turn;
    let mut out = Vec::new();
    let mut cands = MoveList::new();
    let mut att = attackers_bb(board, target, mover);
    let mut work = board.clone();
    while att != 0 {
        let sq = att.trailing_zeros() as Square;
        att &= att - 1;
        let piece = board.squares[sq as usize].unwrap();
        cands.clear();
        push_move_variants(&mut cands, sq, target, piece);
        for &mv in cands.as_slice() {
            let u = work.make_move(mv);
            let ok = !in_check(&work, mover);
            work.unmake_move(mv, u);
            if ok {
                out.push(mv);
            }
        }
    }
    out
}

/// Does the side to move (in check) have any evasion?
/// Short-circuits on the first legal evasion instead of allocating all
/// interpositions and captures.
pub fn any_evasion(board: &Board) -> bool {
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return false;
    };
    let opp = mover.opp();
    let checkers = attackers_bb(board, ksq, opp);
    if checkers == 0 {
        let mut all = MoveList::new();
        legal_moves_into(board, &mut all);
        return !all.is_empty();
    }

    let own_occ = board.occ(mover);
    let opp_king = board.piece_bb(opp, PieceKind::King);
    let k_bit = 1u128 << ksq;

    // 1. King escapes.
    let mut k_dests = KING_ATT[ksq as usize] & !own_occ & !opp_king;
    while k_dests != 0 {
        let to = k_dests.trailing_zeros() as Square;
        k_dests &= k_dests - 1;
        if king_escape_safe(board, to, mover, ksq) {
            return true;
        }
    }

    if checkers.count_ones() == 1 {
        let csq = checkers.trailing_zeros() as Square;
        let pinned = slider_blockers_bb(board, ksq, opp, mover);

        // 2. Capture of the checking piece.
        let mut cap_bb = attackers_bb(board, csq, mover) & !k_bit;
        while cap_bb != 0 {
            let sq = cap_bb.trailing_zeros() as Square;
            cap_bb &= cap_bb - 1;
            if pinned_move_legal(board, sq, csq, mover, ksq, pinned) {
                return true;
            }
        }

        // 3. Sliding-check interposition.
        let cpiece = board.squares[csq as usize].unwrap();
        let between = if matches!(
            cpiece.kind,
            PieceKind::Lance
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            BETWEEN_BB[csq as usize][ksq as usize]
        } else {
            0u128
        };
        if between != 0 {
            let m_idx = (mover == Color::White) as usize;
            let has_opp_king = board.king_sq(opp).is_some();

            // 3a. Non-pawn drops (O(1) bitmask check).
            for hk in [
                HandKind::Gold,
                HandKind::Silver,
                HandKind::Knight,
                HandKind::Lance,
                HandKind::Bishop,
                HandKind::Rook,
            ] {
                if board.hand(mover)[hk as usize] > 0 {
                    let kind = hk.to_piece_kind();
                    if (between & !DEAD_MASK[m_idx][kind.index()]) != 0 {
                        return true;
                    }
                }
            }

            // 3b. Board-piece interpositions and pawn drops.
            let has_pawn = board.hand(mover)[HandKind::Pawn as usize] > 0;
            let pawns = if has_pawn {
                board.piece_bb(mover, PieceKind::Pawn)
            } else {
                0u128
            };
            let mut b_bb = between;
            while b_bb != 0 {
                let bsq = b_bb.trailing_zeros() as Square;
                b_bb &= b_bb - 1;
                let mut mv_bb = attackers_bb(board, bsq, mover) & !k_bit;
                while mv_bb != 0 {
                    let sq = mv_bb.trailing_zeros() as Square;
                    mv_bb &= mv_bb - 1;
                    if pinned_move_legal(board, sq, bsq, mover, ksq, pinned) {
                        return true;
                    }
                }
                if has_pawn {
                    let b_bit = 1u128 << bsq;
                    let b_file = (bsq % 9) as usize;
                    if (DEAD_MASK[m_idx][PieceKind::Pawn.index()] & b_bit) == 0
                        && (pawns & FILE_BB[b_file]) == 0
                    {
                        if !has_opp_king {
                            return true;
                        }
                        let mv = Move {
                            from: None,
                            to: bsq,
                            promote: false,
                            drop_kind: Some(PieceKind::Pawn),
                        };
                        if !is_uchifuzume(board, mv) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Is `mv` a pawn-drop mate (打ち歩詰め)? Only a pawn drop can be:
/// it is illegal exactly when the drop gives check and the opponent
/// is mated. This is the single definition every generation entry
/// point applies -- attacker and defender alike (a defender pawn
/// drop that mates the attacker's king by reverse check is equally
/// illegal).
pub fn is_uchifuzume(board: &Board, mv: Move) -> bool {
    if mv.from.is_some() || mv.drop_kind != Some(PieceKind::Pawn) {
        return false;
    }
    let mover = board.turn;
    let opp = mover.opp();
    let Some(opp_ksq) = board.king_sq(opp) else {
        return false;
    };
    let o_idx = (opp == Color::White) as usize;
    if (PAWN_ATT[o_idx][opp_ksq as usize] & (1u128 << mv.to)) == 0 {
        return false;
    }
    // Single-opponent-king fast rejects: no 408-byte Board clone unless every
    // opp king escape square is already covered and `mv.to` is defended by `mover`.
    if (board.piece_bb(opp, PieceKind::King) & !(1u128 << opp_ksq)) == 0 {
        let occ_all = board.occ_all();
        if !has_attackers_occ(board, mv.to, mover, occ_all) {
            return false;
        }
        let occ_wo_opp_king = occ_all & !(1u128 << opp_ksq);
        let mut escapes = KING_ATT[opp_ksq as usize] & !board.occ(opp) & !(1u128 << mv.to);
        while escapes != 0 {
            let sq = escapes.trailing_zeros() as Square;
            escapes &= escapes - 1;
            if !has_attackers_occ(board, sq, mover, occ_wo_opp_king) {
                return false;
            }
        }
    }
    let next = board.apply(mv);
    in_check(&next, opp) && is_mated(&next)
}

/// Fast `legal_moves` writing into `out` (stack `MoveList`).
pub fn legal_moves_into(board: &Board, out: &mut MoveList) {
    out.clear();
    let mover = board.turn;
    let opp = mover.opp();
    let mut pseudo = MoveList::new();
    push_legal_pseudo_board_moves(board, &mut pseudo);
    push_legal_pseudo_drops(board, &mut pseudo);
    let mut work = board.clone();
    for &mv in pseudo.as_slice() {
        let u = work.make_move(mv);
        let safe = !in_check(&work, mover);
        let ok = if !safe {
            false
        } else if mv.from.is_none()
            && mv.drop_kind == Some(PieceKind::Pawn)
            && in_check(&work, opp)
            && is_mated(&work)
        {
            false
        } else {
            true
        };
        work.unmake_move(mv, u);
        if ok {
            out.push(mv);
        }
    }
}

/// Fully legal moves for the side to move.
pub fn legal_moves(board: &Board) -> Vec<Move> {
    let mut out = MoveList::new();
    legal_moves_into(board, &mut out);
    out.into_vec()
}

/// Is the side to move checkmated?
#[inline]
pub fn is_mated(board: &Board) -> bool {
    in_check(board, board.turn) && !any_evasion(board)
}

/// Bitmask of empty squares from which a dropped `kind` piece of `mover`
/// attacks the opponent king on `ksq` (path clear by construction).
#[inline]
fn drop_check_mask(kind: PieceKind, ksq: Square, mover: Color, occ_all: u128) -> u128 {
    let opp = mover.opp();
    let o_idx = (opp == Color::White) as usize;
    let empty = ALL_SQ & !occ_all;
    let att = match kind {
        PieceKind::Pawn => PAWN_ATT[o_idx][ksq as usize],
        PieceKind::Knight => KNIGHT_ATT[o_idx][ksq as usize],
        PieceKind::Silver => SILVER_ATT[o_idx][ksq as usize],
        PieceKind::Gold => GOLD_ATT[o_idx][ksq as usize],
        PieceKind::Lance => lance_att_bb(ksq, opp, occ_all),
        PieceKind::Bishop => bishop_att_bb(ksq, occ_all),
        PieceKind::Rook => rook_att_bb(ksq, occ_all),
        _ => 0u128,
    };
    att & empty
}

/// True if defender (`board.turn`, in check) could legally interpose with a
/// dropped piece of kind `hk` (ignoring whether `hk` is currently in hand).
pub(crate) fn can_drop_interposition_of_kind(board: &Board, hk: HandKind) -> bool {
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return false;
    };
    let checkers = attackers_bb(board, ksq, mover.opp());
    if checkers.count_ones() != 1 {
        return false;
    }
    let csq = checkers.trailing_zeros() as Square;
    let Some(cpiece) = board.squares[csq as usize] else {
        return false;
    };
    if !matches!(
        cpiece.kind,
        PieceKind::Lance
            | PieceKind::Bishop
            | PieceKind::Rook
            | PieceKind::Horse
            | PieceKind::Dragon
    ) {
        return false;
    }
    let between = BETWEEN_BB[csq as usize][ksq as usize];
    if between == 0 {
        return false;
    }
    let m_idx = (mover == Color::White) as usize;
    let kind = hk.to_piece_kind();
    let mut cand = between & !DEAD_MASK[m_idx][kind.index()];
    if cand == 0 {
        return false;
    }
    if hk != HandKind::Pawn {
        return true;
    }
    let pawns = board.piece_bb(mover, PieceKind::Pawn);
    while cand != 0 {
        let bsq = cand.trailing_zeros() as Square;
        cand &= cand - 1;
        if (pawns & FILE_BB[(bsq % 9) as usize]) == 0 {
            return true;
        }
    }
    false
}

/// True if attacker (`board.turn`) could legally deliver check by dropping a
/// piece of kind `hk` (ignoring whether `hk` is currently in hand).
pub(crate) fn can_drop_check_of_kind(board: &Board, hk: HandKind) -> bool {
    let mover = board.turn;
    let opp = mover.opp();
    let Some(ksq) = board.king_sq(opp) else {
        return false;
    };
    let m_idx = (mover == Color::White) as usize;
    let kind = hk.to_piece_kind();
    let mut cand =
        drop_check_mask(kind, ksq, mover, board.occ_all()) & !DEAD_MASK[m_idx][kind.index()];
    if cand == 0 {
        return false;
    }
    if hk != HandKind::Pawn {
        return true;
    }
    let pawns = board.piece_bb(mover, PieceKind::Pawn);
    while cand != 0 {
        let to = cand.trailing_zeros() as Square;
        cand &= cand - 1;
        if (pawns & FILE_BB[(to % 9) as usize]) == 0 {
            return true;
        }
    }
    false
}

/// Zero-allocation checking move generator pushing directly into `out`.
pub fn checking_moves_into(board: &Board, out: &mut MoveList) {
    out.clear();
    let mover = board.turn;
    let opp = mover.opp();
    let Some(ksq) = board.king_sq(opp) else {
        return;
    };
    let m_idx = (mover == Color::White) as usize;
    let o_idx = (opp == Color::White) as usize;
    let k = ksq as usize;
    let occ_all = board.occ_all();
    let own_occ = board.occ(mover);
    let opp_king = board.piece_bb(opp, PieceKind::King);

    let own_ksq = board.king_sq(mover);
    let (own_in_check, own_pinned) = match own_ksq {
        Some(oksq) => (
            is_attacked(board, oksq, opp),
            slider_blockers_bb(board, oksq, opp, mover),
        ),
        None => (false, 0u128),
    };
    let has_extra_own_king = own_ksq
        .is_some_and(|oksq| (board.piece_bb(mover, PieceKind::King) & !(1u128 << oksq)) != 0);

    // Fallback when attacker's own king is already in check (rare double-king root).
    if own_in_check || has_extra_own_king {
        checking_moves_fallback_into(board, out);
        return;
    }

    // Direct check destination masks for `mover`'s piece kinds attacking `ksq`.
    let rook_dc = rook_att_bb(ksq, occ_all);
    let bishop_dc = bishop_att_bb(ksq, occ_all);
    let lance_dc = lance_att_bb(ksq, opp, occ_all);
    let pawn_dc = PAWN_ATT[o_idx][k];
    let knight_dc = KNIGHT_ATT[o_idx][k];
    let silver_dc = SILVER_ATT[o_idx][k];
    let gold_dc = GOLD_ATT[o_idx][k];
    let king_dc = KING_ATT[k];
    let horse_dc = bishop_dc | HORSE_STEP_ATT[k];
    let dragon_dc = rook_dc | DRAGON_STEP_ATT[k];

    let disc_blockers = slider_blockers_bb(board, ksq, mover, mover);

    let dc_for_kind = |kind: PieceKind, from_bit: u128, occ_wo_from: u128| -> u128 {
        match kind {
            PieceKind::Pawn => pawn_dc,
            PieceKind::Knight => knight_dc,
            PieceKind::Silver => silver_dc,
            kind if kind.is_gold_like() => gold_dc,
            PieceKind::King => king_dc,
            PieceKind::Lance => lance_dc,
            PieceKind::Bishop => {
                if (DIAG_RAYS_BB[k] & from_bit) != 0 {
                    bishop_att_bb(ksq, occ_wo_from)
                } else {
                    bishop_dc
                }
            }
            PieceKind::Rook => {
                if (ORTH_RAYS_BB[k] & from_bit) != 0 {
                    rook_att_bb(ksq, occ_wo_from)
                } else {
                    rook_dc
                }
            }
            PieceKind::Horse => {
                if (DIAG_RAYS_BB[k] & from_bit) != 0 {
                    bishop_att_bb(ksq, occ_wo_from) | HORSE_STEP_ATT[k]
                } else {
                    horse_dc
                }
            }
            PieceKind::Dragon => {
                if (ORTH_RAYS_BB[k] & from_bit) != 0 {
                    rook_att_bb(ksq, occ_wo_from) | DRAGON_STEP_ATT[k]
                } else {
                    dragon_dc
                }
            }
            _ => unreachable!(),
        }
    };

    let mut bb = own_occ;
    while bb != 0 {
        let sq = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        let Some(piece) = board.squares[sq as usize] else {
            continue;
        };
        let from_bit = 1u128 << sq;
        let occ_wo_from = occ_all ^ from_bit;
        let mut dests = piece_att_bb(sq, piece, occ_all) & !own_occ & !opp_king;
        if dests == 0 {
            continue;
        }
        if let Some(oksq) = own_ksq {
            if sq == oksq {
                // Filter king destinations that leave own king attacked.
                let mut safe = 0u128;
                let mut kd = dests;
                while kd != 0 {
                    let to = kd.trailing_zeros() as Square;
                    kd &= kd - 1;
                    if !has_attackers_occ(board, to, opp, occ_wo_from) {
                        safe |= 1u128 << to;
                    }
                }
                dests = safe;
                if dests == 0 {
                    continue;
                }
            } else if (own_pinned & from_bit) != 0 {
                dests &= LINE_BB[oksq as usize][sq as usize];
                if dests == 0 {
                    continue;
                }
            }
        }

        let disc_for_sq = if (disc_blockers & from_bit) != 0 {
            !LINE_BB[k][sq as usize]
        } else {
            0u128
        };
        let dc_unprom = dc_for_kind(piece.kind, from_bit, occ_wo_from);
        let prom_kind = piece.kind.promoted();
        let dc_prom = match prom_kind {
            Some(pk) => dc_for_kind(pk, from_bit, occ_wo_from),
            None => 0u128,
        };

        let mut cand_to = dests & (dc_unprom | dc_prom | disc_for_sq);
        let k_idx = piece.kind.index();
        while cand_to != 0 {
            let to = cand_to.trailing_zeros() as Square;
            cand_to &= cand_to - 1;
            let to_bit = 1u128 << to;
            let in_zone = ((from_bit | to_bit) & PROMO_ZONE[m_idx]) != 0;
            let is_disc = (disc_for_sq & to_bit) != 0;
            if prom_kind.is_some() && in_zone {
                let dead = (DEAD_MASK[m_idx][k_idx] & to_bit) != 0;
                if !dead && (is_disc || (dc_unprom & to_bit) != 0) {
                    out.push(Move {
                        from: Some(sq),
                        to,
                        promote: false,
                        drop_kind: None,
                    });
                }
                if is_disc || (dc_prom & to_bit) != 0 {
                    out.push(Move {
                        from: Some(sq),
                        to,
                        promote: true,
                        drop_kind: None,
                    });
                }
            } else if is_disc || (dc_unprom & to_bit) != 0 {
                out.push(Move {
                    from: Some(sq),
                    to,
                    promote: false,
                    drop_kind: None,
                });
            }
        }
    }

    // Checking drops on empty squares attacking `ksq`.
    let pawns = board.piece_bb(mover, PieceKind::Pawn);
    for hk in HandKind::ALL {
        if board.hand(mover)[hk as usize] == 0 {
            continue;
        }
        let kind = hk.to_piece_kind();
        let mut mask = match hk {
            HandKind::Pawn => pawn_dc,
            HandKind::Knight => knight_dc,
            HandKind::Silver => silver_dc,
            HandKind::Gold => gold_dc,
            HandKind::Lance => lance_dc,
            HandKind::Bishop => bishop_dc,
            HandKind::Rook => rook_dc,
        } & !occ_all
            & !DEAD_MASK[m_idx][kind.index()];
        if mask == 0 {
            continue;
        }
        if hk == HandKind::Pawn && pawns != 0 {
            let to = mask.trailing_zeros() as usize;
            if (pawns & FILE_BB[to % 9]) != 0 {
                continue;
            }
        }
        while mask != 0 {
            let to = mask.trailing_zeros() as Square;
            mask &= mask - 1;
            let mv = Move {
                from: None,
                to,
                promote: false,
                drop_kind: Some(kind),
            };
            if kind == PieceKind::Pawn && is_uchifuzume(board, mv) {
                continue;
            }
            out.push(mv);
        }
    }
}

/// Fallback checking move generator using make/unmake for edge cases where
/// the attacker starts in check on a double-king board.
fn checking_moves_fallback_into(board: &Board, out: &mut MoveList) {
    let mover = board.turn;
    let opp = mover.opp();
    let own_has_king = board.king_sq(mover).is_some();
    let mut work = board.clone();
    let mut cands = MoveList::new();

    let mut bb = board.occ(mover);
    while bb != 0 {
        let sq = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        let Some(piece) = board.squares[sq as usize] else {
            continue;
        };
        let mut dests = piece_att_bb(sq, piece, board.occ_all())
            & !board.occ(mover)
            & !board.piece_bb(opp, PieceKind::King);
        while dests != 0 {
            let to = dests.trailing_zeros() as Square;
            dests &= dests - 1;
            cands.clear();
            push_move_variants(&mut cands, sq, to, piece);
            for &mv in cands.as_slice() {
                let u = work.make_move(mv);
                let legal = !own_has_king || !in_check(&work, mover);
                let gives_check = legal && in_check(&work, opp);
                work.unmake_move(mv, u);
                if gives_check {
                    out.push(mv);
                }
            }
        }
    }

    if let Some(ksq) = board.king_sq(opp) {
        for hk in HandKind::ALL {
            if board.hand(mover)[hk as usize] == 0 {
                continue;
            }
            let kind = hk.to_piece_kind();
            let mut sqs = drop_check_mask(kind, ksq, mover, board.occ_all());
            while sqs != 0 {
                let to = sqs.trailing_zeros() as Square;
                sqs &= sqs - 1;
                if !drop_square_ok(board, mover, hk, to) {
                    continue;
                }
                let mv = Move {
                    from: None,
                    to,
                    promote: false,
                    drop_kind: Some(kind),
                };
                let u = work.make_move(mv);
                let legal = !own_has_king || !in_check(&work, mover);
                let gives_check = legal && in_check(&work, opp);
                let uchi = gives_check && kind == PieceKind::Pawn && is_mated(&work);
                work.unmake_move(mv, u);
                if gives_check && !uchi {
                    out.push(mv);
                }
            }
        }
    }
}

/// Checking moves for the attacker (side to move), with uchifuzume
/// removed: a pawn drop that delivers immediate mate is illegal and
/// excluded. Same result set as filtering all legal moves, but drops
/// are only generated on squares that attack the opponent king.
pub fn checking_moves(board: &Board) -> Vec<Move> {
    let mut out = MoveList::new();
    checking_moves_into(board, &mut out);
    out.into_vec()
}
