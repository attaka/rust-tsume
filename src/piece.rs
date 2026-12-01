#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Color {
    Black,
    White,
}
impl Color {
    pub fn opp(self) -> Color {
        match self {
            Color::Black => Color::White,
            Color::White => Color::Black,
        }
    }
    /// rank direction of "forward": Black moves toward rank 0.
    pub fn forward(self) -> i32 {
        match self {
            Color::Black => -1,
            Color::White => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PieceKind {
    Pawn,
    Lance,
    Knight,
    Silver,
    Gold,
    Bishop,
    Rook,
    King,
    Tokin,
    PromotedLance,
    PromotedKnight,
    PromotedSilver,
    Horse,
    Dragon,
}

impl PieceKind {
    pub fn from_sfen_char(c: char) -> Option<PieceKind> {
        Some(match c.to_ascii_uppercase() {
            'P' => PieceKind::Pawn,
            'L' => PieceKind::Lance,
            'N' => PieceKind::Knight,
            'S' => PieceKind::Silver,
            'G' => PieceKind::Gold,
            'B' => PieceKind::Bishop,
            'R' => PieceKind::Rook,
            'K' => PieceKind::King,
            _ => return None,
        })
    }
    pub fn sfen_char(self) -> char {
        match self {
            PieceKind::Pawn | PieceKind::Tokin => 'P',
            PieceKind::Lance | PieceKind::PromotedLance => 'L',
            PieceKind::Knight | PieceKind::PromotedKnight => 'N',
            PieceKind::Silver | PieceKind::PromotedSilver => 'S',
            PieceKind::Gold => 'G',
            PieceKind::Bishop | PieceKind::Horse => 'B',
            PieceKind::Rook | PieceKind::Dragon => 'R',
            PieceKind::King => 'K',
        }
    }
    pub fn is_promoted(self) -> bool {
        matches!(
            self,
            PieceKind::Tokin
                | PieceKind::PromotedLance
                | PieceKind::PromotedKnight
                | PieceKind::PromotedSilver
                | PieceKind::Horse
                | PieceKind::Dragon
        )
    }
    pub fn promoted(self) -> Option<PieceKind> {
        Some(match self {
            PieceKind::Pawn => PieceKind::Tokin,
            PieceKind::Lance => PieceKind::PromotedLance,
            PieceKind::Knight => PieceKind::PromotedKnight,
            PieceKind::Silver => PieceKind::PromotedSilver,
            PieceKind::Bishop => PieceKind::Horse,
            PieceKind::Rook => PieceKind::Dragon,
            _ => return None,
        })
    }
    /// Kind obtained when this piece is captured (demoted, as hand piece).
    pub fn as_hand_kind(self) -> Option<HandKind> {
        Some(match self {
            PieceKind::Pawn | PieceKind::Tokin => HandKind::Pawn,
            PieceKind::Lance | PieceKind::PromotedLance => HandKind::Lance,
            PieceKind::Knight | PieceKind::PromotedKnight => HandKind::Knight,
            PieceKind::Silver | PieceKind::PromotedSilver => HandKind::Silver,
            PieceKind::Gold => HandKind::Gold,
            PieceKind::Bishop | PieceKind::Horse => HandKind::Bishop,
            PieceKind::Rook | PieceKind::Dragon => HandKind::Rook,
            PieceKind::King => return None,
        })
    }
    pub fn index(self) -> usize {
        match self {
            PieceKind::Pawn => 0,
            PieceKind::Lance => 1,
            PieceKind::Knight => 2,
            PieceKind::Silver => 3,
            PieceKind::Gold => 4,
            PieceKind::Bishop => 5,
            PieceKind::Rook => 6,
            PieceKind::King => 7,
            PieceKind::Tokin => 8,
            PieceKind::PromotedLance => 9,
            PieceKind::PromotedKnight => 10,
            PieceKind::PromotedSilver => 11,
            PieceKind::Horse => 12,
            PieceKind::Dragon => 13,
        }
    }
    pub fn is_gold_like(self) -> bool {
        matches!(
            self,
            PieceKind::Gold
                | PieceKind::Tokin
                | PieceKind::PromotedLance
                | PieceKind::PromotedKnight
                | PieceKind::PromotedSilver
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum HandKind {
    Pawn = 0,
    Lance = 1,
    Knight = 2,
    Silver = 3,
    Gold = 4,
    Bishop = 5,
    Rook = 6,
}
impl HandKind {
    pub const ALL: [HandKind; 7] = [
        HandKind::Pawn,
        HandKind::Lance,
        HandKind::Knight,
        HandKind::Silver,
        HandKind::Gold,
        HandKind::Bishop,
        HandKind::Rook,
    ];
    pub fn to_piece_kind(self) -> PieceKind {
        match self {
            HandKind::Pawn => PieceKind::Pawn,
            HandKind::Lance => PieceKind::Lance,
            HandKind::Knight => PieceKind::Knight,
            HandKind::Silver => PieceKind::Silver,
            HandKind::Gold => PieceKind::Gold,
            HandKind::Bishop => PieceKind::Bishop,
            HandKind::Rook => PieceKind::Rook,
        }
    }
    pub fn from_piece_char(c: char) -> Option<HandKind> {
        Some(match c.to_ascii_uppercase() {
            'P' => HandKind::Pawn,
            'L' => HandKind::Lance,
            'N' => HandKind::Knight,
            'S' => HandKind::Silver,
            'G' => HandKind::Gold,
            'B' => HandKind::Bishop,
            'R' => HandKind::Rook,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Piece {
    pub kind: PieceKind,
    pub color: Color,
}
