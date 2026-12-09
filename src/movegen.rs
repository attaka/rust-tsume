use crate::board::{file_of, make_sq, rank_of, Board, Move, Square};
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

const SLIDE_LANCE_B: &[(i32, i32)] = &[(0, -1)];
const SLIDE_LANCE_W: &[(i32, i32)] = &[(0, 1)];
const SLIDE_BISHOP: &[(i32, i32)] = &[(-1, -1), (1, -1), (-1, 1), (1, 1)];
const SLIDE_ROOK: &[(i32, i32)] = &[(-1, 0), (1, 0), (0, -1), (0, 1)];

#[inline]
fn step_offsets(kind: PieceKind, color: Color) -> &'static [(i32, i32)] {
    let black = color == Color::Black;
    match kind {
        PieceKind::Pawn => {
            if black {
                STEP_PAWN_B
            } else {
                STEP_PAWN_W
            }
        }
        PieceKind::Knight => {
            if black {
                STEP_KNIGHT_B
            } else {
                STEP_KNIGHT_W
            }
        }
        PieceKind::Silver => {
            if black {
                STEP_SILVER_B
            } else {
                STEP_SILVER_W
            }
        }
        k if k.is_gold_like() => {
            if black {
                STEP_GOLD_B
            } else {
                STEP_GOLD_W
            }
        }
        PieceKind::King => STEP_KING,
        PieceKind::Horse => STEP_HORSE,
        PieceKind::Dragon => STEP_DRAGON,
        _ => &[],
    }
}

#[inline]
fn slide_dirs(kind: PieceKind, color: Color) -> &'static [(i32, i32)] {
    match kind {
        PieceKind::Lance => {
            if color == Color::Black {
                SLIDE_LANCE_B
            } else {
                SLIDE_LANCE_W
            }
        }
        PieceKind::Bishop | PieceKind::Horse => SLIDE_BISHOP,
        PieceKind::Rook | PieceKind::Dragon => SLIDE_ROOK,
        _ => &[],
    }
}

#[inline]
fn for_each_piece_dest(board: &Board, sq: Square, piece: Piece, mut f: impl FnMut(Square)) {
    let (f0, r0) = (file_of(sq), rank_of(sq));
    for &(df, dr) in step_offsets(piece.kind, piece.color) {
        if let Some(to) = make_sq(f0 + df, r0 + dr) {
            if !board.squares[to as usize].is_some_and(|p| p.color == piece.color) {
                f(to);
            }
        }
    }
    for &(df, dr) in slide_dirs(piece.kind, piece.color) {
        let (mut cf, mut cr) = (f0, r0);
        loop {
            cf += df;
            cr += dr;
            let Some(to) = make_sq(cf, cr) else { break };
            match board.squares[to as usize] {
                None => f(to),
                Some(p) => {
                    if p.color != piece.color {
                        f(to);
                    }
                    break;
                }
            }
        }
    }
}

/// All squares a piece on `sq` attacks / can move to, ignoring promotion,
/// own-king safety, and the prohibition on capturing a king is NOT applied
/// here (attack detection needs to include the king square).
pub fn piece_destinations(board: &Board, sq: Square, piece: Piece) -> Vec<Square> {
    let mut out = Vec::new();
    for_each_piece_dest(board, sq, piece, |to| out.push(to));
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

fn is_step_attack(kind: PieceKind, color: Color, df: i32, dr: i32) -> bool {
    let f = color.forward();
    match kind {
        PieceKind::Pawn => df == 0 && dr == f,
        PieceKind::Knight => dr == 2 * f && df.abs() == 1,
        PieceKind::Silver => (dr == f && df.abs() <= 1) || (dr == -f && df.abs() == 1),
        k if k.is_gold_like() => {
            (dr == f && df.abs() <= 1) || (dr == 0 && df.abs() == 1) || (dr == -f && df == 0)
        }
        PieceKind::King => df.abs().max(dr.abs()) == 1,
        PieceKind::Horse => (dr == 0 && df.abs() == 1) || (df == 0 && dr.abs() == 1),
        PieceKind::Dragon => df.abs() == 1 && dr.abs() == 1,
        _ => false,
    }
}

fn path_clear(board: &Board, from: Square, target: Square, sdf: i32, sdr: i32) -> bool {
    let (mut f, mut r) = (file_of(from) + sdf, rank_of(from) + sdr);
    loop {
        let Some(sq) = make_sq(f, r) else {
            return false;
        };
        if sq == target {
            return true;
        }
        if board.squares[sq as usize].is_some() {
            return false;
        }
        f += sdf;
        r += sdr;
    }
}

/// Does the piece on `from` attack `target`? Allocation-free.
pub fn piece_attacks_square(board: &Board, from: Square, piece: Piece, target: Square) -> bool {
    let df = file_of(target) - file_of(from);
    let dr = rank_of(target) - rank_of(from);
    if df == 0 && dr == 0 {
        return false;
    }
    if is_step_attack(piece.kind, piece.color, df, dr) {
        return true;
    }
    let f = piece.color.forward();
    match piece.kind {
        PieceKind::Lance => df == 0 && dr.signum() == f && path_clear(board, from, target, 0, f),
        PieceKind::Bishop | PieceKind::Horse => {
            df.abs() == dr.abs() && path_clear(board, from, target, df.signum(), dr.signum())
        }
        PieceKind::Rook | PieceKind::Dragon => {
            (df == 0 || dr == 0) && path_clear(board, from, target, df.signum(), dr.signum())
        }
        _ => false,
    }
}

/// Core of the fast attack queries (ported from PR #35): walk
/// outward from `target` instead of testing every `by` piece.
/// Step attackers can only sit on the 8 neighbouring squares or the
/// 4 knight squares; sliding attackers are the first occupied square
/// on one of the 8 rays. Semantically identical to testing
/// `piece_attacks_square` for every `by` piece (the differential
/// tests against `is_attacked_bruteforce` pin this down). When `out`
/// is given, collects every attacker; otherwise stops at the first.
fn attackers_impl(
    board: &Board,
    target: Square,
    by: Color,
    mut out: Option<&mut Vec<Square>>,
) -> bool {
    let (tf, tr) = (file_of(target), rank_of(target));
    let mut found = false;
    // Step attackers: (df, dr) is the attacker -> target direction.
    const STEP_DIRS: [(i32, i32); 12] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
        (-1, -2),
        (1, -2),
        (-1, 2),
        (1, 2),
    ];
    for (df, dr) in STEP_DIRS {
        let Some(sq) = make_sq(tf - df, tr - dr) else {
            continue;
        };
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && is_step_attack(p.kind, by, df, dr) {
                found = true;
                match out.as_deref_mut() {
                    Some(v) => v.push(sq),
                    None => return true,
                }
            }
        }
    }
    // Sliding attackers on diagonal rays: Bishop / Horse.
    for (df, dr) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by && matches!(p.kind, PieceKind::Bishop | PieceKind::Horse) {
                    found = true;
                    match out.as_deref_mut() {
                        Some(v) => v.push(sq),
                        None => return true,
                    }
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    // Sliding attackers on orthogonal rays: Rook / Dragon, plus the
    // Lance on the file ray it faces along. Walking from the target
    // in direction (df, dr), a Lance found there attacks the target
    // exactly when its forward is (-df, -dr).
    for (df, dr) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by
                    && (matches!(p.kind, PieceKind::Rook | PieceKind::Dragon)
                        || (p.kind == PieceKind::Lance && df == 0 && -dr == by.forward()))
                {
                    found = true;
                    match out.as_deref_mut() {
                        Some(v) => v.push(sq),
                        None => return true,
                    }
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    found
}

/// Stack-allocated attackers of `target` by `by` (sorted ascending, zero heap allocation).
#[inline]
fn attackers_stack(board: &Board, target: Square, by: Color) -> ([Square; 24], usize) {
    let (tf, tr) = (file_of(target), rank_of(target));
    let mut out = [0u8; 24];
    let mut len = 0usize;
    const STEP_DIRS: [(i32, i32); 12] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
        (-1, -2),
        (1, -2),
        (-1, 2),
        (1, 2),
    ];
    for (df, dr) in STEP_DIRS {
        let Some(sq) = make_sq(tf - df, tr - dr) else {
            continue;
        };
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && is_step_attack(p.kind, by, df, dr) {
                out[len] = sq;
                len += 1;
            }
        }
    }
    for (df, dr) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by && matches!(p.kind, PieceKind::Bishop | PieceKind::Horse) {
                    out[len] = sq;
                    len += 1;
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    for (df, dr) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by
                    && (matches!(p.kind, PieceKind::Rook | PieceKind::Dragon)
                        || (p.kind == PieceKind::Lance && df == 0 && -dr == by.forward()))
                {
                    out[len] = sq;
                    len += 1;
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    out[..len].sort_unstable();
    (out, len)
}

pub fn is_attacked(board: &Board, target: Square, by: Color) -> bool {
    // Match the reference semantics: a square occupied by the attacker's
    // own piece is never a "destination", hence never attacked. (For the
    // actual uses -- king squares, which belong to the opponent -- the two
    // semantics coincide.)
    if let Some(p) = board.squares[target as usize] {
        if p.color == by {
            return false;
        }
    }
    attackers_impl(board, target, by, None)
}

pub fn in_check(board: &Board, color: Color) -> bool {
    match board.king_sq(color) {
        Some(ksq) => is_attacked(board, ksq, color.opp()),
        None => false,
    }
}

fn in_promotion_zone(color: Color, rank: i32) -> bool {
    match color {
        Color::Black => rank <= 2,
        Color::White => rank >= 6,
    }
}
fn is_dead_rank(color: Color, kind: PieceKind, rank: i32) -> bool {
    match color {
        Color::Black => match kind {
            PieceKind::Pawn | PieceKind::Lance => rank == 0,
            PieceKind::Knight => rank <= 1,
            _ => false,
        },
        Color::White => match kind {
            PieceKind::Pawn | PieceKind::Lance => rank == 8,
            PieceKind::Knight => rank >= 7,
            _ => false,
        },
    }
}

/// Stack-allocated promotion variants (at most 2 moves, zero heap allocation).
#[inline]
fn move_variants_stack(from: Square, to: Square, piece: Piece) -> ([Move; 2], usize) {
    let dummy = Move {
        from: Some(from),
        to,
        promote: false,
        drop_kind: None,
    };
    let mover = piece.color;
    let can_promote = piece.kind.promoted().is_some();
    let zone = in_promotion_zone(mover, rank_of(from)) || in_promotion_zone(mover, rank_of(to));
    if can_promote && zone {
        if is_dead_rank(mover, piece.kind, rank_of(to)) {
            (
                [
                    Move {
                        from: Some(from),
                        to,
                        promote: true,
                        drop_kind: None,
                    },
                    dummy,
                ],
                1,
            )
        } else {
            (
                [
                    dummy,
                    Move {
                        from: Some(from),
                        to,
                        promote: true,
                        drop_kind: None,
                    },
                ],
                2,
            )
        }
    } else {
        ([dummy, dummy], 1)
    }
}

/// Promotion variants for a board move, mirroring the rules used by
/// the original generator: both choices inside the promotion zone,
/// promotion only when the piece would otherwise have no move.
fn push_move_variants(out: &mut Vec<Move>, from: Square, to: Square, piece: Piece) {
    let (mvs, len) = move_variants_stack(from, to, piece);
    out.extend_from_slice(&mvs[..len]);
}

/// Basic drop legality on an empty square: dead rank and nifu
/// (own-king safety can never be harmed by a drop).
fn drop_square_ok(board: &Board, mover: Color, hk: HandKind, to: Square) -> bool {
    let kind = hk.to_piece_kind();
    if is_dead_rank(mover, kind, rank_of(to)) {
        return false;
    }
    if hk == HandKind::Pawn {
        let file = file_of(to);
        for rank in 0..9 {
            let s = (rank * 9 + file) as usize;
            if board.squares[s]
                == Some(Piece {
                    kind: PieceKind::Pawn,
                    color: mover,
                })
            {
                return false;
            }
        }
    }
    true
}

/// Pseudo-legal board moves for the side to move (before own-king
/// safety filter), excluding captures of the opponent king.
fn pseudo_legal_board_moves(board: &Board) -> Vec<Move> {
    let mover = board.turn;
    let mut out = Vec::new();
    let mut bb = board.occ(mover);
    while bb != 0 {
        let sq = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        let Some(piece) = board.squares[sq as usize] else {
            continue;
        };
        for_each_piece_dest(board, sq, piece, |to| {
            if let Some(dest) = board.squares[to as usize] {
                if dest.kind == PieceKind::King {
                    return; // cannot capture the king
                }
            }
            push_move_variants(&mut out, sq, to, piece);
        });
    }
    out
}

/// Pseudo-legal drops for the side to move.
fn pseudo_legal_drops(board: &Board) -> Vec<Move> {
    let mover = board.turn;
    let mut out = Vec::new();
    for hk in HandKind::ALL {
        if board.hand(mover)[hk as usize] == 0 {
            continue;
        }
        let kind = hk.to_piece_kind();
        for to in 0..81u8 {
            if board.squares[to as usize].is_some() {
                continue;
            }
            if !drop_square_ok(board, mover, hk, to) {
                continue;
            }
            out.push(Move {
                from: None,
                to,
                promote: false,
                drop_kind: Some(kind),
            });
        }
    }
    out
}

/// Pseudo-legal moves for the side to move (before own-king safety
/// filter), excluding captures of the opponent king.
fn pseudo_legal_moves(board: &Board) -> Vec<Move> {
    let mut out = pseudo_legal_board_moves(board);
    out.extend(pseudo_legal_drops(board));
    out
}

/// Squares of `by`-coloured pieces that attack `target`, in
/// ascending square order (the order a full-board scan produced, so
/// downstream move ordering is unchanged).
pub fn attackers_of(board: &Board, target: Square, by: Color) -> Vec<Square> {
    let mut out = Vec::new();
    attackers_impl(board, target, by, Some(&mut out));
    out.sort_unstable();
    out
}

// ---------------------------------------------------------------------
// Bitboard internals (foundation v2). Squares map to bits 0..81 of a
// u128. The tables are built once from the same primitives the scalar
// code uses (`is_step_attack`, ray walks), so the sets they produce
// are exactly the scalar attack sets; the differential dump/perft
// checks pin this down. Used by `checking_moves` and `evasion_moves`
// to replace per-square walks with set algebra. Public signatures
// and move ordering are unchanged.
// ---------------------------------------------------------------------

type Bb = u128;

const fn bb_bit(sq: Square) -> Bb {
    1u128 << sq
}

/// The 8 ray directions, in an order whose index step in square
/// space is `DIR_STEP`: negative-step directions extract their first
/// blocker as the highest set bit, positive-step as the lowest.
const DIR_DF: [i32; 8] = [-1, 1, -1, 1, -1, 1, 0, 0];
const DIR_DR: [i32; 8] = [-1, -1, 1, 1, 0, 0, -1, 1];
const DIR_STEP: [i32; 8] = [-10, -8, 8, 10, -1, 1, -9, 9];
const DIAG_DIRS: [usize; 4] = [0, 1, 2, 3];
const ORTHO_DIRS: [usize; 4] = [4, 5, 6, 7];

struct BbTables {
    /// Step-attack sets: [kind][color][square].
    step_attack: [[[Bb; 81]; 2]; 14],
    /// Ray squares (excluding the origin): [square][dir].
    ray: [[Bb; 8]; 81],
    /// Squares strictly between two aligned squares: [a][b].
    between: [[Bb; 81]; 81],
}

static BB_TABLES: std::sync::OnceLock<BbTables> = std::sync::OnceLock::new();

fn bb_tables() -> &'static BbTables {
    BB_TABLES.get_or_init(|| {
        const KINDS: [PieceKind; 14] = [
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
        let mut step_attack = [[[0 as Bb; 81]; 2]; 14];
        for kind_idx in 0..14usize {
            let kind = KINDS[kind_idx];
            for color in [Color::Black, Color::White] {
                for sq in 0..81u8 {
                    let (f, r) = (file_of(sq), rank_of(sq));
                    let mut set: Bb = 0;
                    for (df, dr) in [
                        (-1, -1),
                        (0, -1),
                        (1, -1),
                        (-1, 0),
                        (1, 0),
                        (-1, 1),
                        (0, 1),
                        (1, 1),
                        (-1, -2),
                        (1, -2),
                        (-1, 2),
                        (1, 2),
                    ] {
                        if is_step_attack(kind, color, df, dr) {
                            if let Some(to) = make_sq(f + df, r + dr) {
                                set |= bb_bit(to);
                            }
                        }
                    }
                    step_attack[kind_idx][color as usize][sq as usize] = set;
                }
            }
        }
        let mut ray = [[0 as Bb; 8]; 81];
        for sq in 0..81u8 {
            for dir in 0..8 {
                let (mut f, mut r) = (file_of(sq), rank_of(sq));
                let mut set: Bb = 0;
                loop {
                    f += DIR_DF[dir];
                    r += DIR_DR[dir];
                    let Some(to) = make_sq(f, r) else { break };
                    set |= bb_bit(to);
                }
                ray[sq as usize][dir] = set;
            }
        }
        let mut between = [[0 as Bb; 81]; 81];
        for a in 0..81u8 {
            for b in 0..81u8 {
                if a == b {
                    continue;
                }
                let (dfa, dra) = (file_of(b) - file_of(a), rank_of(b) - rank_of(a));
                if !(dfa == 0 || dra == 0 || dfa.abs() == dra.abs()) {
                    continue;
                }
                let (sf, sr) = (dfa.signum(), dra.signum());
                let (mut f, mut r) = (file_of(a) + sf, rank_of(a) + sr);
                let mut set: Bb = 0;
                while let Some(sq) = make_sq(f, r) {
                    if sq == b {
                        break;
                    }
                    set |= bb_bit(sq);
                    f += sf;
                    r += sr;
                }
                between[a as usize][b as usize] = set;
            }
        }
        BbTables {
            step_attack,
            ray,
            between,
        }
    })
}

/// Squares a slider on `sq` attacks along `dir` given occupancy
/// `occ`: the whole ray, cut at (and including) the first blocker.
fn ray_attacks(t: &BbTables, sq: Square, dir: usize, occ: Bb) -> Bb {
    let ray = t.ray[sq as usize][dir];
    let blocked = ray & occ;
    if blocked == 0 {
        return ray;
    }
    let bsq = if DIR_STEP[dir] > 0 {
        blocked.trailing_zeros()
    } else {
        127 - blocked.leading_zeros()
    } as Square;
    ray ^ t.ray[bsq as usize][dir]
}

/// All squares a piece of `kind`/`color` on `sq` attacks under
/// occupancy `occ` (the piece's own square may be set in `occ`; it
/// is not part of any ray from itself).
fn attacks_from(t: &BbTables, kind: PieceKind, color: Color, sq: Square, occ: Bb) -> Bb {
    let mut a = t.step_attack[kind as usize][color as usize][sq as usize];
    match kind {
        PieceKind::Lance => {
            let dir = if color == Color::Black { 6 } else { 7 };
            a |= ray_attacks(t, sq, dir, occ);
        }
        PieceKind::Bishop | PieceKind::Horse => {
            for dir in DIAG_DIRS {
                a |= ray_attacks(t, sq, dir, occ);
            }
        }
        PieceKind::Rook | PieceKind::Dragon => {
            for dir in ORTHO_DIRS {
                a |= ray_attacks(t, sq, dir, occ);
            }
        }
        _ => {}
    }
    a
}

/// Is `target` attacked by any `by` piece, under occupancy `occ`?
/// Bitboard reverse lookup against the kind sets: step kinds via
/// the colour-swapped step table (the same symmetry `attacks_to`
/// rests on, including the step parts of Horse/Dragon), sliders via
/// the first occupied square on each ray from the target. Callers
/// pass occupancy with the moving king's origin removed, so rays
/// x-ray through the vacated square; a piece captured on `target`
/// itself needs no removal, as it sits at the rays' origin.
fn square_attacked_bb(bb: &BbBoard, t: &BbTables, target: Square, by: Color, occ: Bb) -> bool {
    let mine = bb.occ[by as usize];
    for kind in [
        PieceKind::Pawn,
        PieceKind::Knight,
        PieceKind::Silver,
        PieceKind::Gold,
        PieceKind::Tokin,
        PieceKind::PromotedLance,
        PieceKind::PromotedKnight,
        PieceKind::PromotedSilver,
        PieceKind::King,
        PieceKind::Horse,
        PieceKind::Dragon,
    ] {
        if t.step_attack[kind as usize][by.opp() as usize][target as usize]
            & bb.kind[kind as usize]
            & mine
            != 0
        {
            return true;
        }
    }
    let ldir = if by == Color::Black { 7 } else { 6 };
    if ray_attacks(t, target, ldir, occ) & bb.kind[PieceKind::Lance as usize] & mine != 0 {
        return true;
    }
    let diag = (bb.kind[PieceKind::Bishop as usize] | bb.kind[PieceKind::Horse as usize]) & mine;
    if diag != 0 {
        for dir in DIAG_DIRS {
            if ray_attacks(t, target, dir, occ) & diag != 0 {
                return true;
            }
        }
    }
    let ortho = (bb.kind[PieceKind::Rook as usize] | bb.kind[PieceKind::Dragon as usize]) & mine;
    if ortho != 0 {
        for dir in ORTHO_DIRS {
            if ray_attacks(t, target, dir, occ) & ortho != 0 {
                return true;
            }
        }
    }
    false
}

/// All squares from which a piece of `kind`/`color` would attack
/// `ksq` under occupancy `occ`. Step attacks are symmetric under
/// colour swap (the negated step table of a colour is the other
/// colour's table, for every step kind), and slider attacks are
/// symmetric along their rays; only the Lance's one-way ray flips.
fn attacks_to(t: &BbTables, kind: PieceKind, color: Color, ksq: Square, occ: Bb) -> Bb {
    let mut a = t.step_attack[kind as usize][color.opp() as usize][ksq as usize];
    match kind {
        PieceKind::Lance => {
            let dir = if color == Color::Black { 7 } else { 6 };
            a |= ray_attacks(t, ksq, dir, occ);
        }
        PieceKind::Bishop | PieceKind::Horse => {
            for dir in DIAG_DIRS {
                a |= ray_attacks(t, ksq, dir, occ);
            }
        }
        PieceKind::Rook | PieceKind::Dragon => {
            for dir in ORTHO_DIRS {
                a |= ray_attacks(t, ksq, dir, occ);
            }
        }
        _ => {}
    }
    a
}

/// Occupancy snapshot of a board as bitboards.
struct BbBoard {
    occ: [Bb; 2],
    kind: [Bb; 14],
}

impl BbBoard {
    fn build(board: &Board) -> BbBoard {
        let occ_b = board.occ(Color::Black);
        let occ_w = board.occ(Color::White);
        let mut bb = BbBoard {
            occ: [occ_b, occ_w],
            kind: [0; 14],
        };
        let mut all = occ_b | occ_w;
        while all != 0 {
            let sq = all.trailing_zeros() as u8;
            all &= all - 1;
            if let Some(p) = board.squares[sq as usize] {
                bb.kind[p.kind as usize] |= bb_bit(sq);
            }
        }
        bb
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
    let mut real = Vec::new();
    let mut inter = Vec::new();
    evasion_moves_into(board, &mut real, &mut inter);
    (real, inter)
}

/// Allocation-reusing variant of [`evasion_moves`]. Clears `real` and `inter`
/// and fills them with the exact same move sets in the exact same order.
pub fn evasion_moves_into(board: &Board, real: &mut Vec<Move>, inter: &mut Vec<Move>) {
    real.clear();
    inter.clear();
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return;
    };
    let (checkers_buf, checkers_len) = attackers_stack(board, ksq, mover.opp());
    if checkers_len == 0 {
        *real = legal_moves(board);
        return;
    }
    // King moves (real defences), in the original destination order.
    // Two exact tests for whether a destination is attacked, chosen
    // by opponent piece count (ported from PR #37): on sparse boards
    // a single neighbourhood attack map (one `attacks_from` per
    // opponent piece, x-ray occupancy with the king's origin
    // removed); on dense boards a reverse lookup per destination
    // (at most eight), which early-exits and never pays for the many
    // pieces that cannot reach the king.
    let occ_all = board.occ(Color::Black) | board.occ(Color::White);
    let opp = mover.opp();
    let opp_occ = board.occ(opp);
    let t = bb_tables();
    let occ_xray = occ_all & !bb_bit(ksq);
    let neigh = t.step_attack[PieceKind::King as usize][mover as usize][ksq as usize];
    let use_map = opp_occ.count_ones() <= 11;
    let mut attacked_neigh: Bb = 0;
    let mut bb_dense: Option<BbBoard> = None;
    if use_map {
        let mut rest = opp_occ;
        while rest != 0 {
            let sq = rest.trailing_zeros() as Square;
            rest &= rest - 1;
            let p = board.squares[sq as usize].unwrap();
            attacked_neigh |= attacks_from(t, p.kind, opp, sq, occ_xray) & neigh;
            if attacked_neigh == neigh {
                break;
            }
        }
    }
    let king_piece = board.squares[ksq as usize].unwrap();
    for &(df, dr) in step_offsets(king_piece.kind, king_piece.color) {
        let Some(to) = make_sq(file_of(ksq) + df, rank_of(ksq) + dr) else {
            continue;
        };
        if let Some(dest) = board.squares[to as usize] {
            if dest.color == mover || dest.kind == PieceKind::King {
                continue;
            }
        }
        let attacked = if use_map {
            attacked_neigh & bb_bit(to) != 0
        } else {
            let bb = bb_dense.get_or_insert_with(|| BbBoard::build(board));
            square_attacked_bb(bb, t, to, opp, occ_xray)
        };
        if !attacked {
            real.push(Move {
                from: Some(ksq),
                to,
                promote: false,
                drop_kind: None,
            });
        }
    }
    if checkers_len == 1 {
        let csq = checkers_buf[0];
        let cpiece = board.squares[csq as usize].unwrap();
        let has_opp_king = board.king_sq(mover.opp()).is_some();
        let mut work: Option<Board> = None;
        let mut is_legal = |mv: Move| -> bool {
            let w = work.get_or_insert_with(|| board.clone());
            let u = w.make_move(mv);
            let ok = !in_check(w, mover);
            w.unmake_move(mv, u);
            ok
        };
        // Captures of the checking piece (real defences): the
        // attackers of the checker square, in ascending order (the
        // king itself is skipped; its moves are handled above).
        let (cap_buf, cap_len) = attackers_stack(board, csq, mover);
        for &sq in &cap_buf[..cap_len] {
            if sq == ksq {
                continue;
            }
            let p = board.squares[sq as usize].unwrap();
            let (cands, cands_len) = move_variants_stack(sq, csq, p);
            for &mv in &cands[..cands_len] {
                if is_legal(mv) {
                    real.push(mv);
                }
            }
        }
        // Interpositions against a sliding checker.
        if matches!(
            cpiece.kind,
            PieceKind::Lance
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            let df = (file_of(ksq) - file_of(csq)).signum();
            let dr = (rank_of(ksq) - rank_of(csq)).signum();
            let (mut f, mut r) = (file_of(csq) + df, rank_of(csq) + dr);
            while let Some(bsq) = make_sq(f, r) {
                if bsq == ksq {
                    break;
                }
                let (blk_buf, blk_len) = attackers_stack(board, bsq, mover);
                for &sq in &blk_buf[..blk_len] {
                    if sq == ksq {
                        continue;
                    }
                    let p = board.squares[sq as usize].unwrap();
                    let (cands, cands_len) = move_variants_stack(sq, bsq, p);
                    for &mv in &cands[..cands_len] {
                        if is_legal(mv) {
                            inter.push(mv);
                        }
                    }
                }
                for hk in HandKind::ALL {
                    if board.hand(mover)[hk as usize] == 0 {
                        continue;
                    }
                    if !drop_square_ok(board, mover, hk, bsq) {
                        continue;
                    }
                    // A drop can never expose the own king, and only a pawn drop
                    // when the opponent has a king can commit uchifuzume.
                    let mv = Move {
                        from: None,
                        to: bsq,
                        promote: false,
                        drop_kind: Some(hk.to_piece_kind()),
                    };
                    if hk != HandKind::Pawn || !has_opp_king || !is_uchifuzume(board, mv) {
                        inter.push(mv);
                    }
                }
                f += df;
                r += dr;
            }
        }
    }
}

/// Legal captures by the side to move of the piece on `target`
/// (board moves only; drops never capture). Generated directly from
/// the attackers of `target` instead of filtering the full legal
/// move list, which is dominated by drops on irrelevant squares.
pub fn captures_on(board: &Board, target: Square) -> Vec<Move> {
    let mover = board.turn;
    let mut out = Vec::new();
    for sq in attackers_of(board, target, mover) {
        let piece = board.squares[sq as usize].unwrap();
        let mut cands = Vec::new();
        push_move_variants(&mut cands, sq, target, piece);
        for mv in cands {
            let next = board.apply(mv);
            if !in_check(&next, mover) {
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
    let (checkers_buf, checkers_len) = attackers_stack(board, ksq, mover.opp());
    if checkers_len == 0 {
        return !legal_moves(board).is_empty();
    }
    let mut work = board.clone();
    let has_opp_king = board.king_sq(mover.opp()).is_some();
    let mut is_legal = |mv: Move| -> bool {
        let u = work.make_move(mv);
        let ok = !in_check(&work, mover);
        work.unmake_move(mv, u);
        ok
    };
    let king_piece = board.squares[ksq as usize].unwrap();
    for &(df, dr) in step_offsets(king_piece.kind, king_piece.color) {
        let Some(to) = make_sq(file_of(ksq) + df, rank_of(ksq) + dr) else {
            continue;
        };
        if let Some(dest) = board.squares[to as usize] {
            if dest.color == mover || dest.kind == PieceKind::King {
                continue;
            }
        }
        let mv = Move {
            from: Some(ksq),
            to,
            promote: false,
            drop_kind: None,
        };
        if is_legal(mv) {
            return true;
        }
    }
    if checkers_len == 1 {
        let csq = checkers_buf[0];
        let cpiece = board.squares[csq as usize].unwrap();
        let occ_mover = board.occ(mover) & !(1u128 << ksq);
        let mut bb = occ_mover;
        while bb != 0 {
            let sq = bb.trailing_zeros() as Square;
            bb &= bb - 1;
            let Some(p) = board.squares[sq as usize] else {
                continue;
            };
            if piece_attacks_square(board, sq, p, csq) {
                let (cands, cands_len) = move_variants_stack(sq, csq, p);
                for &mv in &cands[..cands_len] {
                    if is_legal(mv) {
                        return true;
                    }
                }
            }
        }
        if matches!(
            cpiece.kind,
            PieceKind::Lance
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            let df = (file_of(ksq) - file_of(csq)).signum();
            let dr = (rank_of(ksq) - rank_of(csq)).signum();
            let (mut f, mut r) = (file_of(csq) + df, rank_of(csq) + dr);
            while let Some(bsq) = make_sq(f, r) {
                if bsq == ksq {
                    break;
                }
                // Check non-pawn drops first (O(1): cannot expose king or be uchifuzume).
                for hk in HandKind::ALL {
                    if board.hand(mover)[hk as usize] == 0 {
                        continue;
                    }
                    if !drop_square_ok(board, mover, hk, bsq) {
                        continue;
                    }
                    if hk != HandKind::Pawn || !has_opp_king {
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
                let mut bb = occ_mover;
                while bb != 0 {
                    let sq = bb.trailing_zeros() as Square;
                    bb &= bb - 1;
                    let Some(p) = board.squares[sq as usize] else {
                        continue;
                    };
                    if piece_attacks_square(board, sq, p, bsq) {
                        let (cands, cands_len) = move_variants_stack(sq, bsq, p);
                        for &mv in &cands[..cands_len] {
                            if is_legal(mv) {
                                return true;
                            }
                        }
                    }
                }
                f += df;
                r += dr;
            }
        }
    }
    false
}

/// Like [`any_evasion`], returns `None` iff `board` has no legal evasion
/// (mated). When a legal evasion exists, returns `Some(None)` if a non-drop
/// evasion (king move, capture, or board-piece interposition) exists, or
/// `Some(Some(hk))` if only a drop interposition of `hk` is available.
/// Used for sound upward `def_need` generalization on disproof leaves.
/// Zero-allocation checker finder: returns up to 2 attackers of `target` by
/// `by` (`n == 0`: not in check, `n == 1`: single checker at `out[0]`,
/// `n == 2`: double check, short-circuits immediately).
#[inline]
fn checkers_up_to_two(board: &Board, target: Square, by: Color) -> ([Square; 2], usize) {
    let mut out = [0u8; 2];
    let mut n = 0usize;
    let (tf, tr) = (file_of(target), rank_of(target));
    const STEP_DIRS: [(i32, i32); 12] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
        (-1, -2),
        (1, -2),
        (-1, 2),
        (1, 2),
    ];
    for (df, dr) in STEP_DIRS {
        let Some(sq) = make_sq(tf - df, tr - dr) else {
            continue;
        };
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && is_step_attack(p.kind, by, df, dr) {
                out[n] = sq;
                n += 1;
                if n == 2 {
                    return (out, n);
                }
            }
        }
    }
    for (df, dr) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by && matches!(p.kind, PieceKind::Bishop | PieceKind::Horse) {
                    out[n] = sq;
                    n += 1;
                    if n == 2 {
                        return (out, n);
                    }
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    for (df, dr) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by
                    && (matches!(p.kind, PieceKind::Rook | PieceKind::Dragon)
                        || (p.kind == PieceKind::Lance && df == 0 && -dr == by.forward()))
                {
                    out[n] = sq;
                    n += 1;
                    if n == 2 {
                        return (out, n);
                    }
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    (out, n)
}

/// Like [`any_evasion`], returns `None` iff `board` has no legal evasion
/// (mated). When a legal evasion exists, returns `Some(None)` if a non-drop
/// evasion (king move, capture, or board-piece interposition) exists, or
/// `Some(Some(hk))` if only a drop interposition of `hk` is available.
/// Used for sound upward `def_need` generalization on disproof leaves.
pub fn evasion_needed_hand(board: &Board) -> Option<Option<HandKind>> {
    let mut work = board.clone();
    evasion_needed_hand_mut(&mut work)
}

/// Zero-allocation in-place variant of [`evasion_needed_hand`]: mutates `board`
/// via `make_move`/`unmake_move` and restores it identically before returning.
pub fn evasion_needed_hand_mut(board: &mut Board) -> Option<Option<HandKind>> {
    let mover = board.turn;
    let ksq = board.king_sq(mover)?;
    let (checkers, n_checkers) = checkers_up_to_two(board, ksq, mover.opp());
    if n_checkers == 0 {
        let mut first_drop = None;
        for mv in legal_moves(board) {
            if mv.from.is_some() {
                return Some(None);
            }
            if first_drop.is_none() {
                first_drop = mv.drop_kind.and_then(|k| k.as_hand_kind());
            }
        }
        return first_drop.map(Some);
    }
    let has_opp_king = board.king_sq(mover.opp()).is_some();
    let king_piece = board.squares[ksq as usize].unwrap();
    for &(df, dr) in step_offsets(king_piece.kind, king_piece.color) {
        let Some(to) = make_sq(file_of(ksq) + df, rank_of(ksq) + dr) else {
            continue;
        };
        if let Some(dest) = board.squares[to as usize] {
            if dest.color == mover || dest.kind == PieceKind::King {
                continue;
            }
        }
        let mv = Move {
            from: Some(ksq),
            to,
            promote: false,
            drop_kind: None,
        };
        let u = board.make_move(mv);
        let ok = !in_check(board, mover);
        board.unmake_move(mv, u);
        if ok {
            return Some(None);
        }
    }
    if n_checkers == 1 {
        let csq = checkers[0];
        let cpiece = board.squares[csq as usize].unwrap();
        let occ_mover = board.occ(mover) & !(1u128 << ksq);
        let mut bb = occ_mover;
        while bb != 0 {
            let sq = bb.trailing_zeros() as Square;
            bb &= bb - 1;
            let Some(p) = board.squares[sq as usize] else {
                continue;
            };
            if piece_attacks_square(board, sq, p, csq) {
                // Own-king safety depends only on `(from, to)`, not promotion.
                let promote =
                    p.kind.promoted().is_some() && is_dead_rank(mover, p.kind, rank_of(csq));
                let mv = Move {
                    from: Some(sq),
                    to: csq,
                    promote,
                    drop_kind: None,
                };
                let u = board.make_move(mv);
                let ok = !in_check(board, mover);
                board.unmake_move(mv, u);
                if ok {
                    return Some(None);
                }
            }
        }
        if matches!(
            cpiece.kind,
            PieceKind::Lance
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            let df = (file_of(ksq) - file_of(csq)).signum();
            let dr = (rank_of(ksq) - rank_of(csq)).signum();
            let (mut f, mut r) = (file_of(csq) + df, rank_of(csq) + dr);
            let mut drop_hk: Option<HandKind> = None;
            while let Some(bsq) = make_sq(f, r) {
                if bsq == ksq {
                    break;
                }
                // Check board-piece interpositions first so non-drop evasions
                // yield `def_need = [0; 7]` (`Some(None)`).
                let mut bb = occ_mover;
                while bb != 0 {
                    let sq = bb.trailing_zeros() as Square;
                    bb &= bb - 1;
                    let Some(p) = board.squares[sq as usize] else {
                        continue;
                    };
                    if piece_attacks_square(board, sq, p, bsq) {
                        let promote = p.kind.promoted().is_some()
                            && is_dead_rank(mover, p.kind, rank_of(bsq));
                        let mv = Move {
                            from: Some(sq),
                            to: bsq,
                            promote,
                            drop_kind: None,
                        };
                        let u = board.make_move(mv);
                        let ok = !in_check(board, mover);
                        board.unmake_move(mv, u);
                        if ok {
                            return Some(None);
                        }
                    }
                }
                if drop_hk.is_none() {
                    for hk in HandKind::ALL {
                        if board.hand(mover)[hk as usize] == 0 {
                            continue;
                        }
                        if !drop_square_ok(board, mover, hk, bsq) {
                            continue;
                        }
                        if hk != HandKind::Pawn || !has_opp_king {
                            drop_hk = Some(hk);
                            break;
                        }
                        let mv = Move {
                            from: None,
                            to: bsq,
                            promote: false,
                            drop_kind: Some(PieceKind::Pawn),
                        };
                        if !is_uchifuzume(board, mv) {
                            drop_hk = Some(hk);
                            break;
                        }
                    }
                }
                f += df;
                r += dr;
            }
            if let Some(hk) = drop_hk {
                return Some(Some(hk));
            }
        }
    }
    None
}

/// Is `mv` a pawn-drop mate (打ち歩詰め)? Only a pawn drop can be:
/// it is illegal exactly when the drop gives check and the opponent
/// is mated. This is the single definition every generation entry
/// point applies -- attacker and defender alike (a defender pawn
/// drop that mates the attacker's king by reverse check is equally
/// illegal). `legal_moves` inlines the same test against its
/// already-applied board; `checking_moves` applies it in its own
/// drop loop. (Review round 2, P0-2, 2026-12-01: the rule used to
/// exist only in `checking_moves`.)
pub fn is_uchifuzume(board: &Board, mv: Move) -> bool {
    if mv.from.is_some() || mv.drop_kind != Some(PieceKind::Pawn) {
        return false;
    }
    let next = board.apply(mv);
    in_check(&next, board.turn.opp()) && is_mated(&next)
}

/// Fully legal moves for the side to move.
pub fn legal_moves(board: &Board) -> Vec<Move> {
    let mover = board.turn;
    pseudo_legal_moves(board)
        .into_iter()
        .filter(|mv| {
            let next = board.apply(*mv);
            if in_check(&next, mover) {
                return false;
            }
            // Uchifuzume (see `is_uchifuzume`), inlined against the
            // board already applied for the king-safety test.
            if mv.from.is_none()
                && mv.drop_kind == Some(PieceKind::Pawn)
                && in_check(&next, mover.opp())
                && is_mated(&next)
            {
                return false;
            }
            true
        })
        .collect()
}

/// Is the side to move checkmated?
pub fn is_mated(board: &Board) -> bool {
    in_check(board, board.turn) && !any_evasion(board)
}

/// Squares from which a dropped `kind` piece of `mover` would attack
/// the king on `ksq` (path to the king clear by construction).
fn drop_check_squares(
    board: &Board,
    kind: PieceKind,
    ksq: Square,
    mover: Color,
) -> ([Square; 16], usize) {
    let mut out = [0u8; 16];
    let mut len = 0usize;
    let (kf, kr) = (file_of(ksq), rank_of(ksq));
    match kind {
        PieceKind::Pawn | PieceKind::Knight | PieceKind::Silver | PieceKind::Gold => {
            for &(df, dr) in step_offsets(kind, mover) {
                if let Some(s) = make_sq(kf - df, kr - dr) {
                    if board.squares[s as usize].is_none() {
                        out[len] = s;
                        len += 1;
                    }
                }
            }
        }
        PieceKind::Lance => {
            let f = mover.forward();
            let mut rank = kr - f;
            while let Some(s) = make_sq(kf, rank) {
                if board.squares[s as usize].is_some() {
                    break;
                }
                out[len] = s;
                len += 1;
                rank -= f;
            }
        }
        PieceKind::Bishop => {
            for &(df, dr) in SLIDE_BISHOP {
                let (mut f, mut r) = (kf + df, kr + dr);
                while let Some(s) = make_sq(f, r) {
                    if board.squares[s as usize].is_some() {
                        break;
                    }
                    out[len] = s;
                    len += 1;
                    f += df;
                    r += dr;
                }
            }
        }
        PieceKind::Rook => {
            for &(df, dr) in SLIDE_ROOK {
                let (mut f, mut r) = (kf + df, kr + dr);
                while let Some(s) = make_sq(f, r) {
                    if board.squares[s as usize].is_some() {
                        break;
                    }
                    out[len] = s;
                    len += 1;
                    f += df;
                    r += dr;
                }
            }
        }
        _ => {}
    }
    (out, len)
}

/// True if defender (`board.turn`, in check) could legally interpose with a
/// dropped piece of kind `hk` (ignoring whether `hk` is currently in hand).
pub(crate) fn can_drop_interposition_of_kind(board: &Board, hk: HandKind) -> bool {
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return false;
    };
    let checkers = attackers_of(board, ksq, mover.opp());
    if checkers.len() != 1 {
        return false;
    }
    let csq = checkers[0];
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
    let df = (file_of(ksq) - file_of(csq)).signum();
    let dr = (rank_of(ksq) - rank_of(csq)).signum();
    let (mut f, mut r) = (file_of(csq) + df, rank_of(csq) + dr);
    while let Some(bsq) = make_sq(f, r) {
        if bsq == ksq {
            break;
        }
        if drop_square_ok(board, mover, hk, bsq) {
            return true;
        }
        f += df;
        r += dr;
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
    let kind = hk.to_piece_kind();
    let (squares, len) = drop_check_squares(board, kind, ksq, mover);
    for &to in &squares[..len] {
        if drop_square_ok(board, mover, hk, to) {
            return true;
        }
    }
    false
}

/// Squares holding a `mover` piece that stands as the *only* piece
/// between a friendly slider and the opponent king on `ksq`: if such
/// a piece moves, the slider behind it gives discovered check, so
/// every destination of a blocker piece is a checking-move
/// candidate. With two or more pieces in between, the next occupied
/// square beyond the nearest one is another blocker rather than the
/// slider, so nothing is marked -- correct, because no single move
/// can open such a ray.
fn discovered_check_blockers(
    board: &Board,
    ksq: Square,
    mover: Color,
    t: &BbTables,
    occ: Bb,
) -> ([bool; 81], [Square; 81]) {
    let mut blockers = [false; 81];
    let mut slider_sq = [0 as Square; 81];
    for dir in 0..8 {
        // First occupied square on the ray from the king.
        let blocked = t.ray[ksq as usize][dir] & occ;
        if blocked == 0 {
            continue;
        }
        let bsq = if DIR_STEP[dir] > 0 {
            blocked.trailing_zeros()
        } else {
            127 - blocked.leading_zeros()
        } as Square;
        let Some(bpiece) = board.squares[bsq as usize] else {
            continue;
        };
        if bpiece.color != mover {
            continue;
        }
        // Next occupied square beyond the candidate blocker.
        let beyond = t.ray[bsq as usize][dir] & occ;
        if beyond == 0 {
            continue;
        }
        let ssq = if DIR_STEP[dir] > 0 {
            beyond.trailing_zeros()
        } else {
            127 - beyond.leading_zeros()
        } as Square;
        let Some(sp) = board.squares[ssq as usize] else {
            continue;
        };
        if sp.color != mover {
            continue;
        }
        let (df, dr) = (DIR_DF[dir], DIR_DR[dir]);
        let diagonal = df != 0 && dr != 0;
        let matches_ray = if diagonal {
            matches!(sp.kind, PieceKind::Bishop | PieceKind::Horse)
        } else {
            matches!(sp.kind, PieceKind::Rook | PieceKind::Dragon)
                || (sp.kind == PieceKind::Lance && df == 0 && -dr == mover.forward())
        };
        if matches_ray {
            blockers[bsq as usize] = true;
            slider_sq[bsq as usize] = ssq;
        }
    }
    (blockers, slider_sq)
}

/// For each `mover` piece, the squares it may move to without
/// exposing its own king: a piece is *pinned* when it is the only
/// piece between its king and an opponent slider on one ray; it may
/// then only move along that ray (up to and including capturing
/// the slider). Unpinned pieces get 0 (no restriction). Indexed by
/// square; meaningful only where a `mover` piece stands.
fn pinned_lines(board: &Board, own_ksq: Square, mover: Color, t: &BbTables, occ: Bb) -> [Bb; 81] {
    let mut pin = [0 as Bb; 81];
    let opp = mover.opp();
    for dir in 0..8 {
        let blocked = t.ray[own_ksq as usize][dir] & occ;
        if blocked == 0 {
            continue;
        }
        let x1 = if DIR_STEP[dir] > 0 {
            blocked.trailing_zeros()
        } else {
            127 - blocked.leading_zeros()
        } as Square;
        let Some(p1) = board.squares[x1 as usize] else {
            continue;
        };
        if p1.color != mover {
            continue;
        }
        let beyond = t.ray[x1 as usize][dir] & occ;
        if beyond == 0 {
            continue;
        }
        let x2 = if DIR_STEP[dir] > 0 {
            beyond.trailing_zeros()
        } else {
            127 - beyond.leading_zeros()
        } as Square;
        let Some(p2) = board.squares[x2 as usize] else {
            continue;
        };
        if p2.color != opp {
            continue;
        }
        let (df, dr) = (DIR_DF[dir], DIR_DR[dir]);
        let diagonal = df != 0 && dr != 0;
        let matches_ray = if diagonal {
            matches!(p2.kind, PieceKind::Bishop | PieceKind::Horse)
        } else {
            matches!(p2.kind, PieceKind::Rook | PieceKind::Dragon)
                || (p2.kind == PieceKind::Lance && df == 0 && -dr == opp.forward())
        };
        if matches_ray {
            // Ray squares from the king up to and including the
            // pinning slider.
            pin[x1 as usize] = t.ray[own_ksq as usize][dir] ^ t.ray[x2 as usize][dir];
        }
    }
    pin
}

/// Checking moves for the attacker (side to move), with uchifuzume
/// removed: a pawn drop that delivers immediate mate is illegal and
/// excluded. Same result set as filtering all legal moves, but board
/// moves are pre-filtered to the only ones that can possibly give
/// check (the moved piece attacks the king after the move, or it
/// uncovers a friendly slider), and drops are only generated on
/// squares that attack the opponent king. The pre-filter is computed
/// with bitboard attack sets (`attacks_to` with the mover's origin
/// vacated, per promotion variant). Candidates whose check and
/// own-king safety are both proven by the bitboard analysis (direct
/// attack membership or a discovered-check blocker leaving its ray;
/// unpinned piece or a move along its pin ray) skip the apply-and-
/// test verification; all other candidates are verified exactly, so
/// the result is identical to the reference filter.
pub fn checking_moves(board: &Board) -> Vec<Move> {
    let mut out = Vec::new();
    checking_moves_into(board, &mut out);
    out
}

/// Allocation-reusing variant of [`checking_moves`]. Clears `out` and fills
/// it with the exact same legal checking moves (with uchifuzume excluded).
pub fn checking_moves_into(board: &Board, out: &mut Vec<Move>) {
    out.clear();
    let mover = board.turn;
    let opp = mover.opp();
    let Some(ksq) = board.king_sq(opp) else {
        // With no opponent king, `in_check(_, opp)` is always false,
        // so the reference filter over all moves returns nothing.
        return;
    };
    let t = bb_tables();
    // Bitboard-driven piece scan: visits mover's pieces in strictly ascending square order.
    let occ_all: Bb = board.occ(Color::Black) | board.occ(Color::White);
    let mut mover_pieces: [(Square, Piece); 40] = [(
        0,
        Piece {
            kind: PieceKind::Pawn,
            color: Color::Black,
        },
    ); 40];
    let mut n_mover = 0usize;
    let mut mine = board.occ(mover);
    while mine != 0 {
        let sq = mine.trailing_zeros() as Square;
        mine &= mine - 1;
        if let Some(piece) = board.squares[sq as usize] {
            if n_mover < 40 {
                mover_pieces[n_mover] = (sq, piece);
                n_mover += 1;
            }
        }
    }
    let (blockers, blocker_slider) = discovered_check_blockers(board, ksq, mover, t, occ_all);
    // On a (game-illegal) root where the opponent is *already* in
    // check, the reference filter also returns moves that merely
    // preserve the existing check; the candidate filter below only
    // finds moves that create one. Fall back to the full filter for
    // board moves in that case (drops are unaffected: the reference
    // generates them directly either way).
    let root_in_check = in_check(board, opp);
    // The verification skips below rest on two proofs: the move
    // certainly gives check (direct attack set membership, or a
    // discovered-check blocker leaving its ray for good), and the
    // mover's own king certainly stays safe (the moving piece is
    // not the king and is either unpinned or stays on its pin ray).
    // When the mover is itself in check, a candidate must also
    // resolve that check, which the proofs do not cover, so the
    // skips are disabled then.
    let mover_in_check = !root_in_check && in_check(board, mover);
    let pin_lines: [Bb; 81] = if !root_in_check && !mover_in_check {
        match board.king_sq(mover) {
            Some(own_ksq) => pinned_lines(board, own_ksq, mover, t, occ_all),
            None => [0; 81],
        }
    } else {
        [0; 81]
    };
    // Process one candidate destination of the piece on `sq`
    // (`is_blocker`, `b_between`, `b_slider`, `pin_bb` are the
    // per-piece values from the enclosing loop).
    macro_rules! visit_to {
        ($sq:expr, $piece:expr, $to:expr, $cand_keep:expr, $cand_prom:expr, $is_blocker:expr, $b_between:expr, $b_slider:expr, $pin_bb:expr) => {{
            let to = $to;
            let (cands, cands_len) = move_variants_stack($sq, to, $piece);
            for &mv in &cands[..cands_len] {
                if root_in_check {
                    let next = board.apply(mv);
                    if in_check(&next, mover) {
                        continue;
                    }
                    if !in_check(&next, opp) {
                        continue;
                    }
                    out.push(mv);
                    continue;
                }
                // The attack test uses the piece as it will be
                // *after* the move: promotion changes the attack
                // set (a pawn checking as a tokin, a silver losing
                // its backward diagonals, ...).
                let direct = (if mv.promote { $cand_prom } else { $cand_keep }) & bb_bit(to) != 0;
                let gives =
                    direct || ($is_blocker && to != $b_slider && $b_between & bb_bit(to) == 0);
                if !gives {
                    continue;
                }
                let safe = !mover_in_check
                    && $piece.kind != PieceKind::King
                    && ($pin_bb == 0 || $pin_bb & bb_bit(to) != 0);
                if safe {
                    out.push(mv);
                    continue;
                }
                let next = board.apply(mv);
                if in_check(&next, mover) {
                    continue;
                }
                if !in_check(&next, opp) {
                    continue;
                }
                out.push(mv);
            }
        }};
    }
    for &(sq, piece) in &mover_pieces[..n_mover] {
        let is_blocker = blockers[sq as usize];
        let (b_between, b_slider) = if is_blocker {
            let s = blocker_slider[sq as usize];
            (t.between[s as usize][ksq as usize], s)
        } else {
            (0, 0)
        };
        let pin_bb = pin_lines[sq as usize];
        let (cand_keep, cand_prom) = if root_in_check {
            (!0, !0)
        } else {
            let occ_vac = occ_all & !bb_bit(sq);
            let keep = attacks_to(t, piece.kind, mover, ksq, occ_vac);
            let prom = match piece.kind.promoted() {
                Some(pk) => attacks_to(t, pk, mover, ksq, occ_vac),
                None => 0,
            };
            if keep == 0 && prom == 0 && !is_blocker {
                continue;
            }
            (keep, prom)
        };
        // Enumerate destinations in exactly the order
        // `for_each_piece_dest` produces (step table first, then
        // slide rays near to far), testing candidate membership.
        let (f0, r0) = (file_of(sq), rank_of(sq));
        for &(df, dr) in step_offsets(piece.kind, piece.color) {
            let Some(to) = make_sq(f0 + df, r0 + dr) else {
                continue;
            };
            match board.squares[to as usize] {
                Some(p) if p.color == mover || p.kind == PieceKind::King => continue,
                _ => {}
            }
            visit_to!(sq, piece, to, cand_keep, cand_prom, is_blocker, b_between, b_slider, pin_bb);
        }
        for &(df, dr) in slide_dirs(piece.kind, piece.color) {
            let (mut f, mut r) = (f0, r0);
            loop {
                f += df;
                r += dr;
                let Some(to) = make_sq(f, r) else { break };
                match board.squares[to as usize] {
                    None => {
                        visit_to!(
                            sq, piece, to, cand_keep, cand_prom, is_blocker, b_between, b_slider,
                            pin_bb
                        );
                    }
                    Some(p) => {
                        if p.color != mover && p.kind != PieceKind::King {
                            visit_to!(
                                sq, piece, to, cand_keep, cand_prom, is_blocker, b_between,
                                b_slider, pin_bb
                            );
                        }
                        break;
                    }
                }
            }
        }
    }
    {
        // Drop candidates: the squares from which the dropped kind
        // attacks the king (the `drop_check_squares` set, which is
        // exactly `attacks_to(..) & empty`), enumerated in the order
        // `drop_check_squares` produces so the output order matches
        // the integrated main's.
        for hk in HandKind::ALL {
            if board.hand(mover)[hk as usize] == 0 {
                continue;
            }
            let kind = hk.to_piece_kind();
            let (squares, len) = drop_check_squares(board, kind, ksq, mover);
            for &to in &squares[..len] {
                if !drop_square_ok(board, mover, hk, to) {
                    continue;
                }
                let mv = Move {
                    from: None,
                    to,
                    promote: false,
                    drop_kind: Some(kind),
                };
                if kind == PieceKind::Pawn {
                    // The drop certainly gives check (its square is
                    // in the kind's attack set for this king); only
                    // the uchifuzume test needs the applied board.
                    let next = board.apply(mv);
                    if in_check(&next, mover) {
                        continue;
                    }
                    // uchifuzume: pawn-drop mate is forbidden
                    if is_mated(&next) {
                        continue;
                    }
                    out.push(mv);
                } else if !root_in_check && !mover_in_check {
                    // A non-pawn drop on an attacking square always
                    // gives check and can never expose the own king.
                    out.push(mv);
                } else {
                    let next = board.apply(mv);
                    if in_check(&next, mover) {
                        continue;
                    }
                    if !in_check(&next, opp) {
                        continue;
                    }
                    out.push(mv);
                }
            }
        }
    }
}

/// Precomputed king-escape summary for fast, 100%-sound 1-ply mate
/// pre-filtering at an attacker-to-move position (`board.turn == attacker`),
/// such as ply 2 inside `check_three_ply_mate`.
///
/// Soundness contract:
/// - `safe_bb` contains only squares adjacent to the defender's king `ksq`
///   that are neither occupied by a defender piece nor by the attacker's king,
///   and are NOT attacked by any attacker piece under `occ_xray = occ_all & !bit(ksq)`
///   (removing `ksq` so slider X-rays through `ksq` are properly treated as
///   attacking the far side of the king).
/// - Both [`drop_has_king_escape`] and [`board_move_has_king_escape`] return
///   `true` ONLY when they prove that at least one square in `safe_bb` remains
///   a legal king move after the checking move `cmv`. Therefore, `true` implies
///   `evasion_needed_hand_mut(after_cmv) == Some(None)` (not a 1-ply mate, and
///   requires zero defender hand pieces to evade).
pub(crate) struct KingEscapeInfo {
    attacker: Color,
    safe_bb: Bb,
    occ_xray: Bb,
    atk_diag: Bb,
    atk_ortho: Bb,
    atk_lance: Bb,
    atk_lance_dir: usize,
}

impl KingEscapeInfo {
    /// Build a king-escape summary for `board` (`board.turn` is the attacker).
    /// Returns `None` if the defender has no king on the board.
    #[inline]
    pub(crate) fn build(board: &Board) -> Option<Self> {
        let attacker = board.turn;
        let defender = attacker.opp();
        let ksq = board.king_sq(defender)?;
        let occ_b = board.occ(Color::Black);
        let occ_w = board.occ(Color::White);
        let occ_all = occ_b | occ_w;
        let mut bb = BbBoard {
            occ: [occ_b, occ_w],
            kind: [0; 14],
        };
        let mut scan = occ_all;
        while scan != 0 {
            let sq = scan.trailing_zeros() as Square;
            scan &= scan - 1;
            if let Some(p) = board.squares[sq as usize] {
                bb.kind[p.kind as usize] |= bb_bit(sq);
            }
        }
        let t = bb_tables();
        let occ_xray = occ_all & !bb_bit(ksq);
        let mine = bb.occ[attacker as usize];
        let atk_king = bb.kind[PieceKind::King as usize] & mine;
        let neigh = t.step_attack[PieceKind::King as usize][defender as usize][ksq as usize]
            & !bb.occ[defender as usize]
            & !atk_king;
        let mut safe_bb: Bb = 0;
        let mut rem = neigh;
        while rem != 0 {
            let sq = rem.trailing_zeros() as Square;
            rem &= rem - 1;
            if !square_attacked_bb(&bb, t, sq, attacker, occ_xray) {
                safe_bb |= bb_bit(sq);
            }
        }
        let atk_diag =
            (bb.kind[PieceKind::Bishop as usize] | bb.kind[PieceKind::Horse as usize]) & mine;
        let atk_ortho =
            (bb.kind[PieceKind::Rook as usize] | bb.kind[PieceKind::Dragon as usize]) & mine;
        let atk_lance = bb.kind[PieceKind::Lance as usize] & mine;
        let atk_lance_dir = if attacker == Color::Black { 7 } else { 6 };
        Some(Self {
            attacker,
            safe_bb,
            occ_xray,
            atk_diag,
            atk_ortho,
            atk_lance,
            atk_lance_dir,
        })
    }

    /// Sound O(1) sufficient condition proving that dropping `pk` on empty
    /// square `to` cannot be a 1-ply mate AND leaves a non-drop king evasion
    /// (`evasion_needed_hand_mut == Some(None)`).
    ///
    /// Note: if `to` itself is in `safe_bb`, `to` is not in `drop_atk` (a piece
    /// does not attack its own square) and no existing attacker piece defends
    /// `to` under `occ_xray` (adding a piece on `to` can only block rays, never
    /// open them), so the defender king can legally capture on `to`.
    #[inline]
    pub(crate) fn drop_has_king_escape(&self, pk: PieceKind, to: Square) -> bool {
        if self.safe_bb == 0 {
            return false;
        }
        let t = bb_tables();
        let occ_after = self.occ_xray | bb_bit(to);
        let drop_atk = attacks_from(t, pk, self.attacker, to, occ_after);
        (self.safe_bb & !drop_atk) != 0
    }

    /// Sound O(1) sufficient condition proving that moving an attacker piece
    /// from `from_sq` to `to` (resulting in piece kind `new_pk`) cannot be a
    /// 1-ply mate AND leaves a non-drop king evasion
    /// (`evasion_needed_hand_mut == Some(None)`).
    #[inline]
    pub(crate) fn board_move_has_king_escape(
        &self,
        from_sq: Square,
        to: Square,
        new_pk: PieceKind,
    ) -> bool {
        if self.safe_bb == 0 {
            return false;
        }
        let t = bb_tables();
        let occ_after = (self.occ_xray & !bb_bit(from_sq)) | bb_bit(to);
        let moved_atk = attacks_from(t, new_pk, self.attacker, to, occ_after);
        // Defender king may never capture the attacker's king if it moved into `safe_bb`.
        let king_mask = if new_pk == PieceKind::King {
            bb_bit(to)
        } else {
            0
        };
        let mut cand = self.safe_bb & !moved_atk & !king_mask;
        if cand == 0 {
            return false;
        }
        let excl = bb_bit(from_sq) | bb_bit(to);
        let diag = self.atk_diag & !excl;
        let ortho = self.atk_ortho & !excl;
        let lance = self.atk_lance & !excl;
        let (ff, fr) = (file_of(from_sq), rank_of(from_sq));
        while cand != 0 {
            let sq = cand.trailing_zeros() as Square;
            cand &= cand - 1;
            if sq == from_sq {
                // `from_sq` was already unattacked by every other attacker piece
                // (since `from_sq ∈ safe_bb`), and vacating `from_sq` cannot
                // uncover a slider ray onto `from_sq` itself.
                return true;
            }
            let df = ff - file_of(sq);
            let dr = fr - rank_of(sq);
            let dir_opt = if df == 0 {
                if dr < 0 {
                    Some(6)
                } else {
                    Some(7)
                }
            } else if dr == 0 {
                if df < 0 {
                    Some(4)
                } else {
                    Some(5)
                }
            } else if df.abs() == dr.abs() {
                match (df < 0, dr < 0) {
                    (true, true) => Some(0),
                    (false, true) => Some(1),
                    (true, false) => Some(2),
                    (false, false) => Some(3),
                }
            } else {
                None
            };
            let Some(dir) = dir_opt else {
                // Not aligned with `from_sq`, so vacating `from_sq` cannot
                // uncover any sliding attack onto `sq`.
                return true;
            };
            let ray = ray_attacks(t, sq, dir, occ_after);
            let discovered = if dir < 4 {
                (ray & diag) != 0
            } else {
                (ray & ortho) != 0 || (dir == self.atk_lance_dir && (ray & lance) != 0)
            };
            if !discovered {
                return true;
            }
        }
        false
    }

    /// Unified move check for a legal checking move `cmv` on `board`
    /// (`board.turn == attacker`).
    #[inline]
    pub(crate) fn move_has_king_escape(&self, board: &Board, cmv: Move) -> bool {
        if let Some(from_sq) = cmv.from {
            let Some(orig) = board.squares[from_sq as usize] else {
                return false;
            };
            let new_pk = if cmv.promote {
                orig.kind.promoted().unwrap_or(orig.kind)
            } else {
                orig.kind
            };
            self.board_move_has_king_escape(from_sq, cmv.to, new_pk)
        } else if let Some(pk) = cmv.drop_kind {
            self.drop_has_king_escape(pk, cmv.to)
        } else {
            false
        }
    }

    /// Sound O(1) test for ply-3 `atk_cap` widening: returns `false` ONLY when
    /// it proves that dropping a piece of kind `hk` on `board` (`board.turn == attacker`)
    /// can NEVER deliver a legal 1-ply mate AND can NEVER require a defender hand
    /// piece (`Some(Some(def_hk))`) to evade.
    ///
    /// - `HandKind::Pawn`: always `false`. By the uchifuzume (打ち歩詰め) rule, a
    ///   pawn drop that mates in 1 ply is illegal; and because a pawn is a step
    ///   piece (non-slider), any legal non-mating pawn drop has a non-drop
    ///   evasion (`Some(None)`), never an interposition-only evasion.
    /// - Non-pawn `hk`: returns `false` iff every legal drop-check square `to`
    ///   for `hk` satisfies [`drop_has_king_escape`], which proves a surviving
    ///   non-drop king move (`evasion_needed_hand_mut == Some(None)`).
    #[inline]
    pub(crate) fn can_drop_mate1_candidate(&self, board: &Board, hk: HandKind) -> bool {
        if hk == HandKind::Pawn {
            return false;
        }
        let mover = board.turn;
        let opp = mover.opp();
        let Some(ksq) = board.king_sq(opp) else {
            return false;
        };
        let kind = hk.to_piece_kind();
        let (squares, len) = drop_check_squares(board, kind, ksq, mover);
        for &to in &squares[..len] {
            if !drop_square_ok(board, mover, hk, to) {
                continue;
            }
            if !self.drop_has_king_escape(kind, to) {
                return true;
            }
        }
        false
    }

    /// Debug-only full parallel verification of `can_drop_mate1_candidate == false`:
    /// verifies every legal drop-check square of `hk` on `board` cannot mate in
    /// 1 ply and cannot require a defender hand piece (`Some(Some(_))`).
    #[cfg(debug_assertions)]
    pub(crate) fn debug_assert_no_drop_mate1(&self, board: &mut Board, hk: HandKind) {
        let mover = board.turn;
        let opp = mover.opp();
        let Some(ksq) = board.king_sq(opp) else {
            return;
        };
        if in_check(board, mover) {
            return;
        }
        let kind = hk.to_piece_kind();
        let (squares, len) = drop_check_squares(board, kind, ksq, mover);
        if len == 0 {
            return;
        }
        let hand_mut = match mover {
            Color::Black => &mut board.hand_black[hk as usize],
            Color::White => &mut board.hand_white[hk as usize],
        };
        *hand_mut += 1;
        for &to in &squares[..len] {
            if !drop_square_ok(board, mover, hk, to) {
                continue;
            }
            let mv = Move {
                from: None,
                to,
                promote: false,
                drop_kind: Some(kind),
            };
            let u = board.make_move(mv);
            let needed = evasion_needed_hand_mut(board);
            board.unmake_move(mv, u);
            if hk == HandKind::Pawn {
                // Pawn drop: either uchifuzume (None -> illegal) or non-drop evasion (Some(None)).
                // A step piece can NEVER require a drop interposition (Some(Some(_))).
                debug_assert!(
                    !matches!(needed, Some(Some(_))),
                    "Pawn drop unexpectedly required defender hand on {to}"
                );
            } else {
                debug_assert_eq!(
                    needed,
                    Some(None),
                    "can_drop_mate1_candidate false negative for {hk:?} on {to} (needed={needed:?})"
                );
            }
        }
        let hand_mut = match mover {
            Color::Black => &mut board.hand_black[hk as usize],
            Color::White => &mut board.hand_white[hk as usize],
        };
        *hand_mut -= 1;
    }
}
