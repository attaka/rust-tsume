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

#[inline]
fn path_clear(
    board: &Board,
    from: Square,
    target: Square,
    sdf: i32,
    sdr: i32,
    vacated: Option<Square>,
) -> bool {
    let (mut f, mut r) = (file_of(from) + sdf, rank_of(from) + sdr);
    loop {
        let Some(sq) = make_sq(f, r) else {
            return false;
        };
        if sq == target {
            return true;
        }
        if Some(sq) != vacated && board.squares[sq as usize].is_some() {
            return false;
        }
        f += sdf;
        r += sdr;
    }
}

/// Does the piece on `from` attack `target`? Allocation-free.
pub fn piece_attacks_square(board: &Board, from: Square, piece: Piece, target: Square) -> bool {
    piece_attacks_square_excluding(board, from, piece, target, None)
}

#[inline]
fn piece_attacks_square_excluding(
    board: &Board,
    from: Square,
    piece: Piece,
    target: Square,
    vacated: Option<Square>,
) -> bool {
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
        PieceKind::Lance => {
            df == 0 && dr.signum() == f && path_clear(board, from, target, 0, f, vacated)
        }
        PieceKind::Bishop | PieceKind::Horse => {
            df.abs() == dr.abs()
                && path_clear(board, from, target, df.signum(), dr.signum(), vacated)
        }
        PieceKind::Rook | PieceKind::Dragon => {
            (df == 0 || dr == 0)
                && path_clear(board, from, target, df.signum(), dr.signum(), vacated)
        }
        _ => false,
    }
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
    let mut bb = board.occ(by);
    while bb != 0 {
        let sq = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        if let Some(p) = board.squares[sq as usize] {
            if piece_attacks_square(board, sq, p, target) {
                return true;
            }
        }
    }
    false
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

/// Promotion variants for a board move, mirroring the rules used by
/// the original generator: both choices inside the promotion zone,
/// promotion only when the piece would otherwise have no move.
fn push_move_variants(out: &mut Vec<Move>, from: Square, to: Square, piece: Piece) {
    let mover = piece.color;
    let can_promote = piece.kind.promoted().is_some();
    let zone = in_promotion_zone(mover, rank_of(from)) || in_promotion_zone(mover, rank_of(to));
    if can_promote && zone {
        if is_dead_rank(mover, piece.kind, rank_of(to)) {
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

/// Squares of `by`-coloured pieces that attack `target`.
pub fn attackers_of(board: &Board, target: Square, by: Color) -> Vec<Square> {
    let mut out = Vec::new();
    let mut bb = board.occ(by);
    while bb != 0 {
        let sq = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        if let Some(p) = board.squares[sq as usize] {
            if piece_attacks_square(board, sq, p, target) {
                out.push(sq);
            }
        }
    }
    out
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
    let mover = board.turn;
    let mut real: Vec<Move> = Vec::new();
    let mut inter: Vec<Move> = Vec::new();
    let Some(ksq) = board.king_sq(mover) else {
        return (real, inter);
    };
    let checkers = attackers_of(board, ksq, mover.opp());
    if checkers.is_empty() {
        return (legal_moves(board), inter);
    }
    let mut work = board.clone();
    let has_opp_king = board.king_sq(mover.opp()).is_some();
    let mut is_legal = |mv: Move| -> bool {
        let u = work.make_move(mv);
        let ok = !in_check(&work, mover);
        work.unmake_move(mv, u);
        ok
    };
    // King moves (real defences).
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
            real.push(mv);
        }
    }
    if checkers.len() == 1 {
        let csq = checkers[0];
        let cpiece = board.squares[csq as usize].unwrap();
        let occ_mover = board.occ(mover) & !(1u128 << ksq);
        let mut cands = Vec::with_capacity(2);
        // Captures of the checking piece (real defences).
        let mut bb = occ_mover;
        while bb != 0 {
            let sq = bb.trailing_zeros() as Square;
            bb &= bb - 1;
            let Some(p) = board.squares[sq as usize] else {
                continue;
            };
            if piece_attacks_square(board, sq, p, csq) {
                cands.clear();
                push_move_variants(&mut cands, sq, csq, p);
                for &mv in &cands {
                    if is_legal(mv) {
                        real.push(mv);
                    }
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
                let mut bb = occ_mover;
                while bb != 0 {
                    let sq = bb.trailing_zeros() as Square;
                    bb &= bb - 1;
                    let Some(p) = board.squares[sq as usize] else {
                        continue;
                    };
                    if piece_attacks_square(board, sq, p, bsq) {
                        cands.clear();
                        push_move_variants(&mut cands, sq, bsq, p);
                        for &mv in &cands {
                            if is_legal(mv) {
                                inter.push(mv);
                            }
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
    (real, inter)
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
    let checkers = attackers_of(board, ksq, mover.opp());
    if checkers.is_empty() {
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
    if checkers.len() == 1 {
        let csq = checkers[0];
        let cpiece = board.squares[csq as usize].unwrap();
        let occ_mover = board.occ(mover) & !(1u128 << ksq);
        let mut cands = Vec::with_capacity(2);
        let mut bb = occ_mover;
        while bb != 0 {
            let sq = bb.trailing_zeros() as Square;
            bb &= bb - 1;
            let Some(p) = board.squares[sq as usize] else {
                continue;
            };
            if piece_attacks_square(board, sq, p, csq) {
                cands.clear();
                push_move_variants(&mut cands, sq, csq, p);
                for &mv in &cands {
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
                        cands.clear();
                        push_move_variants(&mut cands, sq, bsq, p);
                        for &mv in &cands {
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

/// Friendly pieces that alone block one of our sliders' rays to the king.
fn discovered_check_blockers(board: &Board, king: Square, mover: Color) -> u128 {
    let mut blockers = 0;
    for &(df, dr) in STEP_KING {
        let mut file = file_of(king) + df;
        let mut rank = rank_of(king) + dr;
        let mut blocker = None;
        while let Some(sq) = make_sq(file, rank) {
            if let Some(piece) = board.squares[sq as usize] {
                if piece.color != mover {
                    break;
                }
                if let Some(origin) = blocker {
                    if slide_dirs(piece.kind, mover).contains(&(-df, -dr)) {
                        blockers |= 1u128 << origin;
                    }
                    break;
                }
                blocker = Some(sq);
            }
            file += df;
            rank += dr;
        }
    }
    blockers
}

/// Checking moves for the attacker (side to move), with uchifuzume
/// removed: a pawn drop that delivers immediate mate is illegal and
/// excluded. Same result set as filtering all legal moves, but drops
/// are only generated on squares that attack the opponent king.
pub fn checking_moves(board: &Board) -> Vec<Move> {
    let mover = board.turn;
    let opp = mover.opp();
    let Some(king) = board.king_sq(opp) else {
        return Vec::new();
    };
    // Accepted SFENs can already have the opponent in check. In that
    // case unrelated moves may preserve the check.
    let already_checked = is_attacked(board, king, mover);
    let blockers = if already_checked {
        0
    } else {
        discovered_check_blockers(board, king, mover)
    };
    let own_has_king = board.king_sq(mover).is_some();
    let mut work = board.clone();
    let mut out = Vec::new();
    let mut cands = Vec::with_capacity(2);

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
                    return;
                }
            }
            cands.clear();
            push_move_variants(&mut cands, sq, to, piece);
            for &mv in &cands {
                if !already_checked && blockers & (1u128 << sq) == 0 {
                    let landed = Piece {
                        kind: if mv.promote {
                            piece.kind.promoted().unwrap()
                        } else {
                            piece.kind
                        },
                        color: mover,
                    };
                    if !piece_attacks_square_excluding(board, to, landed, king, Some(sq)) {
                        continue;
                    }
                }
                let u = work.make_move(mv);
                let legal = !own_has_king || !in_check(&work, mover);
                let gives_check = legal && in_check(&work, opp);
                work.unmake_move(mv, u);
                if gives_check {
                    out.push(mv);
                }
            }
        });
    }

    if let Some(ksq) = board.king_sq(opp) {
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
                if !own_has_king && kind != PieceKind::Pawn {
                    out.push(mv);
                    continue;
                }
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
    out
}
