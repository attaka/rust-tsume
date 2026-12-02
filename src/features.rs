//! Structural features of a composed line (MISSION goal 8, first slice).
//!
//! These are factual counts (drops, promotions, captures, sacrifices,
//! branching), not an artistic judgement. Interpretation is left to the
//! caller and must not be presented as a proof.

use crate::board::{Board, Move};
use crate::sakui::{analyze_line, Verdict};

/// Structural themes derived from [`LineFeatures`]. This is an
/// interpretation of measured facts, not a proof or an artistic judgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    /// The line uses drops (打).
    Drop,
    /// The line contains a promotion (成).
    Promotion,
    /// An attacker piece is captured by the immediate defence (捨て駒).
    Sacrifice,
    /// An attacker alternative also mates (余詰 / 非限定).
    NonUnique,
    /// A defender alternative also mates (変化).
    Variation,
    /// The attacker keeps pieces at the mating leaf (駒余り).
    Surplus,
    /// At least 21 plies (長編).
    LongMate,
}

/// Factual shape of a composed line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineFeatures {
    pub plies: usize,
    pub attacker_moves: usize,
    pub drops: usize,
    pub promotions: usize,
    pub captures: usize,
    /// Attacker moves whose piece is captured by the immediate defence.
    pub sacrifices: usize,
    pub max_defender_alternatives: usize,
    /// Attacker alternatives that also mate (non-uniqueness).
    pub mating_alternatives: usize,
    /// Defender alternatives that also mate (variations).
    pub variations: usize,
    /// The attacker still holds pieces at the mating leaf.
    pub surplus: bool,
}

/// Extract structural features from `line`. The line is not re-verified here;
/// pair it with [`crate::sakui::verify_line_modulo`] when validity matters.
pub fn line_features(board: &Board, line: &[Move], alt_budget: u64) -> LineFeatures {
    let analysis = analyze_line(board, line, alt_budget);
    let mut cur = board.clone();
    let mut drops = 0;
    let mut promotions = 0;
    let mut captures = 0;
    let mut sacrifices = 0;
    let mut attacker_moves = 0;

    for (i, mv) in line.iter().enumerate() {
        let is_attacker = i.is_multiple_of(2);
        if is_attacker {
            attacker_moves += 1;
            if mv.from.is_none() {
                drops += 1;
            }
            if mv.promote {
                promotions += 1;
            }
            if cur.squares[mv.to as usize].is_some() {
                captures += 1;
            }
        }
        let next = cur.apply(*mv);
        // A sacrifice is an attacker move captured by the immediate defence.
        if is_attacker {
            if let Some(defence) = line.get(i + 1) {
                if defence.to == mv.to && defence.from.is_some() {
                    sacrifices += 1;
                }
            }
        }
        cur = next;
    }

    let max_defender_alternatives = analysis
        .plies
        .iter()
        .filter(|p| !p.attacker)
        .map(|p| p.alternatives.len())
        .max()
        .unwrap_or(0);
    let mating_alternatives = analysis
        .plies
        .iter()
        .filter(|p| p.attacker)
        .flat_map(|p| p.alternatives.iter())
        .filter(|a| a.verdict == Verdict::Yes)
        .count();
    let variations = analysis
        .plies
        .iter()
        .filter(|p| !p.attacker)
        .flat_map(|p| p.alternatives.iter())
        .filter(|a| a.verdict == Verdict::Yes)
        .count();
    let surplus = cur.hand(board.turn).iter().any(|&n| n > 0);

    LineFeatures {
        plies: line.len(),
        attacker_moves,
        drops,
        promotions,
        captures,
        sacrifices,
        max_defender_alternatives,
        mating_alternatives,
        variations,
        surplus,
    }
}

impl LineFeatures {
    /// Themes implied by the measured features. Interpretation only.
    pub fn themes(&self) -> Vec<Theme> {
        let mut out = Vec::new();
        if self.drops > 0 {
            out.push(Theme::Drop);
        }
        if self.promotions > 0 {
            out.push(Theme::Promotion);
        }
        if self.sacrifices > 0 {
            out.push(Theme::Sacrifice);
        }
        if self.mating_alternatives > 0 {
            out.push(Theme::NonUnique);
        }
        if self.variations > 0 {
            out.push(Theme::Variation);
        }
        if self.surplus {
            out.push(Theme::Surplus);
        }
        if self.plies >= 21 {
            out.push(Theme::LongMate);
        }
        out
    }
}
