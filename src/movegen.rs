use crate::board::{file_of, make_sq, rank_of, Board, Move, Square};
use crate::piece::{Color, HandKind, Piece, PieceKind};

fn step_offsets(kind: PieceKind, color: Color) -> Vec<(i32, i32)> {
    let f = color.forward();
    match kind {
        PieceKind::Pawn => vec![(0, f)],
        PieceKind::Knight => vec![(-1, 2 * f), (1, 2 * f)],
        PieceKind::Silver => vec![(0, f), (-1, f), (1, f), (-1, -f), (1, -f)],
        k if k.is_gold_like() => vec![(0, f), (-1, f), (1, f), (-1, 0), (1, 0), (0, -f)],
        PieceKind::King => vec![
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ],
        PieceKind::Horse => vec![(-1, 0), (1, 0), (0, -1), (0, 1)],
        PieceKind::Dragon => vec![(-1, -1), (1, -1), (-1, 1), (1, 1)],
        _ => vec![],
    }
}

fn slide_dirs(kind: PieceKind, color: Color) -> Vec<(i32, i32)> {
    let f = color.forward();
    match kind {
        PieceKind::Lance => vec![(0, f)],
        PieceKind::Bishop | PieceKind::Horse => vec![(-1, -1), (1, -1), (-1, 1), (1, 1)],
        PieceKind::Rook | PieceKind::Dragon => vec![(-1, 0), (1, 0), (0, -1), (0, 1)],
        _ => vec![],
    }
}

/// All squares a piece on `sq` attacks / can move to, ignoring promotion,
/// own-king safety, and the prohibition on capturing a king is NOT applied
/// here (attack detection needs to include the king square).
pub fn piece_destinations(board: &Board, sq: Square, piece: Piece) -> Vec<Square> {
    let mut out = Vec::new();
    let (f0, r0) = (file_of(sq), rank_of(sq));
    for (df, dr) in step_offsets(piece.kind, piece.color) {
        if let Some(to) = make_sq(f0 + df, r0 + dr) {
            match board.squares[to as usize] {
                Some(p) if p.color == piece.color => {}
                _ => out.push(to),
            }
        }
    }
    for (df, dr) in slide_dirs(piece.kind, piece.color) {
        let (mut f, mut r) = (f0, r0);
        loop {
            f += df;
            r += dr;
            let Some(to) = make_sq(f, r) else { break };
            match board.squares[to as usize] {
                None => out.push(to),
                Some(p) => {
                    if p.color != piece.color {
                        out.push(to);
                    }
                    break;
                }
            }
        }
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
        let Some(sq) = make_sq(f, r) else { return false };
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
        PieceKind::Lance => {
            df == 0 && dr.signum() == f && path_clear(board, from, target, 0, f)
        }
        PieceKind::Bishop | PieceKind::Horse => {
            df.abs() == dr.abs()
                && path_clear(board, from, target, df.signum(), dr.signum())
        }
        PieceKind::Rook | PieceKind::Dragon => {
            (df == 0 || dr == 0)
                && path_clear(board, from, target, df.signum(), dr.signum())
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
    for sq in 0..81u8 {
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && piece_attacks_square(board, sq, p, target) {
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
            out.push(Move { from: Some(from), to, promote: true, drop_kind: None });
        } else {
            out.push(Move { from: Some(from), to, promote: false, drop_kind: None });
            out.push(Move { from: Some(from), to, promote: true, drop_kind: None });
        }
    } else {
        out.push(Move { from: Some(from), to, promote: false, drop_kind: None });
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
            if board.squares[s] == Some(Piece { kind: PieceKind::Pawn, color: mover }) {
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
    for sq in 0..81u8 {
        let Some(piece) = board.squares[sq as usize] else {
            continue;
        };
        if piece.color != mover {
            continue;
        }
        for to in piece_destinations(board, sq, piece) {
            if let Some(dest) = board.squares[to as usize] {
                if dest.kind == PieceKind::King {
                    continue; // cannot capture the king
                }
            }
            push_move_variants(&mut out, sq, to, piece);
        }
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
            out.push(Move { from: None, to, promote: false, drop_kind: Some(kind) });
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
    for sq in 0..81u8 {
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && piece_attacks_square(board, sq, p, target) {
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
    let legal = |mv: &Move| !in_check(&board.apply(*mv), mover);
    // King moves (real defences).
    let king_piece = board.squares[ksq as usize].unwrap();
    for to in piece_destinations(board, ksq, king_piece) {
        if let Some(dest) = board.squares[to as usize] {
            if dest.kind == PieceKind::King {
                continue;
            }
        }
        let mv = Move { from: Some(ksq), to, promote: false, drop_kind: None };
        if legal(&mv) {
            real.push(mv);
        }
    }
    if checkers.len() == 1 {
        let csq = checkers[0];
        let cpiece = board.squares[csq as usize].unwrap();
        // Captures of the checking piece (real defences).
        for sq in 0..81u8 {
            if sq == ksq {
                continue;
            }
            let Some(p) = board.squares[sq as usize] else { continue };
            if p.color != mover {
                continue;
            }
            if piece_attacks_square(board, sq, p, csq) {
                let mut cands = Vec::new();
                push_move_variants(&mut cands, sq, csq, p);
                for mv in cands {
                    if legal(&mv) {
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
                for sq in 0..81u8 {
                    if sq == ksq {
                        continue;
                    }
                    let Some(p) = board.squares[sq as usize] else { continue };
                    if p.color != mover {
                        continue;
                    }
                    if piece_attacks_square(board, sq, p, bsq) {
                        let mut cands = Vec::new();
                        push_move_variants(&mut cands, sq, bsq, p);
                        for mv in cands {
                            if legal(&mv) {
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
                    // A drop can never expose the own king, but a
                    // pawn drop that mates the attacker's king
                    // (reverse check) is uchifuzume and illegal.
                    let mv = Move {
                        from: None,
                        to: bsq,
                        promote: false,
                        drop_kind: Some(hk.to_piece_kind()),
                    };
                    if !is_uchifuzume(board, mv) {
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
    let legal = |mv: Move| !in_check(&board.apply(mv), mover);
    let king_piece = board.squares[ksq as usize].unwrap();
    for to in piece_destinations(board, ksq, king_piece) {
        if let Some(dest) = board.squares[to as usize] {
            if dest.kind == PieceKind::King {
                continue;
            }
        }
        let mv = Move { from: Some(ksq), to, promote: false, drop_kind: None };
        if legal(mv) {
            return true;
        }
    }
    if checkers.len() == 1 {
        let csq = checkers[0];
        let cpiece = board.squares[csq as usize].unwrap();
        let mut cands = Vec::new();
        for sq in 0..81u8 {
            if sq == ksq {
                continue;
            }
            let Some(p) = board.squares[sq as usize] else { continue };
            if p.color != mover {
                continue;
            }
            if piece_attacks_square(board, sq, p, csq) {
                cands.clear();
                push_move_variants(&mut cands, sq, csq, p);
                for &mv in &cands {
                    if legal(mv) {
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
                    if hk != HandKind::Pawn {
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
                for sq in 0..81u8 {
                    if sq == ksq {
                        continue;
                    }
                    let Some(p) = board.squares[sq as usize] else { continue };
                    if p.color != mover {
                        continue;
                    }
                    if piece_attacks_square(board, sq, p, bsq) {
                        cands.clear();
                        push_move_variants(&mut cands, sq, bsq, p);
                        for &mv in &cands {
                            if legal(mv) {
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
fn drop_check_squares(board: &Board, kind: PieceKind, ksq: Square, mover: Color) -> Vec<Square> {
    let mut out = Vec::new();
    let (kf, kr) = (file_of(ksq), rank_of(ksq));
    match kind {
        PieceKind::Pawn | PieceKind::Knight | PieceKind::Silver | PieceKind::Gold => {
            for (df, dr) in step_offsets(kind, mover) {
                if let Some(s) = make_sq(kf - df, kr - dr) {
                    if board.squares[s as usize].is_none() {
                        out.push(s);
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
                out.push(s);
                rank -= f;
            }
        }
        PieceKind::Bishop => {
            for (df, dr) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
                let (mut f, mut r) = (kf + df, kr + dr);
                while let Some(s) = make_sq(f, r) {
                    if board.squares[s as usize].is_some() {
                        break;
                    }
                    out.push(s);
                    f += df;
                    r += dr;
                }
            }
        }
        PieceKind::Rook => {
            for (df, dr) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let (mut f, mut r) = (kf + df, kr + dr);
                while let Some(s) = make_sq(f, r) {
                    if board.squares[s as usize].is_some() {
                        break;
                    }
                    out.push(s);
                    f += df;
                    r += dr;
                }
            }
        }
        _ => {}
    }
    out
}

/// Checking moves for the attacker (side to move), with uchifuzume
/// removed: a pawn drop that delivers immediate mate is illegal and
/// excluded. Same result set as filtering all legal moves, but drops
/// are only generated on squares that attack the opponent king.
pub fn checking_moves(board: &Board) -> Vec<Move> {
    let mover = board.turn;
    let opp = mover.opp();
    let mut out = Vec::new();
    for mv in pseudo_legal_board_moves(board) {
        let next = board.apply(mv);
        if in_check(&next, mover) {
            continue;
        }
        if !in_check(&next, opp) {
            continue;
        }
        out.push(mv);
    }
    if let Some(ksq) = board.king_sq(opp) {
        for hk in HandKind::ALL {
            if board.hand(mover)[hk as usize] == 0 {
                continue;
            }
            let kind = hk.to_piece_kind();
            let mut squares = drop_check_squares(board, kind, ksq, mover);
            squares.sort_unstable();
            squares.dedup();
            for to in squares {
                if !drop_square_ok(board, mover, hk, to) {
                    continue;
                }
                let mv = Move { from: None, to, promote: false, drop_kind: Some(kind) };
                let next = board.apply(mv);
                if in_check(&next, mover) {
                    continue;
                }
                if !in_check(&next, opp) {
                    continue;
                }
                // uchifuzume: pawn-drop mate is forbidden
                if kind == PieceKind::Pawn && is_mated(&next) {
                    continue;
                }
                out.push(mv);
            }
        }
    }
    out
}
