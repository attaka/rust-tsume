use crate::piece::{Color, HandKind, Piece, PieceKind};

pub type Square = u8; // 0..=80, sq = rank*9+file, file 0=9筋, rank 0=1段

#[inline(always)]
pub fn file_of(sq: Square) -> i32 {
    (sq % 9) as i32
}
#[inline(always)]
pub fn rank_of(sq: Square) -> i32 {
    (sq / 9) as i32
}
#[inline(always)]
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
        if b.len() >= 4 && b[1] == b'*' {
            let kind = PieceKind::from_sfen_char(b[0] as char)?;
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
const fn build_hand_table() -> [[[u64; 20]; 7]; 2] {
    let mut table = [[[0u64; 20]; 7]; 2];
    let mut seed = 0x0FEDCBA987654321u64;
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
pub static Z_HAND: [[[u64; 20]; 7]; 2] = build_hand_table();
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
    kind_bb: [u128; 14],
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
    #[inline]
    pub fn kind_bb(&self, kind: PieceKind) -> u128 {
        self.kind_bb[kind.index()]
    }
    #[inline]
    pub fn piece_bb(&self, color: Color, kind: PieceKind) -> u128 {
        self.kind_bb[kind.index()] & self.occ[(color == Color::White) as usize]
    }
    #[inline]
    pub fn gold_like_bb(&self, color: Color) -> u128 {
        (self.kind_bb[PieceKind::Gold.index()]
            | self.kind_bb[PieceKind::Tokin.index()]
            | self.kind_bb[PieceKind::PromotedLance.index()]
            | self.kind_bb[PieceKind::PromotedKnight.index()]
            | self.kind_bb[PieceKind::PromotedSilver.index()])
            & self.occ[(color == Color::White) as usize]
    }

    pub fn from_sfen(sfen: &str) -> Result<Board, String> {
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
            kind_bb: [0; 14],
        };
        let rows: Vec<&str> = parts[0].split('/').collect();
        if rows.len() != 9 {
            return Err(format!("SFEN board needs 9 rows: {}", parts[0]));
        }
        for (rank, row) in rows.iter().enumerate() {
            let mut file: i32 = 0;
            let mut chars = row.chars().peekable();
            let mut promote_next = false;
            while let Some(c) = chars.next() {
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
                let bit = 1u128 << sq;
                board.occ[(color == Color::White) as usize] |= bit;
                board.kind_bb[kind.index()] |= bit;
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

    /// Compute only post-move `board_hash` (Zobrist 1) for fast TT prefetching.
    #[inline(always)]
    pub fn peek_board_hash(&self, mv: Move) -> u64 {
        let mut bh1 = self.board_hash ^ Z_TURN;
        match mv.from {
            None => {
                let piece = Piece {
                    kind: mv.drop_kind.unwrap(),
                    color: self.turn,
                };
                bh1 ^ piece_key(piece, mv.to)
            }
            Some(from) => {
                let mut piece = self.squares[from as usize].unwrap();
                bh1 ^= piece_key(piece, from);
                if let Some(cap) = self.squares[mv.to as usize] {
                    bh1 ^= piece_key(cap, mv.to);
                }
                if mv.promote {
                    piece.kind = piece.kind.promoted().unwrap();
                }
                bh1 ^ piece_key(piece, mv.to)
            }
        }
    }

    /// Compute post-move `(hash, board_hash, board_hash2, captured)` without mutating `self`.
    #[inline(always)]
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
                h ^= hand_key(mover, hk, before) ^ hand_key(mover, hk, before - 1);
                let piece = Piece { kind, color: mover };
                let pk1 = piece_key(piece, mv.to);
                let pk2 = piece_key2(piece, mv.to);
                h ^= pk1;
                bh1 ^= pk1;
                bh2 ^= pk2;
            }
            Some(from) => {
                let mut piece = self.squares[from as usize].unwrap();
                let pk_from1 = piece_key(piece, from);
                let pk_from2 = piece_key2(piece, from);
                h ^= pk_from1;
                bh1 ^= pk_from1;
                bh2 ^= pk_from2;
                captured = self.squares[mv.to as usize];
                if let Some(cap) = captured {
                    let pk_cap1 = piece_key(cap, mv.to);
                    let pk_cap2 = piece_key2(cap, mv.to);
                    h ^= pk_cap1;
                    bh1 ^= pk_cap1;
                    bh2 ^= pk_cap2;
                    if let Some(hk) = cap.kind.as_hand_kind() {
                        let before = self.hand(mover)[hk as usize];
                        h ^= hand_key(mover, hk, before) ^ hand_key(mover, hk, before + 1);
                    }
                }
                if mv.promote {
                    piece.kind = piece.kind.promoted().unwrap();
                }
                let pk_to1 = piece_key(piece, mv.to);
                let pk_to2 = piece_key2(piece, mv.to);
                h ^= pk_to1;
                bh1 ^= pk_to1;
                bh2 ^= pk_to2;
            }
        }
        h ^= Z_TURN;
        bh1 ^= Z_TURN;
        bh2 ^= Z_TURN2;
        (h, bh1, bh2, captured)
    }

    /// Apply a (pseudo-legal or legal) move in place, returning a [`MoveUndo`]
    /// token for zero-allocation rollback via [`Board::unmake_move`].
    #[inline(always)]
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
                let to_bit = 1u128 << mv.to;
                self.occ[m_idx] |= to_bit;
                self.kind_bb[kind.index()] |= to_bit;
                let pk1 = piece_key(piece, mv.to);
                let pk2 = piece_key2(piece, mv.to);
                h ^= pk1;
                bh1 ^= pk1;
                bh2 ^= pk2;
                if piece.kind == PieceKind::King {
                    self.king_sq_cache[m_idx] = Some(mv.to);
                }
            }
            Some(from) => {
                let mut piece = self.squares[from as usize].take().unwrap();
                let from_bit = 1u128 << from;
                self.occ[(piece.color == Color::White) as usize] &= !from_bit;
                self.kind_bb[piece.kind.index()] &= !from_bit;
                let pk_from1 = piece_key(piece, from);
                let pk_from2 = piece_key2(piece, from);
                h ^= pk_from1;
                bh1 ^= pk_from1;
                bh2 ^= pk_from2;
                captured = self.squares[mv.to as usize];
                let to_bit = 1u128 << mv.to;
                if let Some(cap) = captured {
                    self.occ[(cap.color == Color::White) as usize] &= !to_bit;
                    self.kind_bb[cap.kind.index()] &= !to_bit;
                    let pk_cap1 = piece_key(cap, mv.to);
                    let pk_cap2 = piece_key2(cap, mv.to);
                    h ^= pk_cap1;
                    bh1 ^= pk_cap1;
                    bh2 ^= pk_cap2;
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
                self.occ[(piece.color == Color::White) as usize] |= to_bit;
                self.kind_bb[piece.kind.index()] |= to_bit;
                let pk_to1 = piece_key(piece, mv.to);
                let pk_to2 = piece_key2(piece, mv.to);
                h ^= pk_to1;
                bh1 ^= pk_to1;
                bh2 ^= pk_to2;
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

    /// Roll back a move made by [`Board::make_move`], restoring exact prior state.
    #[inline(always)]
    pub fn unmake_move(&mut self, mv: Move, undo: MoveUndo) {
        self.turn = self.turn.opp();
        let mover = self.turn;
        let m_idx = (mover == Color::White) as usize;
        match mv.from {
            None => {
                self.squares[mv.to as usize] = None;
                let to_bit = 1u128 << mv.to;
                self.occ[m_idx] &= !to_bit;
                let kind = mv.drop_kind.unwrap();
                self.kind_bb[kind.index()] &= !to_bit;
                let hk = kind.as_hand_kind().unwrap();
                self.hand_mut(mover)[hk as usize] += 1;
            }
            Some(from) => {
                let mut piece = self.squares[mv.to as usize].take().unwrap();
                let to_bit = 1u128 << mv.to;
                self.occ[(piece.color == Color::White) as usize] &= !to_bit;
                self.kind_bb[piece.kind.index()] &= !to_bit;
                if mv.promote {
                    piece.kind = piece
                        .kind
                        .as_hand_kind()
                        .map_or(piece.kind, HandKind::to_piece_kind);
                }
                if let Some(cap) = undo.captured {
                    self.squares[mv.to as usize] = Some(cap);
                    self.occ[(cap.color == Color::White) as usize] |= to_bit;
                    self.kind_bb[cap.kind.index()] |= to_bit;
                    if let Some(hk) = cap.kind.as_hand_kind() {
                        self.hand_mut(mover)[hk as usize] -= 1;
                    }
                }
                self.squares[from as usize] = Some(piece);
                let from_bit = 1u128 << from;
                self.occ[(piece.color == Color::White) as usize] |= from_bit;
                self.kind_bb[piece.kind.index()] |= from_bit;
            }
        }
        self.hash = undo.prev_hash;
        self.board_hash = undo.prev_board_hash;
        self.board_hash2 = undo.prev_board_hash2;
        self.king_sq_cache = undo.prev_king_sq;
    }

    /// Apply a (pseudo-legal or legal) move, returning the new board.
    /// The Zobrist hashes and cached king squares are updated incrementally.
    pub fn apply(&self, mv: Move) -> Board {
        let mut b = self.clone();
        b.make_move(mv);
        b
    }

    /// Position key for repetition detection / memoisation (Zobrist hash).
    pub fn key(&self) -> u64 {
        self.hash
    }
}
