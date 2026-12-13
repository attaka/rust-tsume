use crate::piece::{Color, HandKind, Piece, PieceKind};

pub type Square = u8; // 0..=80, sq = rank*9+file, file 0=9筋, rank 0=1段

pub fn file_of(sq: Square) -> i32 {
    (sq % 9) as i32
}
pub fn rank_of(sq: Square) -> i32 {
    (sq / 9) as i32
}
pub fn make_sq(file: i32, rank: i32) -> Option<Square> {
    if (0..9).contains(&file) && (0..9).contains(&rank) {
        Some((rank * 9 + file) as Square)
    } else {
        None
    }
}
pub fn sq_to_usi(sq: Square) -> String {
    let file_num = 9 - file_of(sq);
    let rank_char = (b'a' + rank_of(sq) as u8) as char;
    format!("{}{}", file_num, rank_char)
}
pub fn usi_to_sq(s: &str) -> Option<Square> {
    let b = s.as_bytes();
    if b.len() != 2 {
        return None;
    }
    let file_num = (b[0] as char).to_digit(10)? as i32;
    let rank = (b[1] as i32) - ('a' as i32);
    make_sq(9 - file_num, rank)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Move {
    pub from: Option<Square>,
    pub to: Square,
    pub promote: bool,
    pub drop_kind: Option<PieceKind>,
}
impl Move {
    pub fn from_usi(s: &str) -> Option<Move> {
        // Byte-slicing below is only safe on ASCII input; a non-ASCII
        // token could otherwise panic on a char boundary.
        if !s.is_ascii() {
            return None;
        }
        let b = s.as_bytes();
        if b.len() == 4 && b[1] == b'*' {
            // Drops are limited to hand kinds. Parsing through
            // `HandKind` rejects the king (`K*5e`) and promoted kinds,
            // which are never legal and used to reach `make_move`'s
            // unwrap and panic. A drop token is exactly four bytes.
            let kind = HandKind::from_piece_char(b[0] as char)?.to_piece_kind();
            let to = usi_to_sq(&s[2..4])?;
            return Some(Move {
                from: None,
                to,
                promote: false,
                drop_kind: Some(kind),
            });
        }
        if b.len() == 4 || (b.len() == 5 && b[4] == b'+') {
            let from = usi_to_sq(&s[0..2])?;
            let to = usi_to_sq(&s[2..4])?;
            return Some(Move {
                from: Some(from),
                to,
                promote: b.len() == 5,
                drop_kind: None,
            });
        }
        None
    }
    pub fn to_usi(&self) -> String {
        match self.from {
            None => {
                let k = self.drop_kind.unwrap().sfen_char();
                format!("{}*{}", k, sq_to_usi(self.to))
            }
            Some(f) => {
                let mut s = format!("{}{}", sq_to_usi(f), sq_to_usi(self.to));
                if self.promote {
                    s.push('+');
                }
                s
            }
        }
    }
}

// ---- Zobrist hashing (deterministic, SplitMix64-generated tables) ----
const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}
const fn build_sq_table_seeded(mut seed: u64) -> [[u64; 81]; 28] {
    let mut table = [[0u64; 81]; 28];
    let mut i = 0;
    while i < 28 {
        let mut j = 0;
        while j < 81 {
            seed = splitmix64(seed);
            table[i][j] = seed;
            j += 1;
        }
        i += 1;
    }
    table
}
const fn build_hand_table_seeded(mut seed: u64) -> [[[u64; 20]; 7]; 2] {
    let mut table = [[[0u64; 20]; 7]; 2];
    let mut c = 0;
    while c < 2 {
        let mut k = 0;
        while k < 7 {
            let mut n = 0;
            while n < 20 {
                seed = splitmix64(seed);
                table[c][k][n] = seed;
                n += 1;
            }
            k += 1;
        }
        c += 1;
    }
    table
}
pub static Z_SQ: [[u64; 81]; 28] = build_sq_table_seeded(0x12345678ABCDEF01u64);
pub static Z_SQ2: [[u64; 81]; 28] = build_sq_table_seeded(0x9E3779B97F4A7C15u64);
pub static Z_HAND: [[[u64; 20]; 7]; 2] = build_hand_table_seeded(0x0FEDCBA987654321u64);
pub static Z_HAND2: [[[u64; 20]; 7]; 2] = build_hand_table_seeded(0x517CC1B727220A95u64);
pub const Z_TURN: u64 = 0xA0761D6478BD642F;
pub const Z_TURN2: u64 = 0xE7037ED1A0B428DB;

fn piece_key(piece: Piece, sq: Square) -> u64 {
    let idx = piece.kind.index() * 2 + (piece.color == Color::White) as usize;
    Z_SQ[idx][sq as usize]
}
fn piece_key2(piece: Piece, sq: Square) -> u64 {
    let idx = piece.kind.index() * 2 + (piece.color == Color::White) as usize;
    Z_SQ2[idx][sq as usize]
}
fn hand_key(color: Color, hk: HandKind, count: u8) -> u64 {
    Z_HAND[(color == Color::White) as usize][hk as usize][count as usize]
}
fn hand_key2(color: Color, hk: HandKind, count: u8) -> u64 {
    Z_HAND2[(color == Color::White) as usize][hk as usize][count as usize]
}

/// Board-only hash pair for an arbitrary squares/turn snapshot; identical
/// to [`Board::compute_board_hashes`] for the same position. Used by
/// `ExactBoardKey::board_hashes` (proof.rs) for the BoundedTtDfpn seed.
pub(crate) fn board_hashes_from_squares(squares: &[Option<Piece>; 81], turn: Color) -> (u64, u64) {
    let mut h1 = 0u64;
    let mut h2 = 0u64;
    for sq in 0..81u8 {
        if let Some(p) = squares[sq as usize] {
            h1 ^= piece_key(p, sq);
            h2 ^= piece_key2(p, sq);
        }
    }
    if turn == Color::White {
        h1 ^= Z_TURN;
        h2 ^= Z_TURN2;
    }
    (h1, h2)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MoveUndo {
    prev_hash: u64,
    prev_board_hash: u64,
    prev_board_hash2: u64,
    captured: Option<Piece>,
    prev_king_sq: [Option<Square>; 2],
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Board {
    pub squares: [Option<Piece>; 81],
    pub hand_black: [u8; 7],
    pub hand_white: [u8; 7],
    pub turn: Color,
    pub hash: u64,
    pub board_hash: u64,
    pub board_hash2: u64,
    king_sq_cache: [Option<Square>; 2],
    occ: [u128; 2],
}

/// Standard shogi piece totals in [`HandKind`] order:
/// Pawn, Lance, Knight, Silver, Gold, Bishop, Rook = `(18, 4, 4, 4, 4, 2, 2)`
/// (#222 §1 `T`).
pub const STANDARD_PIECE_TOTALS: [u8; 7] = [18, 4, 4, 4, 4, 2, 2];

/// How the defender's hand in an SFEN is interpreted when constructing an
/// initial tsume position (#222 §1 condition 6).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DefenderHandMode {
    /// Keep the defender's hand exactly as written in the SFEN (no complement).
    Explicit,
    /// Standard tsume diagram convention: when the SFEN hand field omits
    /// defender pieces, fill `H_D = T - B_count - H_A`; when any defender
    /// piece is explicitly written, keep that explicit specification.
    ComplementIfOmitted,
}

/// Violation of the initial-position admissibility predicate `ValidInit(x_0)`
/// defined in Issue #222 §1.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum InitValidationError {
    /// Condition 1: side to move is not the attacker (`t(s_0) != A`).
    WrongTurn { expected: Color, actual: Color },
    /// Condition 2: the defender's king is already in check at the root
    /// (`Check_D(x_0)`).
    DefenderInCheck { defender: Color },
    /// Condition 3: the board does not contain exactly one defender king.
    DefenderKingCount { defender: Color, count: usize },
    /// Condition 4: the board contains more than one attacker king.
    AttackerKingCount { attacker: Color, count: usize },
    /// Condition 5 (and condition 6 complement overflow):
    /// `B_count(s_0) + H_A(s_0) + H_D(s_0) > T` for some piece kind.
    PieceCountExceeded { kind: HandKind, total: u32, max: u8 },
    /// Condition 7: two or more unpromoted pawns of the same side on one file.
    /// `file` is the shogi file number (`1..=9`).
    DoublePawn { color: Color, file: u8 },
    /// Condition 8: an unpromoted piece on a dead rank (pawn/lance on its
    /// farthest rank, or knight on its two farthest ranks).
    ImmobilePiece {
        color: Color,
        kind: PieceKind,
        square: Square,
    },
}

impl std::fmt::Display for InitValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::WrongTurn { expected, actual } => {
                write!(
                    f,
                    "initial turn must be attacker {expected:?}, got {actual:?}"
                )
            }
            Self::DefenderInCheck { defender } => {
                write!(
                    f,
                    "defender king ({defender:?}) is already in check at initial position"
                )
            }
            Self::DefenderKingCount { defender, count } => {
                write!(
                    f,
                    "defender ({defender:?}) must have exactly one king on the board (found {count})"
                )
            }
            Self::AttackerKingCount { attacker, count } => {
                write!(
                    f,
                    "attacker ({attacker:?}) must have at most one king on the board (found {count})"
                )
            }
            Self::PieceCountExceeded { kind, total, max } => {
                write!(
                    f,
                    "too many {:?} across board and hands ({total} > {max})",
                    kind.to_piece_kind()
                )
            }
            Self::DoublePawn { color, file } => {
                write!(
                    f,
                    "nifu: two or more unpromoted {color:?} pawns on file {file}"
                )
            }
            Self::ImmobilePiece {
                color,
                kind,
                square,
            } => {
                write!(
                    f,
                    "immobile unpromoted {color:?} {kind:?} on {} (dead rank)",
                    sq_to_usi(square)
                )
            }
        }
    }
}

impl std::error::Error for InitValidationError {}

fn board_piece_counts_and_kings(board: &Board) -> ([u8; 7], [usize; 2], [Option<Square>; 2]) {
    let mut counts = [0u8; 7];
    let mut kings = [0usize; 2];
    let mut king_sq = [None; 2];
    for (sq, piece) in board.squares.iter().enumerate() {
        let Some(piece) = piece else {
            continue;
        };
        if piece.kind == PieceKind::King {
            let ci = (piece.color == Color::White) as usize;
            kings[ci] += 1;
            if king_sq[ci].is_none() {
                king_sq[ci] = Some(sq as Square);
            }
        } else if let Some(hk) = piece.kind.as_hand_kind() {
            counts[hk as usize] = counts[hk as usize].saturating_add(1);
        }
    }
    (counts, kings, king_sq)
}

fn check_total_piece_counts(
    board_counts: &[u8; 7],
    hand_black: &[u8; 7],
    hand_white: &[u8; 7],
) -> Result<(), InitValidationError> {
    for hk in HandKind::ALL {
        let idx = hk as usize;
        let total = board_counts[idx] as u32 + hand_black[idx] as u32 + hand_white[idx] as u32;
        let max = STANDARD_PIECE_TOTALS[idx];
        if total > max as u32 {
            return Err(InitValidationError::PieceCountExceeded {
                kind: hk,
                total,
                max,
            });
        }
    }
    Ok(())
}

fn is_immobile_unpromoted(color: Color, kind: PieceKind, rank: i32) -> bool {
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

fn sfen_hand_mentions_color(hand_field: &str, color: Color) -> bool {
    if hand_field == "-" {
        return false;
    }
    match color {
        Color::Black => hand_field.chars().any(|c| c.is_ascii_uppercase()),
        Color::White => hand_field.chars().any(|c| c.is_ascii_lowercase()),
    }
}

fn validate_material(board: &Board) -> Result<(), String> {
    let (board_counts, kings, _) = board_piece_counts_and_kings(board);
    if let Err(InitValidationError::PieceCountExceeded { kind, total, max }) =
        check_total_piece_counts(&board_counts, &board.hand_black, &board.hand_white)
    {
        return Err(format!(
            "too many pieces of kind index {} across board and hands ({total} > {max})",
            kind.to_piece_kind().index()
        ));
    }
    if kings[0] > 1 || kings[1] > 1 {
        return Err("more than one king for one side".to_string());
    }
    Ok(())
}

impl Board {
    pub fn hand(&self, color: Color) -> &[u8; 7] {
        match color {
            Color::Black => &self.hand_black,
            Color::White => &self.hand_white,
        }
    }
    pub fn hand_mut(&mut self, color: Color) -> &mut [u8; 7] {
        match color {
            Color::Black => &mut self.hand_black,
            Color::White => &mut self.hand_white,
        }
    }
    #[inline]
    pub fn king_sq(&self, color: Color) -> Option<Square> {
        self.king_sq_cache[(color == Color::White) as usize]
    }
    #[inline]
    pub fn occ(&self, color: Color) -> u128 {
        self.occ[(color == Color::White) as usize]
    }
    #[inline]
    pub fn occ_all(&self) -> u128 {
        self.occ[0] | self.occ[1]
    }

    /// On-board piece counts `B_count(s)` with promoted pieces counted as their
    /// unpromoted base kinds, in [`HandKind`] order (Pawn..Rook). Kings are
    /// excluded.
    pub fn board_piece_counts(&self) -> [u8; 7] {
        board_piece_counts_and_kings(self).0
    }

    /// Return a copy of `self` with the defender's hand filled by the standard
    /// diagram complement formula `H_D = T - B_count - H_A` (#222 §1 condition 6).
    ///
    /// Fails with [`InitValidationError::PieceCountExceeded`] if
    /// `B_count[k] + H_A[k] > T[k]` for any piece kind `k`.
    pub fn with_complemented_defender_hand(
        &self,
        attacker: Color,
    ) -> Result<Board, InitValidationError> {
        let board_counts = self.board_piece_counts();
        let atk_hand = *self.hand(attacker);
        let mut def_hand = [0u8; 7];
        for hk in HandKind::ALL {
            let idx = hk as usize;
            let used = board_counts[idx] as u32 + atk_hand[idx] as u32;
            let max = STANDARD_PIECE_TOTALS[idx];
            if used > max as u32 {
                return Err(InitValidationError::PieceCountExceeded {
                    kind: hk,
                    total: used,
                    max,
                });
            }
            def_hand[idx] = max - used as u8;
        }
        let mut complemented = self.clone();
        *complemented.hand_mut(attacker.opp()) = def_hand;
        complemented.hash = complemented.compute_hash();
        Ok(complemented)
    }

    /// Validate all `ValidInit(x_0)` conditions from Issue #222 §1 for an
    /// initial tsume position where `attacker` is the attacking side (`A`):
    ///
    /// 1. Side to move is the attacker (`turn == attacker`).
    /// 2. Defender's king is not in check (`!Check_D(x_0)`).
    /// 3. Exactly one defender king on the board.
    /// 4. At most one attacker king on the board.
    /// 5. Piece totals across board (promoted counted as base) and both hands
    ///    do not exceed `STANDARD_PIECE_TOTALS`.
    /// 7. At most one unpromoted pawn per file for each side (no nifu).
    /// 8. No unpromoted immobile pieces on dead ranks (pawn/lance on farthest
    ///    rank, knight on two farthest ranks).
    ///
    /// (Condition 6, defender-hand complement for standard diagrams, is handled
    /// by [`Board::with_complemented_defender_hand`] and [`Board::from_sfen_init`].)
    pub fn validate_init(&self, attacker: Color) -> Result<(), InitValidationError> {
        // Condition 1: t(s_0) = A
        if self.turn != attacker {
            return Err(InitValidationError::WrongTurn {
                expected: attacker,
                actual: self.turn,
            });
        }

        let defender = attacker.opp();
        let (board_counts, kings, king_sq) = board_piece_counts_and_kings(self);
        let atk_idx = (attacker == Color::White) as usize;
        let def_idx = (defender == Color::White) as usize;

        // Condition 3: exactly one defender king
        if kings[def_idx] != 1 {
            return Err(InitValidationError::DefenderKingCount {
                defender,
                count: kings[def_idx],
            });
        }
        // Condition 4: at most one attacker king
        if kings[atk_idx] > 1 {
            return Err(InitValidationError::AttackerKingCount {
                attacker,
                count: kings[atk_idx],
            });
        }

        // Condition 5: B_count(s_0) + H_A(s_0) + H_D(s_0) <= T
        check_total_piece_counts(&board_counts, &self.hand_black, &self.hand_white)?;

        // Conditions 7 & 8: no nifu (unpromoted pawns per file, both sides)
        // and no immobile unpromoted pieces on dead ranks.
        let mut pawn_files = [[false; 9]; 2];
        for (sq, piece) in self.squares.iter().enumerate() {
            let Some(piece) = piece else {
                continue;
            };
            let sq = sq as Square;
            let rank = rank_of(sq);
            if is_immobile_unpromoted(piece.color, piece.kind, rank) {
                return Err(InitValidationError::ImmobilePiece {
                    color: piece.color,
                    kind: piece.kind,
                    square: sq,
                });
            }
            if piece.kind == PieceKind::Pawn {
                let ci = (piece.color == Color::White) as usize;
                let file_idx = file_of(sq) as usize;
                if pawn_files[ci][file_idx] {
                    return Err(InitValidationError::DoublePawn {
                        color: piece.color,
                        file: (9 - file_idx) as u8,
                    });
                }
                pawn_files[ci][file_idx] = true;
            }
        }

        // Condition 2: !Check_D(x_0)
        if let Some(def_ksq) = king_sq[def_idx] {
            if crate::movegen::is_attacked(self, def_ksq, attacker) {
                return Err(InitValidationError::DefenderInCheck { defender });
            }
        }

        Ok(())
    }

    /// Construct a `Board` directly from canonical `(squares, hand_black,
    /// hand_white, turn)` with zero heap allocations, computing `occ`,
    /// `king_sq_cache`, `hash`, `board_hash`, and `board_hash2` in a single
    /// pass. Used by `PackedBoard::decode()`.
    pub(crate) fn from_parts(
        squares: [Option<Piece>; 81],
        hand_black: [u8; 7],
        hand_white: [u8; 7],
        turn: Color,
    ) -> Board {
        let mut occ = [0u128; 2];
        let mut king_sq_cache = [None; 2];
        let mut h = 0u64;
        let mut bh1 = 0u64;
        let mut bh2 = 0u64;
        for sq in 0..81u8 {
            if let Some(p) = squares[sq as usize] {
                let c_idx = (p.color == Color::White) as usize;
                occ[c_idx] |= 1u128 << sq;
                if p.kind == PieceKind::King && king_sq_cache[c_idx].is_none() {
                    king_sq_cache[c_idx] = Some(sq);
                }
                let pk1 = piece_key(p, sq);
                h ^= pk1;
                bh1 ^= pk1;
                bh2 ^= piece_key2(p, sq);
            }
        }
        for hk in HandKind::ALL {
            let i = hk as usize;
            h ^= hand_key(Color::Black, hk, hand_black[i]);
            h ^= hand_key(Color::White, hk, hand_white[i]);
        }
        if turn == Color::White {
            h ^= Z_TURN;
            bh1 ^= Z_TURN;
            bh2 ^= Z_TURN2;
        }
        Board {
            squares,
            hand_black,
            hand_white,
            turn,
            hash: h,
            board_hash: bh1,
            board_hash2: bh2,
            king_sq_cache,
            occ,
        }
    }

    pub fn from_sfen(sfen: &str) -> Result<Board, String> {
        Self::from_sfen_impl(sfen, true)
    }

    /// Parse an SFEN as an initial tsume position and validate all
    /// `ValidInit(x_0)` conditions (#222 §1 conditions 1-8).
    ///
    /// Under [`DefenderHandMode::ComplementIfOmitted`], if the SFEN hand field
    /// does not mention any piece of the defender's color, the defender's hand
    /// is complemented via `H_D = T - B_count - H_A` before validation.
    pub fn from_sfen_init(
        sfen: &str,
        attacker: Color,
        mode: DefenderHandMode,
    ) -> Result<Board, String> {
        let mut board = Self::from_sfen_impl(sfen, false)?;
        if mode == DefenderHandMode::ComplementIfOmitted {
            let hand_field = sfen.split_whitespace().nth(2).unwrap_or("-");
            if !sfen_hand_mentions_color(hand_field, attacker.opp()) {
                board = board
                    .with_complemented_defender_hand(attacker)
                    .map_err(|e| e.to_string())?;
            }
        }
        board.validate_init(attacker).map_err(|e| e.to_string())?;
        Ok(board)
    }

    /// Parse an SFEN **without** the board+hands material check.
    ///
    /// For internal synthetic corpora (benchmarks, hash property tests)
    /// whose positions are intentionally impossible. Never use this for
    /// untrusted input; [`Board::from_sfen`] is the safe entry point.
    #[doc(hidden)]
    pub fn from_sfen_unchecked(sfen: &str) -> Result<Board, String> {
        Self::from_sfen_impl(sfen, false)
    }

    fn from_sfen_impl(sfen: &str, check_material: bool) -> Result<Board, String> {
        let parts: Vec<&str> = sfen.split_whitespace().collect();
        if parts.len() < 3 {
            return Err(format!("SFEN needs at least 3 fields: {sfen}"));
        }
        let mut board = Board {
            squares: [None; 81],
            hand_black: [0; 7],
            hand_white: [0; 7],
            turn: Color::Black,
            hash: 0,
            board_hash: 0,
            board_hash2: 0,
            king_sq_cache: [None; 2],
            occ: [0; 2],
        };
        let rows: Vec<&str> = parts[0].split('/').collect();
        if rows.len() != 9 {
            return Err(format!("SFEN board needs 9 rows: {}", parts[0]));
        }
        for (rank, row) in rows.iter().enumerate() {
            let mut file: i32 = 0;
            let mut promote_next = false;
            for c in row.chars() {
                if c == '+' {
                    promote_next = true;
                    continue;
                }
                if let Some(d) = c.to_digit(10) {
                    file += d as i32;
                    continue;
                }
                let base = PieceKind::from_sfen_char(c)
                    .ok_or_else(|| format!("unknown piece char {c}"))?;
                let kind = if promote_next {
                    base.promoted()
                        .ok_or_else(|| format!("cannot promote {c}"))?
                } else {
                    base
                };
                promote_next = false;
                let color = if c.is_ascii_uppercase() {
                    Color::Black
                } else {
                    Color::White
                };
                let sq = make_sq(file, rank as i32).ok_or("square out of range")?;
                board.squares[sq as usize] = Some(Piece { kind, color });
                board.occ[(color == Color::White) as usize] |= 1u128 << sq;
                if kind == PieceKind::King
                    && board.king_sq_cache[(color == Color::White) as usize].is_none()
                {
                    board.king_sq_cache[(color == Color::White) as usize] = Some(sq);
                }
                file += 1;
            }
            if file != 9 {
                return Err(format!("row {rank} does not sum to 9: {row}"));
            }
        }
        board.turn = match parts[1] {
            "b" => Color::Black,
            "w" => Color::White,
            other => return Err(format!("unknown turn {other}")),
        };
        // hands
        if parts[2] != "-" {
            // Validate counts against the number of pieces that exist
            // in shogi. Unchecked counts used to flow into the Zobrist
            // hand table (20 entries per kind) and panic on input such
            // as `20P` -- an SFEN error, not a crash. (Review P1-7,
            // 2026-12-01.)
            fn max_hand(hk: HandKind) -> u32 {
                match hk {
                    HandKind::Pawn => 18,
                    HandKind::Lance | HandKind::Knight | HandKind::Silver | HandKind::Gold => 4,
                    HandKind::Bishop | HandKind::Rook => 2,
                }
            }
            let mut count: u32 = 0;
            for c in parts[2].chars() {
                if let Some(d) = c.to_digit(10) {
                    count = count
                        .checked_mul(10)
                        .and_then(|v| v.checked_add(d))
                        .ok_or_else(|| format!("hand count too large in {}", parts[2]))?;
                    if count > 18 {
                        return Err(format!("hand count too large in {}", parts[2]));
                    }
                    continue;
                }
                let hk =
                    HandKind::from_piece_char(c).ok_or_else(|| format!("unknown hand char {c}"))?;
                let n = if count == 0 { 1 } else { count };
                count = 0;
                let color = if c.is_ascii_uppercase() {
                    Color::Black
                } else {
                    Color::White
                };
                let total = board.hand(color)[hk as usize] as u32 + n;
                if total > max_hand(hk) {
                    return Err(format!(
                        "too many hand pieces {c} in {} (max {})",
                        parts[2],
                        max_hand(hk)
                    ));
                }
                board.hand_mut(color)[hk as usize] = total as u8;
            }
        }
        if check_material {
            validate_material(&board)?;
        }
        board.hash = board.compute_hash();
        let (bh1, bh2) = board.compute_board_hashes();
        board.board_hash = bh1;
        board.board_hash2 = bh2;
        Ok(board)
    }

    /// Full Zobrist recomputation; `apply` maintains the same value
    /// incrementally (a test asserts the two always agree).
    pub fn compute_hash(&self) -> u64 {
        let mut h = 0u64;
        for sq in 0..81u8 {
            if let Some(p) = self.squares[sq as usize] {
                h ^= piece_key(p, sq);
            }
        }
        for color in [Color::Black, Color::White] {
            for hk in HandKind::ALL {
                h ^= hand_key(color, hk, self.hand(color)[hk as usize]);
            }
        }
        if self.turn == Color::White {
            h ^= Z_TURN;
        }
        h
    }

    /// Full 128-bit board-only hash pair (squares + turn, hands excluded);
    /// `apply` maintains both values incrementally.
    pub fn compute_board_hashes(&self) -> (u64, u64) {
        let mut h1 = 0u64;
        let mut h2 = 0u64;
        for sq in 0..81u8 {
            if let Some(p) = self.squares[sq as usize] {
                h1 ^= piece_key(p, sq);
                h2 ^= piece_key2(p, sq);
            }
        }
        if self.turn == Color::White {
            h1 ^= Z_TURN;
            h2 ^= Z_TURN2;
        }
        (h1, h2)
    }

    pub fn to_sfen(&self) -> String {
        let mut out = String::new();
        for rank in 0..9 {
            let mut empty = 0;
            for file in 0..9 {
                let sq = (rank * 9 + file) as usize;
                match self.squares[sq] {
                    None => empty += 1,
                    Some(p) => {
                        if empty > 0 {
                            out.push_str(&empty.to_string());
                            empty = 0;
                        }
                        if p.kind.is_promoted() {
                            out.push('+');
                        }
                        let c = p.kind.sfen_char();
                        out.push(if p.color == Color::Black {
                            c
                        } else {
                            c.to_ascii_lowercase()
                        });
                    }
                }
            }
            if empty > 0 {
                out.push_str(&empty.to_string());
            }
            if rank < 8 {
                out.push('/');
            }
        }
        out.push_str(match self.turn {
            Color::Black => " b ",
            Color::White => " w ",
        });
        let mut hand_str = String::new();
        for color in [Color::Black, Color::White] {
            for hk in HandKind::ALL {
                let n = self.hand(color)[hk as usize];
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
            out.push('-');
        } else {
            out.push_str(&hand_str);
        }
        out.push_str(" 1");
        out
    }

    /// Apply a (pseudo-legal or legal) move in place, returning a [`MoveUndo`]
    /// token for zero-allocation rollback via [`Board::unmake_move`].
    ///
    /// This is the search hot path and trusts the move generators; it
    /// can panic on an arbitrary [`Move`]. Use [`Board::try_apply`] for
    /// untrusted input.
    #[inline]
    pub fn make_move(&mut self, mv: Move) -> MoveUndo {
        let prev_hash = self.hash;
        let prev_board_hash = self.board_hash;
        let prev_board_hash2 = self.board_hash2;
        let prev_king_sq = self.king_sq_cache;
        let mover = self.turn;
        let m_idx = (mover == Color::White) as usize;
        let mut h = prev_hash;
        let mut bh1 = prev_board_hash;
        let mut bh2 = prev_board_hash2;
        let mut captured = None;

        match mv.from {
            None => {
                let kind = mv.drop_kind.unwrap();
                let hk = kind.as_hand_kind().unwrap();
                let before = self.hand(mover)[hk as usize];
                h ^= hand_key(mover, hk, before);
                self.hand_mut(mover)[hk as usize] -= 1;
                h ^= hand_key(mover, hk, before - 1);
                let piece = Piece { kind, color: mover };
                self.squares[mv.to as usize] = Some(piece);
                self.occ[m_idx] |= 1u128 << mv.to;
                h ^= piece_key(piece, mv.to);
                bh1 ^= piece_key(piece, mv.to);
                bh2 ^= piece_key2(piece, mv.to);
                if piece.kind == PieceKind::King {
                    self.king_sq_cache[m_idx] = Some(mv.to);
                }
            }
            Some(from) => {
                let mut piece = self.squares[from as usize].take().unwrap();
                self.occ[(piece.color == Color::White) as usize] &= !(1u128 << from);
                h ^= piece_key(piece, from);
                bh1 ^= piece_key(piece, from);
                bh2 ^= piece_key2(piece, from);
                captured = self.squares[mv.to as usize];
                if let Some(cap) = captured {
                    self.occ[(cap.color == Color::White) as usize] &= !(1u128 << mv.to);
                    h ^= piece_key(cap, mv.to);
                    bh1 ^= piece_key(cap, mv.to);
                    bh2 ^= piece_key2(cap, mv.to);
                    if cap.kind == PieceKind::King {
                        self.king_sq_cache[(cap.color == Color::White) as usize] = None;
                    }
                    if let Some(hk) = cap.kind.as_hand_kind() {
                        let before = self.hand(mover)[hk as usize];
                        h ^= hand_key(mover, hk, before);
                        self.hand_mut(mover)[hk as usize] += 1;
                        h ^= hand_key(mover, hk, before + 1);
                    }
                }
                if mv.promote {
                    piece.kind = piece.kind.promoted().unwrap();
                }
                if piece.kind == PieceKind::King {
                    self.king_sq_cache[(piece.color == Color::White) as usize] = Some(mv.to);
                }
                self.squares[mv.to as usize] = Some(piece);
                self.occ[(piece.color == Color::White) as usize] |= 1u128 << mv.to;
                h ^= piece_key(piece, mv.to);
                bh1 ^= piece_key(piece, mv.to);
                bh2 ^= piece_key2(piece, mv.to);
            }
        }
        self.turn = mover.opp();
        h ^= Z_TURN;
        bh1 ^= Z_TURN;
        bh2 ^= Z_TURN2;
        self.hash = h;
        self.board_hash = bh1;
        self.board_hash2 = bh2;
        MoveUndo {
            prev_hash,
            prev_board_hash,
            prev_board_hash2,
            captured,
            prev_king_sq,
        }
    }

    /// Compute the hashes the board *would* have after `mv`, plus the piece
    /// `mv` would capture, without mutating the board. The returned tuple is
    /// `(hash, board_hash, board_hash2, captured)` and is exactly equal to
    /// the state after `make_move(mv)` (verified by unit test against
    /// `make_move` over the foundation corpus). Ported from the Stage 6
    /// board API for the BoundedTtDfpn transposition table.
    pub fn peek_move_hashes(&self, mv: Move) -> (u64, u64, u64, Option<Piece>) {
        let mover = self.turn;
        let mut h = self.hash;
        let mut bh1 = self.board_hash;
        let mut bh2 = self.board_hash2;
        let mut captured = None;
        match mv.from {
            None => {
                let kind = mv.drop_kind.unwrap();
                let hk = kind.as_hand_kind().unwrap();
                let before = self.hand(mover)[hk as usize];
                h ^= hand_key(mover, hk, before);
                h ^= hand_key(mover, hk, before - 1);
                let piece = Piece { kind, color: mover };
                h ^= piece_key(piece, mv.to);
                bh1 ^= piece_key(piece, mv.to);
                bh2 ^= piece_key2(piece, mv.to);
            }
            Some(from) => {
                let mut piece = self.squares[from as usize].unwrap();
                h ^= piece_key(piece, from);
                bh1 ^= piece_key(piece, from);
                bh2 ^= piece_key2(piece, from);
                captured = self.squares[mv.to as usize];
                if let Some(cap) = captured {
                    h ^= piece_key(cap, mv.to);
                    bh1 ^= piece_key(cap, mv.to);
                    bh2 ^= piece_key2(cap, mv.to);
                    if let Some(hk) = cap.kind.as_hand_kind() {
                        let before = self.hand(mover)[hk as usize];
                        h ^= hand_key(mover, hk, before);
                        h ^= hand_key(mover, hk, before + 1);
                    }
                }
                if mv.promote {
                    piece.kind = piece.kind.promoted().unwrap();
                }
                h ^= piece_key(piece, mv.to);
                bh1 ^= piece_key(piece, mv.to);
                bh2 ^= piece_key2(piece, mv.to);
            }
        }
        h ^= Z_TURN;
        bh1 ^= Z_TURN;
        bh2 ^= Z_TURN2;
        (h, bh1, bh2, captured)
    }

    /// The `board_hash` the board would have after `mv` (see
    /// [`Board::peek_move_hashes`]).
    #[inline]
    pub fn peek_board_hash(&self, mv: Move) -> u64 {
        self.peek_move_hashes(mv).1
    }

    /// Roll back a move made by [`Board::make_move`], restoring exact prior state.
    #[inline]
    pub fn unmake_move(&mut self, mv: Move, undo: MoveUndo) {
        self.turn = self.turn.opp();
        let mover = self.turn;
        let m_idx = (mover == Color::White) as usize;
        match mv.from {
            None => {
                self.squares[mv.to as usize] = None;
                self.occ[m_idx] &= !(1u128 << mv.to);
                let hk = mv.drop_kind.unwrap().as_hand_kind().unwrap();
                self.hand_mut(mover)[hk as usize] += 1;
            }
            Some(from) => {
                let mut piece = self.squares[mv.to as usize].take().unwrap();
                self.occ[(piece.color == Color::White) as usize] &= !(1u128 << mv.to);
                if mv.promote {
                    piece.kind = piece
                        .kind
                        .as_hand_kind()
                        .map_or(piece.kind, HandKind::to_piece_kind);
                }
                if let Some(cap) = undo.captured {
                    self.squares[mv.to as usize] = Some(cap);
                    self.occ[(cap.color == Color::White) as usize] |= 1u128 << mv.to;
                    if let Some(hk) = cap.kind.as_hand_kind() {
                        self.hand_mut(mover)[hk as usize] -= 1;
                    }
                }
                self.squares[from as usize] = Some(piece);
                self.occ[(piece.color == Color::White) as usize] |= 1u128 << from;
            }
        }
        self.hash = undo.prev_hash;
        self.board_hash = undo.prev_board_hash;
        self.board_hash2 = undo.prev_board_hash2;
        self.king_sq_cache = undo.prev_king_sq;
    }

    /// Apply a (pseudo-legal or legal) move, returning the new board.
    /// The Zobrist hashes and cached king squares are updated incrementally.
    ///
    /// Like [`Board::make_move`], this assumes input produced by the move
    /// generators; it can panic on an arbitrary [`Move`]. Use
    /// [`Board::try_apply`] for untrusted input.
    pub fn apply(&self, mv: Move) -> Board {
        let mut b = self.clone();
        b.make_move(mv);
        b
    }

    /// Apply `mv` only when it is a fully legal move for the side to
    /// move, returning `None` otherwise.
    ///
    /// [`Board::apply`] and [`Board::make_move`] assume generated input:
    /// on an arbitrary [`Move`] they can panic (empty origin, king
    /// promotion, king drop, dropping a piece that is not in hand) or
    /// silently violate the position invariants (dropping onto an
    /// occupied square, moving the opponent's pieces). Use this checked
    /// entry point for untrusted input such as USI/KIF text.
    pub fn try_apply(&self, mv: Move) -> Option<Board> {
        crate::movegen::legal_moves(self)
            .contains(&mv)
            .then(|| self.apply(mv))
    }

    /// Position key for repetition detection / memoisation (Zobrist hash).
    pub fn key(&self) -> u64 {
        self.hash
    }

    /// Collision-resistant position identity for memoisation.
    ///
    /// [`Board::key`] is a single 64-bit Zobrist value. Pairing it with
    /// an independent second hash covering both board squares and hands
    /// gives roughly 128 bits even for positions that differ only in
    /// hand counts, which matters for caches that feed verifiers.
    pub fn position_key(&self) -> (u64, u64) {
        let mut h2 = self.board_hash2;
        for color in [Color::Black, Color::White] {
            for hk in HandKind::ALL {
                h2 ^= hand_key2(color, hk, self.hand(color)[hk as usize]);
            }
        }
        (self.hash, h2)
    }
}

#[cfg(test)]
mod position_key_tests {
    use super::*;

    #[test]
    fn position_key_second_lane_distinguishes_hand_differences() {
        let b1 = Board::from_sfen("4k4/9/4G4/9/9/9/9/9/4K4 b P 1").unwrap();
        let b2 = Board::from_sfen("4k4/9/4G4/9/9/9/9/9/4K4 b 2P 1").unwrap();
        assert_eq!(b1.board_hash2, b2.board_hash2);
        assert_ne!(b1.position_key().1, b2.position_key().1);
    }
}
