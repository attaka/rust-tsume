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
