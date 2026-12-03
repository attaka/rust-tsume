//! Board-level unresolved estimates for experimental move ordering.
//!
//! Entries can break ties between unresolved children. Exact comparison is retained even
//! when board hashes collide. The cache is reset with the enclosing TT.
use crate::board::Board;
use crate::piece::{Color, Piece};

#[derive(Clone, PartialEq, Eq)]
struct BoardKey {
    squares: [Option<Piece>; 81],
    turn: Color,
    attacker: Color,
    is_or: bool,
    remaining: u16,
}

struct Hint {
    key: BoardKey,
    pn: u32,
    dn: u32,
    hands: ([u8; 7], [u8; 7]),
}

pub(crate) struct ShadowCache {
    slots: Vec<Option<Hint>>,
    enabled: bool,
    rank: bool,
    rank_changes: u64,
    cross_hand_hits: u64,
    hint_hits: u64,
    same_hand_only: bool,
    writes: u64,
    updates: u64,
    replacements: u64,
}

impl ShadowCache {
    pub(crate) fn new(capacity: usize, enabled: bool) -> Self {
        assert!(capacity.is_power_of_two());
        Self {
            slots: std::iter::repeat_with(|| None).take(capacity).collect(),
            enabled,
            rank: enabled && std::env::var_os("RT_HS2_RANK").is_some(),
            rank_changes: 0,
            cross_hand_hits: 0,
            hint_hits: 0,
            same_hand_only: std::env::var_os("RT_HS2_SAME_HAND").is_some(),
            writes: 0,
            updates: 0,
            replacements: 0,
        }
    }

    pub(crate) fn rank_enabled(&self) -> bool {
        self.rank
    }

    pub(crate) fn note_rank_change(&mut self) {
        self.rank_changes += 1;
    }

    pub(crate) fn lookup(
        &mut self,
        board: &Board,
        attacker: Color,
        is_or: bool,
        remaining: u16,
    ) -> Option<(u32, u32)> {
        if !self.enabled {
            return None;
        }
        let index = (board.board_hash as usize) & (self.slots.len() - 1);
        let entry = self.slots[index].as_ref()?;
        let key = BoardKey {
            squares: board.squares,
            turn: board.turn,
            attacker,
            is_or,
            remaining,
        };
        if entry.key != key {
            return None;
        }
        let cross_hand = entry.hands != (board.hand_black, board.hand_white);
        self.hint_hits += 1;
        self.cross_hand_hits += u64::from(cross_hand);
        if cross_hand && self.same_hand_only {
            return None;
        }
        Some((entry.pn, entry.dn))
    }

    pub(crate) fn record(
        &mut self,
        board: &Board,
        attacker: Color,
        is_or: bool,
        remaining: u16,
        pn: u32,
        dn: u32,
    ) {
        // Zero and infinity are reserved for definite outcomes. A shadow
        // record is strictly an unresolved heuristic, never a certificate.
        if !self.enabled || pn == 0 || dn == 0 || pn >= crate::dfpn::INF || dn >= crate::dfpn::INF {
            return;
        }
        let key = BoardKey {
            squares: board.squares,
            turn: board.turn,
            attacker,
            is_or,
            remaining,
        };
        let index = (board.board_hash as usize) & (self.slots.len() - 1);
        let slot = &mut self.slots[index];
        if let Some(old) = slot {
            if old.key == key {
                self.updates += 1;
            } else {
                self.replacements += 1;
            }
        }
        *slot = Some(Hint {
            key,
            pn,
            dn,
            hands: (board.hand_black, board.hand_white),
        });
        self.writes += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_board_and_context_determine_updates() {
        let board = Board::from_sfen("4k4/9/9/9/9/9/9/9/K8 b G 1").unwrap();
        let different_hands = Board::from_sfen("4k4/9/9/9/9/9/9/9/K8 b S 1").unwrap();
        let mut cache = ShadowCache::new(1, true);
        cache.same_hand_only = false;
        cache.record(&board, Color::Black, true, 7, 2, 3);
        cache.record(&different_hands, Color::Black, true, 7, 4, 5);
        assert_eq!((cache.writes, cache.updates, cache.replacements), (2, 1, 0));
        assert_eq!(cache.lookup(&board, Color::Black, true, 7), Some((4, 5)));
        assert_eq!(cache.cross_hand_hits, 1);
        cache.same_hand_only = true;
        assert_eq!(cache.lookup(&board, Color::Black, true, 7), None);
        assert_eq!(
            cache.lookup(&different_hands, Color::Black, true, 7),
            Some((4, 5))
        );
        assert_eq!(cache.cross_hand_hits, 2);
        assert_eq!(cache.lookup(&board, Color::Black, true, 8), None);
        assert_eq!(cache.lookup(&board, Color::White, true, 7), None);
        assert_eq!(cache.lookup(&board, Color::Black, false, 7), None);
        let other_board = Board::from_sfen("3k5/9/9/9/9/9/9/9/K8 b G 1").unwrap();
        assert_eq!(cache.lookup(&other_board, Color::Black, true, 7), None);

        cache.record(&board, Color::Black, true, 9, 2, 3);
        cache.record(&board, Color::White, true, 9, 2, 3);
        cache.record(&board, Color::White, false, 9, 2, 3);
        assert_eq!(cache.replacements, 3);
        let other = Board::from_sfen("3k5/9/9/9/9/9/9/9/K8 b G 1").unwrap();
        cache.record(&other, Color::White, false, 9, 2, 3);
        assert_eq!(cache.replacements, 4);
    }

    #[test]
    fn definite_values_never_enter_shadow_cache() {
        let board = Board::from_sfen("4k4/9/9/9/9/9/9/9/K8 b G 1").unwrap();
        let mut cache = ShadowCache::new(1, true);
        for (pn, dn) in [(0, 1), (1, 0), (crate::dfpn::INF, 1), (1, crate::dfpn::INF)] {
            cache.record(&board, Color::Black, true, 7, pn, dn);
        }
        assert_eq!(cache.writes, 0);
        assert!(cache.slots[0].is_none());
    }
}

impl Drop for ShadowCache {
    fn drop(&mut self) {
        if self.enabled && std::env::var_os("RT_HS2_SHADOW_STATS").is_some() {
            eprintln!(
                "hs2_shadow writes={} updates={} replacements={} capacity={} rank_changes={} hint_hits={} cross_hand_hits={}",
                self.writes,
                self.updates,
                self.replacements,
                self.slots.len(),
                self.rank_changes,
                self.hint_hits,
                self.cross_hand_hits
            );
        }
    }
}
