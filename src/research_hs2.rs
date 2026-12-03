//! Write-only experiment for board-level unresolved estimates.
//!
//! Entries never flow back to search. Exact board comparison is retained even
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
    _pn: u32,
    _dn: u32,
}

pub(crate) struct ShadowCache {
    slots: Vec<Option<Hint>>,
    enabled: bool,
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
            writes: 0,
            updates: 0,
            replacements: 0,
        }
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
            _pn: pn,
            _dn: dn,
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
        cache.record(&board, Color::Black, true, 7, 2, 3);
        cache.record(&different_hands, Color::Black, true, 7, 4, 5);
        assert_eq!((cache.writes, cache.updates, cache.replacements), (2, 1, 0));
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
                "hs2_shadow writes={} updates={} replacements={} capacity={}",
                self.writes,
                self.updates,
                self.replacements,
                self.slots.len()
            );
        }
    }
}
