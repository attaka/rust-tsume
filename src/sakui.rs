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
use crate::movegen::{checking_moves, is_mated, legal_moves};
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
fn attacker_mates(board: &Board, plies: usize, ctx: &mut Ctx) -> Verdict {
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
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        match defender_fails(&child, plies - 1, ctx) {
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
fn defender_fails(board: &Board, plies: usize, ctx: &mut Ctx) -> Verdict {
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
    for d in legal_moves(board) {
        let child = board.apply(d);
        match attacker_mates(&child, plies - 1, ctx) {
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
/// Nominal (mudaai-filtered) plies remaining from ply `i`.
///
/// The alternative search must use the composed line's *nominal* length.
/// Using the raw input length lets a futile interposition add plies and
/// turns a longer non-unique line into a false tsumekawari (review P2).
fn nominal_remaining(positions: &[Board], line: &[Move], i: usize) -> usize {
    if i.is_multiple_of(2) {
        let (filtered, _) = crate::mudaai::filter_pv(&positions[i], &line[i..]);
        filtered.len().saturating_sub(1)
    } else if i + 1 < line.len() {
        let (filtered, _) = crate::mudaai::filter_pv(&positions[i + 1], &line[i + 1..]);
        filtered.len()
    } else {
        0
    }
}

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
    let mut positions: Vec<Board> = vec![board.clone()];
    for mv in line {
        let next = positions.last().unwrap().apply(*mv);
        positions.push(next);
    }
    let mut defences = Vec::new();
    let mut attackers = Vec::new();
    for i in 0..line.len() {
        let pos = &positions[i];
        let remaining_after = nominal_remaining(&positions, line, i);
        if i % 2 == 1 {
            let alts: Vec<Move> = legal_moves(pos)
                .into_iter()
                .filter(|m| *m != line[i])
                .collect();
            let total = alts.len();
            let mut mating = 0;
            let mut unknown = 0;
            for alt in &alts {
                let child = pos.apply(*alt);
                let mut ctx = Ctx::new(budget);
                match attacker_mates(&child, remaining_after, &mut ctx) {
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
            let alts: Vec<Move> = checking_moves(pos)
                .into_iter()
                .filter(|m| *m != line[i])
                .collect();
            let total = alts.len();
            let mut mating = 0;
            let mut unknown = 0;
            for alt in &alts {
                let child = pos.apply(*alt);
                let mut ctx = Ctx::new(budget);
                match defender_fails(&child, remaining_after, &mut ctx) {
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
    }
    let holds = line_valid && defences.iter().all(|d| d.ok) && attackers.iter().all(|a| a.ok);
    SakuiReport {
        line_valid,
        defences,
        attackers,
        holds,
    }
}

/// One root attacker move and the bounded verdict for the position after it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootCandidate {
    pub mv: Move,
    pub verdict: Verdict,
}

/// Root-level sakui derivation: every legal checking first move, with the
/// bounded verdict for its resulting position.
#[derive(Debug, Clone, PartialEq)]
pub struct RootDerivation {
    pub candidates: Vec<RootCandidate>,
    pub mates: Vec<Move>,
    pub unknown: Vec<Move>,
}

impl RootDerivation {
    /// True only when exactly one first move is proven to mate and no
    /// alternative is unknown. Ambiguity is reported, never guessed away.
    pub fn is_unique(&self) -> bool {
        self.mates.len() == 1 && self.unknown.is_empty()
    }
}

/// Enumerate every legal checking first move of `board` and decide whether
/// it forces mate within `max_plies`, using a fresh `budget` per candidate.
///
/// This is the first slice of MISSION goal 3: it can say "the first move is
/// uniquely determined" or list the alternatives (and any unknown ones)
/// without consulting the composer's solution.
pub fn enumerate_root_mating_moves(
    board: &Board,
    max_plies: usize,
    budget: u64,
) -> Vec<RootCandidate> {
    if max_plies == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for mv in checking_moves(board) {
        let child = board.apply(mv);
        let mut ctx = Ctx::new(budget);
        let verdict = defender_fails(&child, max_plies - 1, &mut ctx);
        out.push(RootCandidate { mv, verdict });
    }
    out
}

/// [`enumerate_root_mating_moves`] plus the proven-mate and unknown subsets.
pub fn derive_root_mating_moves(board: &Board, max_plies: usize, budget: u64) -> RootDerivation {
    let candidates = enumerate_root_mating_moves(board, max_plies, budget);
    let mates = candidates
        .iter()
        .filter(|c| c.verdict == Verdict::Yes)
        .map(|c| c.mv)
        .collect();
    let unknown = candidates
        .iter()
        .filter(|c| c.verdict == Verdict::Unknown)
        .map(|c| c.mv)
        .collect();
    RootDerivation {
        candidates,
        mates,
        unknown,
    }
}
/// One alternative move at a line position and its bounded verdict.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlternativeVerdict {
    pub mv: Move,
    pub verdict: Verdict,
    /// Further plies until mate when `verdict == Yes` (the alternative move
    /// itself is not counted). `None` for No/Unknown and for an unbounded Yes.
    pub mate_in: Option<usize>,
}

/// Per-ply explanation of a composed line: the chosen move and the bounded
/// verdict of every alternative (other checks for the attacker, other legal
/// defences for the defender).
#[derive(Debug, Clone, PartialEq)]
pub struct PlyAnalysis {
    pub ply: usize,
    pub attacker: bool,
    pub chosen: Move,
    /// Further plies until mate after the chosen move (not counting it).
    pub chosen_mate_in: Option<usize>,
    pub alternatives: Vec<AlternativeVerdict>,
}

/// Goal 3/4/5: explain why the alternatives fail (or that they do not).
#[derive(Debug, Clone, PartialEq)]
pub struct LineAnalysis {
    pub line_valid: bool,
    pub plies: Vec<PlyAnalysis>,
}

/// Analyze every ply of `line` with the nominal (mudaai-filtered) remaining
/// length. `Yes` alternatives are mate/escape alternatives, so a `Yes` at an
/// attacker ply is evidence of non-uniqueness (余詰); `No` is the reason the
/// alternative is rejected. Unknown stays unknown.
fn min_mate_after_attacker(board: &Board, max_plies: usize, budget: u64) -> Option<usize> {
    for k in 0..=max_plies {
        let mut ctx = Ctx::new(budget);
        if defender_fails(board, k, &mut ctx) == Verdict::Yes {
            return Some(k);
        }
    }
    None
}

fn min_mate_after_defender(board: &Board, max_plies: usize, budget: u64) -> Option<usize> {
    for k in 1..=max_plies {
        let mut ctx = Ctx::new(budget);
        if attacker_mates(board, k, &mut ctx) == Verdict::Yes {
            return Some(k);
        }
    }
    None
}

pub fn analyze_line(board: &Board, line: &[Move], budget: u64) -> LineAnalysis {
    if !verify_line_modulo(board, line) {
        return LineAnalysis {
            line_valid: false,
            plies: Vec::new(),
        };
    }
    let mut positions = vec![board.clone()];
    for mv in line {
        let next = positions.last().expect("root board").apply(*mv);
        positions.push(next);
    }
    let mut plies = Vec::with_capacity(line.len());
    for i in 0..line.len() {
        let pos = &positions[i];
        let attacker = i.is_multiple_of(2);
        let remaining = nominal_remaining(&positions, line, i);
        let chosen_child = pos.apply(line[i]);
        let chosen_mate_in = if attacker {
            min_mate_after_attacker(&chosen_child, remaining, budget)
        } else {
            min_mate_after_defender(&chosen_child, remaining, budget)
        };
        let mut alternatives = Vec::new();
        if attacker {
            for mv in checking_moves(pos) {
                if mv == line[i] {
                    continue;
                }
                let child = pos.apply(mv);
                let mut ctx = Ctx::new(budget);
                let verdict = defender_fails(&child, remaining, &mut ctx);
                let mate_in = if verdict == Verdict::Yes {
                    min_mate_after_attacker(&child, remaining, budget)
                } else {
                    None
                };
                alternatives.push(AlternativeVerdict {
                    mv,
                    verdict,
                    mate_in,
                });
            }
        } else {
            for mv in legal_moves(pos) {
                if mv == line[i] {
                    continue;
                }
                let child = pos.apply(mv);
                let mut ctx = Ctx::new(budget);
                let verdict = attacker_mates(&child, remaining, &mut ctx);
                let mate_in = if verdict == Verdict::Yes {
                    min_mate_after_defender(&child, remaining, budget)
                } else {
                    None
                };
                alternatives.push(AlternativeVerdict {
                    mv,
                    verdict,
                    mate_in,
                });
            }
        }
        plies.push(PlyAnalysis {
            ply: i + 1,
            attacker,
            chosen: line[i],
            chosen_mate_in,
            alternatives,
        });
    }
    LineAnalysis {
        line_valid: true,
        plies,
    }
}

/// Equal-length defender variations: alternative defences whose continuation
/// mate length equals the chosen defence's continuation. `(ply, move)`.
///
/// This lists only *proven* equal-length variations. An empty list does
/// **not** by itself prove defender uniqueness: a defender ply whose
/// chosen continuation length is `None` was never measured, so no
/// comparison was possible there. Use [`defender_uniqueness`] for the
/// three-valued classification.
pub fn equal_length_variations(analysis: &LineAnalysis) -> Vec<(usize, Move)> {
    let mut out = Vec::new();
    for p in &analysis.plies {
        if p.attacker {
            continue;
        }
        let Some(chosen_len) = p.chosen_mate_in else {
            continue;
        };
        for a in &p.alternatives {
            if a.verdict == Verdict::Yes && a.mate_in == Some(chosen_len) {
                out.push((p.ply, a.mv));
            }
        }
    }
    out
}

/// Three-valued defender uniqueness of a line analysis.
///
/// Defender uniqueness is the claim that no alternative defence mates
/// in exactly the chosen defence's continuation length. Like every
/// other verdict in this crate, the claim is only made when it was
/// actually proven; a budget-starved analysis must not be read as
/// uniqueness. (Until 2026-12-03 `derive_sakui` used a plain `bool`
/// here and treated "no proven equal-length variation" as uniqueness,
/// so an analysis in which *nothing* had been measured reported the
/// line defender-unique. Unknown full-path audit, Issue #36.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefenderUniqueness {
    /// Every defender ply was fully determined (chosen continuation
    /// length measured, every alternative's verdict and — when it
    /// mates — its length measured) and no alternative defence mates
    /// in the chosen length.
    Unique,
    /// An alternative defence provably mates in the chosen
    /// continuation length (同手数の変化).
    NotUnique,
    /// At least one defender ply could not be fully determined
    /// within budget: the chosen continuation length is unknown, an
    /// alternative's verdict is `Unknown`, or a mating alternative's
    /// length is unknown. Uniqueness is neither proven nor refuted.
    Undetermined,
}

/// Classify the defender uniqueness of `analysis`.
///
/// A proven equal-length variation refutes uniqueness outright. Any
/// undetermined defender ply leaves the question open. `Unique` is
/// returned only when every defender ply was fully determined and no
/// equal-length variation exists. An invalid line proves nothing, so
/// it is `Undetermined`.
pub fn defender_uniqueness(analysis: &LineAnalysis) -> DefenderUniqueness {
    if !analysis.line_valid {
        return DefenderUniqueness::Undetermined;
    }
    let mut saw_undetermined = false;
    for p in &analysis.plies {
        if p.attacker {
            continue;
        }
        let Some(chosen_len) = p.chosen_mate_in else {
            saw_undetermined = true;
            continue;
        };
        for a in &p.alternatives {
            match a.verdict {
                Verdict::Yes => match a.mate_in {
                    Some(n) if n == chosen_len => return DefenderUniqueness::NotUnique,
                    Some(_) => {}
                    None => saw_undetermined = true,
                },
                Verdict::No => {}
                Verdict::Unknown => saw_undetermined = true,
            }
        }
    }
    if saw_undetermined {
        DefenderUniqueness::Undetermined
    } else {
        DefenderUniqueness::Unique
    }
}

/// Natural-language rendering of a line analysis (goal 5). Measurements and
/// verdicts only; it never presents an unknown as proven.
pub fn render_analysis(analysis: &LineAnalysis) -> String {
    use std::fmt::Write;
    if !analysis.line_valid {
        return "line invalid\n".to_string();
    }
    let mut out = String::new();
    for p in &analysis.plies {
        let side = if p.attacker { "attacker" } else { "defender" };
        let chosen = match p.chosen_mate_in {
            Some(n) => format!("{} (mate continues in {n} plies)", p.chosen.to_usi()),
            None => p.chosen.to_usi().to_string(),
        };
        let _ = writeln!(out, "ply {} ({side}): {chosen}", p.ply);
        for a in &p.alternatives {
            let desc = match (a.verdict, a.mate_in) {
                (Verdict::Yes, Some(n)) if p.attacker => {
                    format!("also mates in {n} plies -- non-unique (余詰)")
                }
                (Verdict::Yes, Some(n)) => format!("also mates in {n} plies -- variation (変化)"),
                (Verdict::Yes, None) => "also mates -- non-unique/variation".to_string(),
                (Verdict::No, _) => "rejected: no mate within the nominal length".to_string(),
                (Verdict::Unknown, _) => "unknown (budget exhausted)".to_string(),
            };
            let _ = writeln!(out, "  alt {}: {desc}", a.mv.to_usi());
        }
    }
    out
}
