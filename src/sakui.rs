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
//!
//! All sub-queries are three-valued ([`Verdict`]): a node budget
//! running out yields `Unknown`, never a verdict. An alternative
//! whose status is unknown makes its [`AltCheck`] not-ok, so
//! `holds` is true only when every check was actually proven.
//! (Until 2026-12-01 this module returned plain `bool` and counted
//! budget exhaustion as "does not mate", which could report a work
//! with an unexamined mating alternative as complete. Review P0-1.)

use crate::board::{Board, Move};
use crate::movegen::{
    checking_moves_into, evasion_moves_into, in_check, is_mated, legal_moves_into, MoveList,
};
use crate::mudaai::{is_mate_modulo_checked, verify_line_modulo};
use std::collections::HashMap;

/// Three-valued outcome of a bounded mate query: the proposition
/// holds, it provably does not hold, or the search budget ran out
/// before either could be established.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    Yes,
    No,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AltCheck {
    /// 1-based ply number of the line move being tested.
    pub ply: usize,
    /// How many alternative moves exist at that node.
    pub alternatives: usize,
    /// For a defender ply: alternatives proven to still mate in time
    /// (want: all). For an attacker ply: alternatives proven to also
    /// mate in time (want: 0).
    pub mating_alternatives: usize,
    /// Alternatives whose status could not be proven either way
    /// (node budget exhausted). Any unknown makes `ok` false.
    pub unknown_alternatives: usize,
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
    /// Only proven verdicts (`Yes` / `No`) are memoised; an `Unknown`
    /// is never stored, so a budget-starved subtree cannot poison a
    /// later query that has budget left.
    memo: HashMap<(u64, usize), Verdict>,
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
/// counting the end modulo mudaai? `Yes` = proven mate, `No` =
/// proven no mate within `plies`, `Unknown` = budget exhausted.
fn attacker_mates(board: &mut Board, plies: usize, ctx: &mut Ctx) -> Verdict {
    if plies == 0 {
        return Verdict::No;
    }
    ctx.nodes += 1;
    if ctx.nodes > ctx.budget {
        return Verdict::Unknown;
    }
    let key = (board.key(), plies);
    if let Some(&v) = ctx.memo.get(&key) {
        return v;
    }
    let mut saw_unknown = false;
    let mut moves = MoveList::new();
    checking_moves_into(board, &mut moves);
    for &mv in moves.as_slice() {
        let undo = board.make_move(mv);
        let verdict = defender_fails(board, plies - 1, ctx);
        board.unmake_move(mv, undo);
        match verdict {
            Verdict::Yes => {
                ctx.memo.insert(key, Verdict::Yes);
                return Verdict::Yes;
            }
            Verdict::No => {}
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        return Verdict::Unknown;
    }
    ctx.memo.insert(key, Verdict::No);
    Verdict::No
}

/// Defender to move (in check): does every defence end in mate within
/// `plies` further plies (modulo mudaai at the end)? Same three-valued
/// contract as [`attacker_mates`].
fn defender_fails(board: &mut Board, plies: usize, ctx: &mut Ctx) -> Verdict {
    if is_mated(board) {
        return Verdict::Yes;
    }
    match is_mate_modulo_checked(board) {
        Some(true) => return Verdict::Yes,
        Some(false) => {}
        // The modulo check itself ran out of budget: the position
        // may still be mate modulo mudaai (which the ply-counting
        // search below cannot be trusted to refute), so stay honest.
        None => return Verdict::Unknown,
    }
    if plies == 0 {
        return Verdict::No;
    }
    ctx.nodes += 1;
    if ctx.nodes > ctx.budget {
        return Verdict::Unknown;
    }
    let mut saw_unknown = false;
    let mut moves = MoveList::new();
    if in_check(board, board.turn) {
        let mut inter = MoveList::new();
        evasion_moves_into(board, &mut moves, &mut inter);
        for &mv in inter.as_slice() {
            moves.push(mv);
        }
    } else {
        legal_moves_into(board, &mut moves);
    }
    for &d in moves.as_slice() {
        let undo = board.make_move(d);
        let verdict = attacker_mates(board, plies - 1, ctx);
        board.unmake_move(d, undo);
        match verdict {
            Verdict::Yes => {}
            Verdict::No => return Verdict::No,
            Verdict::Unknown => saw_unknown = true,
        }
    }
    if saw_unknown {
        Verdict::Unknown
    } else {
        Verdict::Yes
    }
}

pub fn verify_sakui(board: &Board, line: &[Move]) -> SakuiReport {
    verify_sakui_with_budget(board, line, 2_000_000)
}

/// [`verify_sakui`] with an explicit per-alternative node budget
/// (exposed so tests can exercise the `Unknown` path without a
/// position that needs millions of nodes).
pub fn verify_sakui_with_budget(board: &Board, line: &[Move], budget: u64) -> SakuiReport {
    let line_valid = verify_line_modulo(board, line);
    if !line_valid {
        // The line itself is not a legal mating line (or does not
        // mate): there is nothing further to check. Building the
        // position list anyway would `apply` illegal moves and
        // panic on input such as a move from an empty square
        // (review round 2, P1-2).
        return SakuiReport {
            line_valid: false,
            defences: Vec::new(),
            attackers: Vec::new(),
            holds: false,
        };
    }
    let mut pos = board.clone();
    let mut defences = Vec::new();
    let mut attackers = Vec::new();
    let mut moves = MoveList::new();
    let mut inter = MoveList::new();
    for (i, &line_mv) in line.iter().enumerate() {
        let remaining_after = line.len() - i - 1;
        moves.clear();
        if i % 2 == 1 {
            if in_check(&pos, pos.turn) {
                inter.clear();
                evasion_moves_into(&pos, &mut moves, &mut inter);
                for &mv in inter.as_slice() {
                    moves.push(mv);
                }
            } else {
                legal_moves_into(&pos, &mut moves);
            }
            let total = moves.as_slice().iter().filter(|&&m| m != line_mv).count();
            let mut mating = 0;
            let mut unknown = 0;
            for j in 0..moves.len() {
                let alt = moves.as_slice()[j];
                if alt == line_mv {
                    continue;
                }
                let undo = pos.make_move(alt);
                let mut ctx = Ctx::new(budget);
                let verdict = attacker_mates(&mut pos, remaining_after, &mut ctx);
                pos.unmake_move(alt, undo);
                match verdict {
                    Verdict::Yes => mating += 1,
                    Verdict::No => {}
                    Verdict::Unknown => unknown += 1,
                }
            }
            defences.push(AltCheck {
                ply: i + 1,
                alternatives: total,
                mating_alternatives: mating,
                unknown_alternatives: unknown,
                ok: unknown == 0 && mating == total,
            });
        } else {
            checking_moves_into(&pos, &mut moves);
            let total = moves.as_slice().iter().filter(|&&m| m != line_mv).count();
            let mut mating = 0;
            let mut unknown = 0;
            for j in 0..moves.len() {
                let alt = moves.as_slice()[j];
                if alt == line_mv {
                    continue;
                }
                let undo = pos.make_move(alt);
                let mut ctx = Ctx::new(budget);
                let verdict = defender_fails(&mut pos, remaining_after, &mut ctx);
                pos.unmake_move(alt, undo);
                match verdict {
                    Verdict::Yes => mating += 1,
                    Verdict::No => {}
                    Verdict::Unknown => unknown += 1,
                }
            }
            attackers.push(AltCheck {
                ply: i + 1,
                alternatives: total,
                mating_alternatives: mating,
                unknown_alternatives: unknown,
                ok: unknown == 0 && mating == 0,
            });
        }
        pos.make_move(line_mv);
    }
    let holds = line_valid && defences.iter().all(|d| d.ok) && attackers.iter().all(|a| a.ok);
    SakuiReport {
        line_valid,
        defences,
        attackers,
        holds,
    }
}
