//! Direct-mapped, per-solve advisory table. Never store a mathematical verdict.
use crate::board::Board;

const SLOTS: usize = 1 << 14;

struct Entry {
    board: Board,
    attacker: bool,
    depth: usize,
    pn: u32,
    dn: u32,
}

#[derive(Default)]
pub(super) struct ProbeCache {
    slots: Vec<Option<Entry>>,
    pub hits: u64,
    pub cuts: u64,
}

impl ProbeCache {
    pub fn lookup(&mut self, board: &Board, attacker: bool, depth: usize) -> Option<(u32, u32)> {
        let entry = self.slots.get(board.hash as usize % SLOTS)?.as_ref()?;
        if depth != entry.depth || attacker != entry.attacker || &entry.board != board {
            return None;
        }
        self.hits += 1;
        Some((entry.pn, entry.dn))
    }

    pub fn store(&mut self, board: &Board, attacker: bool, depth: usize, pn: u32, dn: u32) {
        if !(1..=super::EST_CLAMP).contains(&pn) || !(1..=super::EST_CLAMP).contains(&dn) {
            return;
        }
        self.slots.resize_with(SLOTS, || None);
        self.slots[board.hash as usize % SLOTS] = Some(Entry {
            board: board.clone(),
            attacker,
            depth,
            pn,
            dn,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Control, StopReason};
    use crate::dfpn::{estimate, frontier_witness::FrontierHints, INF};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn lookup_checks_exact_board_depth_role_and_excludes_verdicts() {
        let board = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let mut cache = ProbeCache::default();
        for (pn, dn) in [(0, INF), (INF, 0), (0, 1), (1, INF)] {
            cache.store(&board, true, 2, pn, dn);
            assert!(cache.lookup(&board, true, 2).is_none());
        }
        cache.store(&board, true, 2, 3, 5);
        let mut other = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b S 1").unwrap();
        other.hash = board.hash;
        assert!(cache.lookup(&other, true, 2).is_none());
        assert!(cache.lookup(&board, false, 2).is_none());
        assert!(cache.lookup(&board, true, 1).is_none());
        assert_eq!(cache.lookup(&board, true, 2), Some((3, 5)));
    }

    #[test]
    fn repetition_and_stop_precede_cache_lookup() {
        let board = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let mut hints = FrontierHints::default();
        hints.cache.store(&board, true, 2, 3, 5);
        let mut path = vec![board.hash];
        let r = estimate(
            &board,
            true,
            2,
            false,
            &mut Control::unlimited(),
            &mut path,
            &mut hints,
            10,
        );
        assert!(matches!(r, (INF, 0, None, true)));
        path.clear();
        let stop = AtomicBool::new(true);
        let mut ctl = Control::new(Some(&stop), None, None);
        let r = estimate(&board, true, 2, false, &mut ctl, &mut path, &mut hints, 10);
        assert_eq!(ctl.stop_reason(), Some(StopReason::Cancelled));
        assert!(matches!(r, (1, 1, None, false)));
        assert_eq!(hints.cache.hits, 0);
    }

    #[cfg(feature = "research-adaptive-probes")]
    #[test]
    fn local_allowance_limits_visits_and_never_decides_a_wide_cut() {
        let sfen = include_str!("../../bench/problems_core.tsv")
            .lines()
            .next()
            .unwrap()
            .split('\t')
            .nth(2)
            .unwrap();
        let board = Board::from_sfen(sfen).unwrap();
        for allowance in [1, 3, 8, 17, 100] {
            let mut ctl = Control::unlimited();
            let mut hints = FrontierHints::default();
            let r = estimate(
                &board,
                true,
                3,
                false,
                &mut ctl,
                &mut Vec::new(),
                &mut hints,
                allowance,
            );
            assert!(ctl.nodes_used() <= allowance);
            if allowance == 1 {
                assert_eq!(hints.cache.cuts, 1);
                assert!(r.0 > 0 && r.1 > 0 && r.2.is_none());
            }
        }
    }
}
