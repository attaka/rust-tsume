//! Composed-line (作意) verification: does the solver's notion of mate
//! agree with the composer's line?
//!
//! Three checks, all counting length the way compositions do (a defence
//! that is only a futile interposition does not extend the count --
//! mate modulo mudaai):
//! 1. The line itself is valid and ends in mate (modulo mudaai).
//! 2. Defence completeness: at every defender node on the line, every
//!    other legal defence also leads to mate within the remaining
//!    length. (The composer's chosen defence need not be unique, but
//!    no defence may escape.)
//! 3. Attacker uniqueness: at every attacker node on the line, no other
//!    checking move mates within the remaining length (no 余詰).
//!
//! Together these say the composed line is a genuine forced mate of
//! exactly its stated length, which is what "solving as composed"
//! (作意通りに解ける) means in checkable form.

use crate::board::{Board, Move};
use crate::movegen::{checking_moves, is_mated, legal_moves};
use crate::mudaai::{is_mate_modulo, verify_line_modulo};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct AltCheck {
    /// 1-based ply number of the line move being tested.
    pub ply: usize,
    /// How many alternative moves exist at that node.
    pub alternatives: usize,
    /// For a defender ply: alternatives that still mate in time (want:
    /// all). For an attacker ply: alternatives that also mate in time
    /// (want: 0).
    pub mating_alternatives: usize,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SakuiReport {
    pub line_valid: bool,
    pub defences: Vec<AltCheck>,
    pub attackers: Vec<AltCheck>,
    pub holds: bool,
}

struct Ctx {
    nodes: u64,
    budget: u64,
    memo: HashMap<(u64, usize), bool>,
}

impl Ctx {
    fn new(budget: u64) -> Ctx {
        Ctx {
            nodes: 0,
            budget,
            memo: HashMap::new(),
        }
    }
}

/// Attacker to move: is there a forced mate within `plies` plies,
/// counting the end modulo mudaai?
fn attacker_mates(board: &Board, plies: usize, ctx: &mut Ctx) -> bool {
    if plies == 0 {
        return false;
    }
    ctx.nodes += 1;
    if ctx.nodes > ctx.budget {
        return false; // unproven counts as no
    }
    let key = (board.key(), plies);
    if let Some(&v) = ctx.memo.get(&key) {
        return v;
    }
    let mut result = false;
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        if defender_fails(&child, plies - 1, ctx) {
            result = true;
            break;
        }
    }
    ctx.memo.insert(key, result);
    result
}

/// Defender to move (in check): does every defence end in mate within
/// `plies` further plies (modulo mudaai at the end)?
fn defender_fails(board: &Board, plies: usize, ctx: &mut Ctx) -> bool {
    if is_mated(board) {
        return true;
    }
    if is_mate_modulo(board) {
        return true;
    }
    if plies == 0 {
        return false;
    }
    ctx.nodes += 1;
    if ctx.nodes > ctx.budget {
        return false;
    }
    for d in legal_moves(board) {
        let child = board.apply(d);
        if !attacker_mates(&child, plies - 1, ctx) {
            return false;
        }
    }
    true
}

pub fn verify_sakui(board: &Board, line: &[Move]) -> SakuiReport {
    let line_valid = verify_line_modulo(board, line);
    let mut positions: Vec<Board> = vec![board.clone()];
    for mv in line {
        let next = positions.last().unwrap().apply(*mv);
        positions.push(next);
    }
    let mut defences = Vec::new();
    let mut attackers = Vec::new();
    for i in 0..line.len() {
        let pos = &positions[i];
        let remaining_after = line.len() - i - 1;
        if i % 2 == 1 {
            let alts: Vec<Move> = legal_moves(pos)
                .into_iter()
                .filter(|m| *m != line[i])
                .collect();
            let total = alts.len();
            let mut mating = 0;
            for alt in &alts {
                let child = pos.apply(*alt);
                let mut ctx = Ctx::new(2_000_000);
                if attacker_mates(&child, remaining_after, &mut ctx) {
                    mating += 1;
                }
            }
            defences.push(AltCheck {
                ply: i + 1,
                alternatives: total,
                mating_alternatives: mating,
                ok: mating == total,
            });
        } else {
            let alts: Vec<Move> = checking_moves(pos)
                .into_iter()
                .filter(|m| *m != line[i])
                .collect();
            let total = alts.len();
            let mut mating = 0;
            for alt in &alts {
                let child = pos.apply(*alt);
                let mut ctx = Ctx::new(2_000_000);
                if defender_fails(&child, remaining_after, &mut ctx) {
                    mating += 1;
                }
            }
            attackers.push(AltCheck {
                ply: i + 1,
                alternatives: total,
                mating_alternatives: mating,
                ok: mating == 0,
            });
        }
    }
    let holds = line_valid
        && defences.iter().all(|d| d.ok)
        && attackers.iter().all(|a| a.ok);
    SakuiReport {
        line_valid,
        defences,
        attackers,
        holds,
    }
}
