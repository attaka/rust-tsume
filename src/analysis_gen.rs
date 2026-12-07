//! Generation of structured analysis records (REQ-008 stage 1):
//! the position scan, the fact-layer classification, the
//! interpretation layer (technique names) and the causal-claim
//! extraction that turn a composed line into an
//! [`AnalysisRecord`].
//!
//! Everything here is derived from engine verdicts and
//! deterministic position facts:
//!
//! - The **scan** replays the line with rt's own move generator
//!   (checks, checking pieces, captures, legal-reply counts, hand
//!   changes, piece identity across the line). Stage 1-1 of the
//!   plan: the scan is cross-checked ply by ply against an
//!   independent replay (python-shogi) on the pilot works.
//! - The **fact layer** codes come from the budgeted alternative
//!   verification (`verify_sakui_budgeted`, via
//!   [`AnalysisRecord::from_budgeted`]) plus, at defender plies,
//!   branch measurements with the mudaai-exclusion solver (the
//!   same solver the nominal certification uses). `R-D1` is only
//!   assigned when every alternative defence was decided by the
//!   decider *and* every branch length was measured; the count of
//!   equal-length variations and the verified variation lines are
//!   recorded with it. Where the verification's fast-prover stage
//!   disagreed with the decider, the decider's verdict is adopted
//!   and the disagreement is recorded in the record (stage 2-1);
//!   each branch measurement also records whether it is an exact
//!   enumeration or a solver witness.
//! - The **interposition classification** (`R-D3` futile / `R-D4`
//!   meaningful) is line-relative: the value-preservation
//!   criterion of REQ-002, operationalised by `mudaai::filter_pv`
//!   (the pair collapses out of the composed line, or it does
//!   not). It is deliberately not the node-relative judgement of
//!   `Solver::eval_interposition`; see
//!   [`classify_interposition_in_line`] for the distinction and
//!   the z123 example where the two disagree. The
//!   classification's normative source remains REQ-002; until
//!   its decision point is met this is the current operational
//!   judgement, as the schema doc records.
//! - The **interpretation layer** assigns technique names by the
//!   observation table (`docs/research/muse/REQ008_OBSERVATION_TABLE.md`):
//!   each name rests on a stated scan/verdict observation, first
//!   matching rule wins, at most one name per ply.
//! - **Causal claims** are extracted by fixed rules; each claim
//!   carries its backing kind, and only claims backed by the
//!   decider, by full enumeration or by a shortest certification
//!   count as verified causal relations in the progress metrics.
//!   Scan-fact claims are recorded as candidates.

use std::collections::HashMap;

use crate::analysis::{
    AnalysisRecord, BackingKind, CausalClaim, Interpretation, UndecidedItem, VariationLine,
};
use crate::board::{file_of, rank_of, sq_to_usi, Board, Move, Square};
use crate::movegen::{
    attackers_of, checking_moves, evasion_moves, in_check, is_mated, legal_moves,
};
use crate::mudaai::{filter_pv, is_interposition, is_mate_modulo, verify_line_modulo};
use crate::piece::{Color, PieceKind};
use crate::sakui::{verify_sakui_budgeted, AltBudgetPlan, AltDiscrepancy, SakuiOutcome};
use crate::solver::{SolveResult, Solver};

/// Budgets and slack for the generation-side measurements. Node
/// counts only (deterministic), like the rest of REQ-008.
#[derive(Debug, Clone, Copy)]
pub struct GenConfig {
    /// Node limit per branch solve (defence-branch measurement).
    pub branch_node_limit: u64,
    /// Extra plies beyond the composed length when measuring a
    /// defence branch, so "longer than the composed defence" is
    /// distinguishable from "escapes".
    pub branch_slack: usize,
}

impl Default for GenConfig {
    fn default() -> Self {
        GenConfig {
            branch_node_limit: 4_000_000,
            branch_slack: 6,
        }
    }
}

/// Deterministic facts about one ply of a line, from rt's own
/// move generator. Piece identity (`moved_piece_id`,
/// `piece_id_after`, `captured_piece_id`) tracks individual board
/// pieces across the line: ids are assigned to the initial board
/// pieces and to each dropped piece, and move with the piece.
#[derive(Debug, Clone, PartialEq)]
pub struct PlyScan {
    /// 1-based ply number.
    pub ply: usize,
    /// The move played.
    pub mv: Move,
    /// True when the mover is the defender (even ply).
    pub defender: bool,
    /// The move gives check (the side to move next is in check).
    pub gives_check: bool,
    /// Squares and kinds of the mover's pieces that attack the
    /// opponent's king after the move (the checking pieces).
    pub checkers: Vec<(Square, PieceKind)>,
    /// The moved piece itself is one of the checking pieces.
    pub moved_piece_is_checker: bool,
    /// Some checking piece is not the moved piece (a discovered
    /// check component exists).
    pub discovered_check: bool,
    /// Board kind captured by the move, if any.
    pub captured: Option<PieceKind>,
    /// Identity of the captured piece, if any.
    pub captured_piece_id: Option<u32>,
    /// Identity of the piece that moved (for a drop, the new
    /// piece's fresh identity).
    pub moved_piece_id: u32,
    /// Identity of the piece on the destination square after the
    /// move.
    pub piece_id_after: u32,
    /// Kind of the moved piece after the move (after promotion).
    pub moved_kind_after: PieceKind,
    /// Legal moves available to the side to move after this move
    /// (for a defender ply's eve, the number of defences).
    pub legal_replies: usize,
    /// The side to move after this move is mated.
    pub mated_after: bool,
    /// Hand counts after the move, `[black, white]`, indexed by
    /// `HandKind as usize` (Pawn, Lance, Knight, Silver, Gold,
    /// Bishop, Rook).
    pub hand_after: [[u8; 7]; 2],
}

/// Replay `line` from `board` and scan every ply. The line is
/// assumed legal (the caller's verification establishes that).
pub fn scan_line(board: &Board, line: &[Move]) -> Vec<PlyScan> {
    let mut scans = Vec::with_capacity(line.len());
    let mut pos = board.clone();
    let mut ids: [Option<u32>; 81] = [None; 81];
    let mut next_id: u32 = 1;
    for sq in 0..81usize {
        if pos.squares[sq].is_some() {
            ids[sq] = Some(next_id);
            next_id += 1;
        }
    }
    for (idx, &mv) in line.iter().enumerate() {
        let mover = pos.turn;
        let captured = if mv.from.is_some() {
            pos.squares[mv.to as usize].map(|p| p.kind)
        } else {
            None
        };
        let captured_piece_id = if mv.from.is_some() {
            ids[mv.to as usize]
        } else {
            None
        };
        let moved_piece_id = match mv.from {
            Some(f) => ids[f as usize].unwrap_or_else(|| {
                let id = next_id;
                next_id += 1;
                id
            }),
            None => {
                let id = next_id;
                next_id += 1;
                id
            }
        };
        let next = pos.apply(mv);
        if let Some(f) = mv.from {
            ids[f as usize] = None;
        }
        ids[mv.to as usize] = Some(moved_piece_id);
        let gives_check = in_check(&next, next.turn);
        let checkers: Vec<(Square, PieceKind)> = if gives_check {
            match next.king_sq(next.turn) {
                Some(ksq) => attackers_of(&next, ksq, mover)
                    .iter()
                    .map(|&sq| {
                        (
                            sq,
                            next.squares[sq as usize]
                                .map(|p| p.kind)
                                .unwrap_or(PieceKind::King),
                        )
                    })
                    .collect(),
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let moved_piece_is_checker = checkers.iter().any(|(sq, _)| *sq == mv.to);
        let discovered_check = checkers.iter().any(|(sq, _)| *sq != mv.to);
        scans.push(PlyScan {
            ply: idx + 1,
            mv,
            defender: idx % 2 == 1,
            gives_check,
            checkers,
            moved_piece_is_checker,
            discovered_check,
            captured,
            captured_piece_id,
            moved_piece_id,
            piece_id_after: moved_piece_id,
            moved_kind_after: next.squares[mv.to as usize]
                .map(|p| p.kind)
                .unwrap_or(PieceKind::King),
            legal_replies: legal_moves(&next).len(),
            mated_after: is_mated(&next),
            hand_after: [*next.hand(Color::Black), *next.hand(Color::White)],
        });
        pos = next;
    }
    scans
}

/// The positions of a line: `line_positions(board, line)[i]` is
/// the position before ply `i + 1` (index 0 is the root).
pub fn line_positions(board: &Board, line: &[Move]) -> Vec<Board> {
    let mut out = Vec::with_capacity(line.len() + 1);
    let mut pos = board.clone();
    out.push(pos.clone());
    for &mv in line {
        pos = pos.apply(mv);
        out.push(pos.clone());
    }
    out
}

/// Classification of one interposition **in a composed line**
/// (the value-preservation criterion of REQ-002, operationalised
/// by `mudaai::filter_pv`): the interposition is futile when the
/// pair it forms with the attacker's immediate capture can be
/// removed from the line and the shortened line still verifies
/// modulo; it is meaningful when the pair cannot be removed --
/// the interposed piece is never captured by the attacker in the
/// line, the capture is not immediate, or the shortened line no
/// longer verifies.
///
/// This is deliberately *not* the node-relative judgement of
/// `Solver::eval_interposition` (which asks whether the
/// interposition extends the mate beyond the node's real
/// defences, for PV construction): the two disagree, e.g. on
/// z123's gold interposition, whose branch is exactly as long as
/// the longest real defence yet which is never captured and goes
/// on to capture twice, so the composed line's nominal count
/// rests on it. The record's R-D3 / R-D4 follow the line-relative
/// criterion, as do the decider's nominal accounting and the
/// pilot's classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpositionClass {
    /// 無駄合: the pair collapses out of the line.
    Futile,
    /// 中合: the pair stands; the nominal count includes it.
    Meaningful,
    /// The collapse test itself could not be decided.
    Unknown,
}

impl InterpositionClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            InterpositionClass::Futile => "futile",
            InterpositionClass::Meaningful => "meaningful",
            InterpositionClass::Unknown => "unknown",
        }
    }
}

fn exclusion_solver(node_limit: u64) -> Solver {
    let mut s = Solver::new(node_limit);
    s.set_exclude_mudaai(true);
    s
}

/// Classify the interposition played at 1-based `ply` of `line`
/// (from root `board`, with `scans` from [`scan_line`]), by the
/// line-relative criterion of [`InterpositionClass`].
pub fn classify_interposition_in_line(
    board: &Board,
    line: &[Move],
    scans: &[PlyScan],
    ply: usize,
) -> InterpositionClass {
    let piece = scans[ply - 1].piece_id_after;
    // The first attacker capture of the interposed piece.
    let capture_ply = scans
        .iter()
        .find(|s| !s.defender && s.ply > ply && s.captured_piece_id == Some(piece))
        .map(|s| s.ply);
    match capture_ply {
        // Never captured, or not captured immediately: no pair
        // forms, so nothing collapses.
        None => InterpositionClass::Meaningful,
        Some(q) if q != ply + 1 => InterpositionClass::Meaningful,
        Some(q) => {
            let candidate: Vec<Move> = line
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != ply - 1 && *i != q - 1)
                .map(|(_, m)| *m)
                .collect();
            if candidate.is_empty() {
                return InterpositionClass::Meaningful;
            }
            let mut ctl = crate::control::Control::unlimited();
            match crate::mudaai::verify_line_modulo_controlled(
                board, &candidate, board.turn, &mut ctl,
            ) {
                Ok(true) => InterpositionClass::Futile,
                Ok(false) => InterpositionClass::Meaningful,
                Err(_) => InterpositionClass::Unknown,
            }
        }
    }
}

/// One measured alternative defence at a defender ply.
#[derive(Debug, Clone, PartialEq)]
pub struct BranchDetail {
    /// The alternative move, in USI.
    pub alternative: String,
    /// "mate" (with `total`), "longer_or_escape", or "unknown".
    pub outcome: String,
    /// Total nominal plies from the defender ply when the branch
    /// mates (the alternative plus its continuation).
    pub total: Option<usize>,
    /// How the branch was measured (stage 2-1): `"exact"` for
    /// the exact min-max enumeration (the recorded total is the
    /// branch's exact nominal value), `"solver"` for the
    /// exclusion-solver measurement (the recorded total is a
    /// replay-verified witness: a mating line of exactly that
    /// nominal length exists, so the branch's value is at most
    /// the recorded total).
    pub method: String,
    /// True iff this mating alternative defence was classified as a
    /// REQ-002 futile interposition (excluded from `equal_length`).
    pub is_futile_interposition: bool,
}

/// Branch measurements at one defender ply.
#[derive(Debug, Clone, PartialEq)]
pub struct DefenceDetail {
    pub ply: usize,
    /// Nominal total of the composed defence (the defence plus
    /// the filtered remainder of the line).
    pub chosen_total: usize,
    pub branches: Vec<BranchDetail>,
    /// Number of genuine (non-futile) alternatives mating in
    /// exactly `chosen_total`, when every alternative was measured
    /// as mating; `None` when some alternative was longer,
    /// escaping or undecided.
    pub equal_length: Option<usize>,
    /// Number of alternative defences classified as REQ-002 futile
    /// interpositions (excluded from `equal_length`).
    pub futile_interpositions: usize,
}

/// Leaf budget (composed-line evaluations) for the exact branch
/// enumeration below, per branch, shared across the deepening
/// rounds. Exhaustion aborts the exact attempt for that branch
/// and the solver measurement is used.
const EXACT_BRANCH_LEAF_BUDGET: u64 = 200_000;
/// Node budget (attacker-node expansions) for the exact branch
/// enumeration, per branch, shared across the deepening rounds.
const EXACT_BRANCH_NODE_BUDGET: u64 = 2_000_000;
/// The exact enumeration is attempted only when the composed
/// (chosen) defence is at most this many nominal plies, where
/// exhaustive enumeration of the branch tree stays tractable.
const EXACT_BRANCH_MAX_CHOSEN_TOTAL: usize = 6;

/// Exact composed-nominal value of one alternative defence, by
/// min-max enumeration of the branch tree.
///
/// The cost of a completed path is the nominal (modulo-filtered)
/// length of the composed line `[attacker move, alternative,
/// path...]`, exactly the quantity [`measure_defence_branches`]
/// records; the attacker minimises it and the defender maximises
/// it. This matters because the solver-based measurement reads
/// the total off one returned PV: when several PVs tie in the
/// solver's own counting but differ after composition (a defence
/// interposition whose capture pair collapses only for some
/// mating moves), the recorded total depends on which PV the
/// solver happened to return, and when the returned PV does not
/// survive the composed filter check the branch is reported
/// unmeasured even though it mates quickly.
///
/// Soundness of a round: at defender nodes every reply must
/// resolve, so a resolved attacker move has an exact value; at
/// attacker nodes a move that stays unresolved inside the raw
/// cap is skipped, so the round's minimum is in general only an
/// upper bound on the true value. A round is therefore accepted
/// only when (a) no attacker move was skipped anywhere in the
/// tree, or (b) its value equals the branch's floor (1 when the
/// alternative is an interposition whose capture mates at once,
/// so the pair collapses onto the mating move; otherwise 2),
/// which no skipped move can beat. Rounds run with iterative
/// deepening on the raw-ply cap; the function returns `None`
/// when no round up to `raw_cap` is accepted (or a budget is
/// exhausted), and the caller falls back to the solver
/// measurement. On success it also returns a witness
/// continuation (the moves after the alternative) attaining
/// the value.
fn measure_branch_exact(
    attacker_pos: &Board,
    atk_mv: Move,
    alt: Move,
    raw_cap: usize,
) -> Option<(usize, Vec<Move>)> {
    struct Search<'a> {
        attacker_pos: &'a Board,
        atk_mv: Move,
        raw_cap: usize,
        leaves: u64,
        nodes: u64,
        aborted: bool,
        /// Set when an attacker move stayed unresolved inside the
        /// cap while its node still produced a value.
        subset_min: bool,
    }
    impl Search<'_> {
        /// Value of a completed path (`[alt, ...]`) as the nominal
        /// total from the attacker node, if the composed line
        /// verifies as a modulo mate line.
        fn leaf(&mut self, path: &[Move]) -> Option<(usize, Vec<Move>)> {
            if self.leaves == 0 {
                self.aborted = true;
                return None;
            }
            self.leaves -= 1;
            let mut full = Vec::with_capacity(path.len() + 1);
            full.push(self.atk_mv);
            full.extend_from_slice(path);
            if !verify_line_modulo(self.attacker_pos, &full) {
                return None;
            }
            let (filtered, _) = filter_pv(self.attacker_pos, &full);
            Some((filtered.len() - 1, path[1..].to_vec()))
        }

        /// Min-max at an attacker node; `path` holds `[alt, ...]`
        /// and ends at an attacker-to-move position.
        fn attacker(&mut self, pos: &Board, path: &mut Vec<Move>) -> Option<(usize, Vec<Move>)> {
            if self.aborted || path.len() >= self.raw_cap {
                return None;
            }
            if self.nodes == 0 {
                self.aborted = true;
                return None;
            }
            self.nodes -= 1;
            let mut best: Option<(usize, Vec<Move>)> = None;
            let mut skipped = false;
            for c in checking_moves(pos) {
                let next = pos.apply(c);
                path.push(c);
                let cand = if is_mated(&next) || is_mate_modulo(&next) {
                    self.leaf(path)
                } else if path.len() + 2 <= self.raw_cap {
                    let (real, inters) = evasion_moves(&next);
                    let replies: Vec<Move> = real.into_iter().chain(inters).collect();
                    if replies.is_empty() {
                        self.leaf(path)
                    } else {
                        let mut worst: Option<(usize, Vec<Move>)> = None;
                        let mut all = true;
                        for r in replies {
                            let pos3 = next.apply(r);
                            path.push(r);
                            let sub = self.attacker(&pos3, path);
                            path.pop();
                            match sub {
                                Some((v, w)) => {
                                    if worst.as_ref().is_none_or(|(wv, _)| v > *wv) {
                                        worst = Some((v, w));
                                    }
                                }
                                None => {
                                    all = false;
                                    break;
                                }
                            }
                            if self.aborted {
                                break;
                            }
                        }
                        if all && !self.aborted {
                            worst
                        } else {
                            None
                        }
                    }
                } else {
                    None
                };
                path.pop();
                if self.aborted {
                    return None;
                }
                match cand {
                    Some((v, w)) => {
                        if best.as_ref().is_none_or(|(bv, _)| v < *bv) {
                            best = Some((v, w));
                        }
                    }
                    None => {
                        skipped = true;
                    }
                }
            }
            if skipped && best.is_some() {
                self.subset_min = true;
            }
            best
        }
    }

    let def_pos = attacker_pos.apply(atk_mv);
    let child = def_pos.apply(alt);
    let mut search = Search {
        attacker_pos,
        atk_mv,
        raw_cap: 0,
        leaves: EXACT_BRANCH_LEAF_BUDGET,
        nodes: EXACT_BRANCH_NODE_BUDGET,
        aborted: false,
        subset_min: false,
    };
    // The branch floor: 1 only when some checking move from the
    // child makes the composed three-move line filter to a
    // single nominal ply (the interposition pair collapsing
    // onto the mating capture); otherwise 2.
    let mut floor = 2;
    for c in checking_moves(&child) {
        let full = [atk_mv, alt, c];
        if verify_line_modulo(attacker_pos, &full)
            && filter_pv(attacker_pos, &full).0.len() - 1 == 1
        {
            floor = 1;
            break;
        }
    }
    // Iterative deepening on the raw-ply cap (path length from
    // the defence ply, alternative included; mate paths have
    // even length). Acceptance rules: see the doc comment.
    let mut cap = 2;
    loop {
        search.raw_cap = cap;
        search.subset_min = false;
        let mut path = vec![alt];
        let result = search.attacker(&child, &mut path);
        if search.aborted {
            return None;
        }
        if let Some((v, _)) = &result {
            if !search.subset_min || *v == floor {
                return result;
            }
        }
        if cap >= raw_cap {
            return None;
        }
        cap = (cap + 2).min(raw_cap);
    }
}

/// Measure every alternative defence at a defender ply.
/// `attacker_pos` is the position before the preceding attacker
/// move and `suffix` the remainder of the line starting at that
/// attacker move (`[attacker move, chosen defence, ...]`); the
/// measurement is taken from the attacker node because
/// `filter_pv` / `verify_line_modulo` read the roles off
/// `board.turn`. A branch counts as measured only when its line
/// replays (from the attacker node) to a modulo mate at the
/// measured nominal length: either an exact min-max enumeration
/// of the branch tree (short composed defences only, see
/// `measure_branch_exact`), or the solver's PV passing the same
/// composed replay check (the variation lines stored in the
/// record come from these verified lines).
/// REQ-002 futile-interposition classification for an alternative defence `alt`
/// at `def_pos = attacker_pos.apply(atk_mv)` with verified continuation `pv`:
/// `alt` is a futile interposition iff (1) `is_interposition(&def_pos, alt)`,
/// (2) `pv` starts with an immediate board capture `cap` on `alt.to`, and
/// (3) removing `(alt, cap)` yields a non-empty shortened line `[atk_mv, pv[1..]]`
/// that still verifies modulo mate under REQ-002 (`verify_line_modulo_controlled`
/// == `Ok(true)`) with unchanged nominal length `total`.
fn is_req002_futile_defence_branch(
    attacker_pos: &Board,
    def_pos: &Board,
    atk_mv: Move,
    alt: Move,
    pv: &[Move],
    total: usize,
) -> bool {
    if !is_interposition(def_pos, alt) {
        return false;
    }
    let Some(&cap) = pv.first() else {
        return false;
    };
    if cap.from.is_none() || cap.to != alt.to {
        return false;
    }
    let mut shortened = Vec::with_capacity(pv.len());
    shortened.push(atk_mv);
    shortened.extend_from_slice(&pv[1..]);
    let mut ctl = crate::control::Control::unlimited();
    match crate::mudaai::verify_line_modulo_controlled(
        attacker_pos,
        &shortened,
        attacker_pos.turn,
        &mut ctl,
    ) {
        Ok(true) => {
            filter_pv(attacker_pos, &shortened)
                .0
                .len()
                .saturating_sub(1)
                == total
        }
        _ => false,
    }
}

pub fn measure_defence_branches(
    attacker_pos: &Board,
    suffix: &[Move],
    node_limit: u64,
    slack: usize,
) -> DefenceMeasurement {
    let atk_mv = suffix[0];
    let chosen = suffix[1];
    let def_pos = attacker_pos.apply(atk_mv);
    let (filtered, _) = filter_pv(attacker_pos, suffix);
    let chosen_total = filtered.len() - 1;
    let (real, inters) = evasion_moves(&def_pos);
    let mut branches = Vec::new();
    let mut equal_pvs: Vec<(Move, Vec<Move>)> = Vec::new();
    let mut all_mate = true;
    let mut elv = 0usize;
    let mut futile_count = 0usize;
    for a in real.iter().chain(inters.iter()) {
        if *a == chosen {
            continue;
        }
        // For short composed defences, prefer the exact min-max
        // enumeration: it measures branches whose solver PV does
        // not survive the composed filter check, and it is immune
        // to PV tie-breaking in the solver's own counting.
        if chosen_total <= EXACT_BRANCH_MAX_CHOSEN_TOTAL {
            if let Some((total, pv)) =
                measure_branch_exact(attacker_pos, atk_mv, *a, chosen_total + slack)
            {
                let is_futile =
                    is_req002_futile_defence_branch(attacker_pos, &def_pos, atk_mv, *a, &pv, total);
                if is_futile {
                    futile_count += 1;
                } else if total == chosen_total {
                    elv += 1;
                    equal_pvs.push((*a, pv));
                }
                branches.push(BranchDetail {
                    alternative: a.to_usi(),
                    outcome: "mate".to_string(),
                    total: Some(total),
                    method: "exact".to_string(),
                    is_futile_interposition: is_futile,
                });
                continue;
            }
        }
        let child = def_pos.apply(*a);
        let bound = chosen_total - 1 + slack;
        match exclusion_solver(node_limit).solve(&child, bound) {
            SolveResult::Mate { plies, pv, .. } => {
                let total = 1 + plies;
                let mut full = vec![atk_mv, *a];
                full.extend(pv.iter().copied());
                let verified = verify_line_modulo(attacker_pos, &full)
                    && filter_pv(attacker_pos, &full).0.len() - 1 == total;
                if verified {
                    let is_futile = is_req002_futile_defence_branch(
                        attacker_pos,
                        &def_pos,
                        atk_mv,
                        *a,
                        &pv,
                        total,
                    );
                    if is_futile {
                        futile_count += 1;
                    } else if total == chosen_total {
                        elv += 1;
                        equal_pvs.push((*a, pv));
                    }
                    branches.push(BranchDetail {
                        alternative: a.to_usi(),
                        outcome: "mate".to_string(),
                        total: Some(total),
                        method: "solver".to_string(),
                        is_futile_interposition: is_futile,
                    });
                } else {
                    all_mate = false;
                    branches.push(BranchDetail {
                        alternative: a.to_usi(),
                        outcome: "unknown".to_string(),
                        total: None,
                        method: "solver".to_string(),
                        is_futile_interposition: false,
                    });
                }
            }
            SolveResult::NoMateWithinDepth { .. } => {
                all_mate = false;
                branches.push(BranchDetail {
                    alternative: a.to_usi(),
                    outcome: "longer_or_escape".to_string(),
                    total: None,
                    method: "solver".to_string(),
                    is_futile_interposition: false,
                });
            }
            SolveResult::Unknown { .. } => {
                all_mate = false;
                branches.push(BranchDetail {
                    alternative: a.to_usi(),
                    outcome: "unknown".to_string(),
                    total: None,
                    method: "solver".to_string(),
                    is_futile_interposition: false,
                });
            }
        }
    }
    (
        DefenceDetail {
            ply: 0,
            chosen_total,
            branches,
            equal_length: if all_mate { Some(elv) } else { None },
            futile_interpositions: futile_count,
        },
        equal_pvs,
    )
}

/// One defender ply's branch measurement: the detail record
/// plus the verified PVs of the equal-length alternatives
/// (alternative move, continuation after it).
pub type DefenceMeasurement = (DefenceDetail, Vec<(Move, Vec<Move>)>);

/// Side output of a generation run: the measurements behind the
/// record, for the stage report (the record itself stays the
/// schema's shape).
#[derive(Debug, Clone)]
pub struct GenDetails {
    pub scans: Vec<PlyScan>,
    /// (ply, class) for every interposition in the line.
    pub interpositions: Vec<(usize, InterpositionClass)>,
    pub defences: Vec<DefenceDetail>,
    /// Fast-prover / decider disagreements recorded during the
    /// alternative verification, as (ply, discrepancy) pairs
    /// (stage 2-1). The same entries are carried in the record
    /// itself, inside each ply's alternative summary.
    pub discrepancies: Vec<(usize, AltDiscrepancy)>,
    /// Causal claims with a verified backing kind
    /// (decider_complete / full_enumeration / shortest_certified).
    pub verified_claims: usize,
    /// Causal claims backed only by scan facts (candidates).
    pub candidate_claims: usize,
}

fn kind_name(kind: PieceKind) -> &'static str {
    match kind {
        PieceKind::Pawn => "歩",
        PieceKind::Lance => "香",
        PieceKind::Knight => "桂",
        PieceKind::Silver => "銀",
        PieceKind::Gold => "金",
        PieceKind::Bishop => "角",
        PieceKind::Rook => "飛",
        PieceKind::King => "玉",
        PieceKind::Tokin => "と金",
        PieceKind::PromotedLance => "成香",
        PieceKind::PromotedKnight => "成桂",
        PieceKind::PromotedSilver => "成銀",
        PieceKind::Horse => "龍馬",
        PieceKind::Dragon => "龍王",
    }
}

fn is_major(kind: PieceKind) -> bool {
    matches!(
        kind,
        PieceKind::Bishop | PieceKind::Horse | PieceKind::Rook | PieceKind::Dragon
    )
}

fn is_sliding(kind: PieceKind) -> bool {
    matches!(
        kind,
        PieceKind::Bishop
            | PieceKind::Horse
            | PieceKind::Rook
            | PieceKind::Dragon
            | PieceKind::Lance
    )
}

fn chebyshev(a: Square, b: Square) -> i32 {
    (file_of(a) - file_of(b))
        .abs()
        .max((rank_of(a) - rank_of(b)).abs())
}

/// Piece symbol in the python-shogi convention (`+R`, `g`, ...):
/// used by the scan's JSON dump so the stage-1 cross-check can
/// compare against the independent replay verbatim.
pub fn kind_symbol(kind: PieceKind, owner: Color) -> String {
    let base = match kind {
        PieceKind::Pawn | PieceKind::Tokin => 'P',
        PieceKind::Lance | PieceKind::PromotedLance => 'L',
        PieceKind::Knight | PieceKind::PromotedKnight => 'N',
        PieceKind::Silver | PieceKind::PromotedSilver => 'S',
        PieceKind::Gold => 'G',
        PieceKind::Bishop | PieceKind::Horse => 'B',
        PieceKind::Rook | PieceKind::Dragon => 'R',
        PieceKind::King => 'K',
    };
    let mut s = String::new();
    if kind.is_promoted() {
        s.push('+');
    }
    s.push(if owner == Color::Black {
        base
    } else {
        base.to_ascii_lowercase()
    });
    s
}

/// JSON dump of one scan entry, in the shape the stage-1
/// cross-check compares against the independent replay.
pub fn scan_json(scan: &PlyScan, mover: Color) -> String {
    let checkers = scan
        .checkers
        .iter()
        .map(|(sq, kind)| format!("\"{}{}\"", sq_to_usi(*sq), kind_symbol(*kind, mover)))
        .collect::<Vec<_>>()
        .join(", ");
    let captured = match scan.captured {
        Some(kind) => format!("\"{}\"", kind_symbol(kind, mover.opp())),
        None => "null".to_string(),
    };
    let hand = |h: [u8; 7]| {
        h.iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "{{\"ply\": {}, \"move\": \"{}\", \"gives_check\": {}, \"checkers\": [{}], \"captured\": {}, \"legal_replies\": {}, \"mated_after\": {}, \"hand_b\": [{}], \"hand_w\": [{}]}}",
        scan.ply,
        scan.mv.to_usi(),
        scan.gives_check,
        checkers,
        captured,
        scan.legal_replies,
        scan.mated_after,
        hand(scan.hand_after[0]),
        hand(scan.hand_after[1]),
    )
}

/// Generate a full analysis record for `line` from `board`: the
/// budgeted alternative verification (fact-layer skeleton), the
/// scan, the fact-layer codes, the interpretation layer and the
/// causal claims. The returned record satisfies
/// [`AnalysisRecord::validate`] whenever the underlying
/// verification produced a record at all; callers must still
/// check `validate()` and must not present an invalid record.
pub fn generate_record(
    board: &Board,
    line: &[Move],
    work_id: &str,
    plan: &AltBudgetPlan,
    cfg: &GenConfig,
) -> (AnalysisRecord, GenDetails) {
    let report = verify_sakui_budgeted(board, line, plan);
    let mut record = AnalysisRecord::from_budgeted(work_id, line, &report);
    let mut discrepancies: Vec<(usize, AltDiscrepancy)> = Vec::new();
    for r in &report.plies {
        for d in &r.discrepancies {
            discrepancies.push((r.ply, *d));
        }
    }
    let positions = line_positions(board, line);
    let scans = scan_line(board, line);
    let attacker = board.turn;
    let defender = attacker.opp();
    let n = line.len();

    // --- Interposition classification (defender plies) ---
    let mut inter_class: HashMap<usize, InterpositionClass> = HashMap::new();
    let mut interpositions: Vec<(usize, InterpositionClass)> = Vec::new();
    for (idx, &mv) in line.iter().enumerate() {
        let ply = idx + 1;
        if ply % 2 == 0 && is_interposition(&positions[idx], mv) {
            let class = classify_interposition_in_line(board, line, &scans, ply);
            inter_class.insert(ply, class);
            interpositions.push((ply, class));
        }
    }
    // Identities of the interposed pieces (for capture tracking).
    let inter_ids: Vec<u32> = interpositions
        .iter()
        .map(|(ply, _)| scans[ply - 1].piece_id_after)
        .collect();

    // --- Defence-branch measurements at decided defender plies ---
    let mut defences: Vec<DefenceDetail> = Vec::new();
    let mut defence_by_ply: HashMap<usize, DefenceMeasurement> = HashMap::new();
    for (idx, _) in line.iter().enumerate() {
        let ply = idx + 1;
        if ply % 2 != 0 {
            continue;
        }
        let alt = record.plies[idx].facts.alt.clone();
        let Some(alt) = alt else { continue };
        if !alt.decided || alt.alternatives == 0 || alt.mating_alternatives != alt.alternatives {
            continue;
        }
        let (mut detail, pvs) = measure_defence_branches(
            &positions[idx - 1],
            &line[idx - 1..],
            cfg.branch_node_limit,
            cfg.branch_slack,
        );
        detail.ply = ply;
        // The evasion partition must account for every alternative
        // the decider saw; otherwise the measurement is not trusted.
        if detail.branches.len() != alt.alternatives {
            detail.equal_length = None;
        }
        defences.push(detail.clone());
        defence_by_ply.insert(ply, (detail, pvs));
    }

    // --- Attacker hand ledger: capture -> re-drop chains ---
    // A drop counts as a re-drop only when the kind cannot come
    // from the attacker's initial hand (initial pieces are spent
    // first, conservatively) and a captured unit of the kind is
    // still waiting. This keeps the claim factual: with an empty
    // initial hand, as in the pilot works, it is exact.
    let mut initial_hand = *board.hand(attacker);
    let mut captured_queue: Vec<(PieceKind, usize)> = Vec::new(); // (hand kind, capture ply), FIFO
    let mut redrop_at: HashMap<usize, (usize, PieceKind)> = HashMap::new(); // drop ply -> (capture ply, kind)
    for scan in &scans {
        if scan.defender {
            continue;
        }
        if let Some(cap_kind) = scan.captured {
            if let Some(hk) = cap_kind.as_hand_kind() {
                captured_queue.push((hk.to_piece_kind(), scan.ply));
            }
        }
        if let Some(drop_kind) = scan.mv.drop_kind {
            let hk_idx = drop_kind
                .as_hand_kind()
                .map(|hk| hk as usize)
                .unwrap_or(usize::MAX);
            if hk_idx != usize::MAX && initial_hand[hk_idx] > 0 {
                initial_hand[hk_idx] -= 1;
            } else if let Some(pos) = captured_queue.iter().position(|(k, _)| *k == drop_kind) {
                let (kind, cap_ply) = captured_queue.remove(pos);
                redrop_at.insert(scan.ply, (cap_ply, kind));
            }
        }
    }

    // The piece that plays the final move (for pre-placement).
    let final_piece_id = scans.last().map(|s| s.piece_id_after);

    // --- Fact-layer codes + interpretation, ply by ply ---
    for (idx, scan) in scans.iter().enumerate() {
        let ply = idx + 1;
        let pos_after = &positions[idx + 1];
        let mut codes: Vec<String> = Vec::new();
        let mut interp: Vec<Interpretation> = Vec::new();
        if !scan.defender {
            // Attacker ply: uniqueness codes only when the
            // alternative checks at this ply were decided.
            if let Some(alt) = &record.plies[idx].facts.alt {
                if alt.decided {
                    codes.push(
                        if alt.mating_alternatives == 0 {
                            "R-A1"
                        } else {
                            "R-A4"
                        }
                        .to_string(),
                    );
                }
            }
            // Interpretation (observation table, attacker rules).
            let king_after = pos_after.king_sq(defender);
            let name_obs: Option<(&str, String)> = if let Some((cap_ply, kind)) =
                redrop_at.get(&ply)
            {
                Some((
                    "取った駒の再投入",
                    format!(
                        "{}手目に取った{}を、{}手目に打った（初手の持駒からは説明できない再投入）",
                        cap_ply,
                        kind_name(*kind),
                        ply
                    ),
                ))
            } else if scan.gives_check && !scan.moved_piece_is_checker {
                let checker_desc = scan
                    .checkers
                    .iter()
                    .map(|(sq, k)| format!("{}{}", sq_to_usi(*sq), kind_name(*k)))
                    .collect::<Vec<_>>()
                    .join("・");
                Some((
                    "開き王手",
                    format!(
                        "王手。動かした駒自身は利いておらず、背後の{}が王手駒になった",
                        checker_desc
                    ),
                ))
            } else if scan.gives_check
                && scan
                    .captured_piece_id
                    .is_some_and(|id| inter_ids.contains(&id))
            {
                Some(("合駒取り", "王手。玉方が打った合駒の駒を取った".to_string()))
            } else if scan.gives_check
                && scan.captured.is_some_and(is_major)
                && is_major(scan.moved_kind_after)
            {
                Some((
                    "大駒交換の王手",
                    format!(
                        "王手。大駒（{}）を大駒（{}）で取った",
                        kind_name(scan.captured.unwrap()),
                        kind_name(scan.moved_kind_after)
                    ),
                ))
            } else if scan.gives_check && scan.moved_kind_after == PieceKind::Knight {
                Some(("跳ねの王手", "王手。桂が跳ねて王手をかけた".to_string()))
            } else if scan.gives_check && scan.mv.promote {
                Some((
                    "成り込み王手",
                    format!(
                        "王手。{}が成って王手をかけた",
                        kind_name(scan.moved_kind_after)
                    ),
                ))
            } else if ply == n && scan.mated_after {
                Some(("詰め手", "詰み上がりの一手".to_string()))
            } else if scan.gives_check
                && scan.moved_piece_is_checker
                && is_sliding(scan.moved_kind_after)
                && king_after.is_some_and(|ksq| chebyshev(scan.mv.to, ksq) > 2)
            {
                Some((
                    "遠隔王手",
                    format!(
                        "王手。王手駒（{}）と玉の間には{}マスの間隔がある",
                        sq_to_usi(scan.mv.to),
                        king_after
                            .map(|ksq| chebyshev(scan.mv.to, ksq) - 1)
                            .unwrap_or(0)
                    ),
                ))
            } else if scan.gives_check && scan.moved_kind_after == PieceKind::Horse {
                Some((
                    "進出王手",
                    "王手。龍馬が取らずに進出して王手をかけた".to_string(),
                ))
            } else if final_piece_id.is_some_and(|fid| fid == scan.piece_id_after) && ply < n {
                Some((
                    "詰め駒の事前配置",
                    format!(
                        "この駒は{}手目の詰め手（{}）を指す駒であり、ここで事前に配置された",
                        n,
                        line[n - 1].to_usi()
                    ),
                ))
            } else if scan.gives_check
                && scan.moved_piece_is_checker
                && scan.mv.from.is_some_and(|from| {
                    king_after.is_some_and(|ksq| chebyshev(scan.mv.to, ksq) < chebyshev(from, ksq))
                })
            {
                Some((
                    "寄せの王手",
                    "王手。動かした駒自身が玉に近づいて王手をかけた".to_string(),
                ))
            } else {
                None
            };
            if let Some((name, observation)) = name_obs {
                interp.push(Interpretation {
                    name: name.to_string(),
                    observation,
                });
            }
        } else {
            // Defender ply.
            let defences_available = scans[idx - 1].legal_replies;
            if let Some(class) = inter_class.get(&ply) {
                match class {
                    InterpositionClass::Meaningful => codes.push("R-D4".to_string()),
                    InterpositionClass::Futile => codes.push("R-D3".to_string()),
                    _ => {}
                }
            } else {
                codes.push("R-D2".to_string());
            }
            // R-D1: only with a decided, all-mating alternative
            // record and a complete branch measurement.
            if let Some((detail, pvs)) = defence_by_ply.get(&ply) {
                if let Some(elv) = detail.equal_length {
                    let any_longer = detail
                        .branches
                        .iter()
                        .any(|b| b.total.is_some_and(|t| t > detail.chosen_total));
                    record.plies[idx].facts.equal_length_variations = Some(elv);
                    if detail.futile_interpositions > 0 {
                        record.plies[idx].facts.futile_interpositions =
                            Some(detail.futile_interpositions);
                    }
                    if !any_longer {
                        codes.push("R-D1".to_string());
                        for (alt_mv, pv) in pvs {
                            let mut vline = vec![alt_mv.to_usi()];
                            vline.extend(pv.iter().map(|m| m.to_usi()));
                            record.plies[idx].facts.variations.push(VariationLine {
                                alternative: alt_mv.to_usi(),
                                nominal_plies: detail.chosen_total,
                                line: vline,
                            });
                        }
                    }
                }
            }
            // Interpretation (observation table, defender rules).
            let name_obs: Option<(&str, String)> = if let Some(class) = inter_class.get(&ply) {
                match class {
                    InterpositionClass::Meaningful => Some((
                        "中合",
                        "合駒。対（合駒とその捕獲）を取り除くと手順が成立しないため、公称手数に数える有効な合駒"
                            .to_string(),
                    )),
                    InterpositionClass::Futile => Some((
                        "無駄合",
                        "合駒。対（合駒とその捕獲）を取り除いても手順が成立するため、公称手数に数えない"
                            .to_string(),
                    )),
                    _ => None,
                }
            } else if inter_ids.contains(&scan.moved_piece_id)
                && scan.captured.is_some()
                && defences_available >= 2
            {
                Some((
                    "合駒の捕獲",
                    "前に打った合駒の駒自身が、攻め駒を取って抵抗した".to_string(),
                ))
            } else if let Some(cap_kind) = scan.captured {
                if defences_available < 2 {
                    None
                } else if scan.mv.promote {
                    Some((
                        "捕獲と成り",
                        format!("攻め駒（{}）を取り、成った", kind_name(cap_kind)),
                    ))
                } else {
                    Some(("捕獲", format!("攻め駒（{}）を取った", kind_name(cap_kind))))
                }
            } else {
                None
            };
            if let Some((name, observation)) = name_obs {
                interp.push(Interpretation {
                    name: name.to_string(),
                    observation,
                });
            }
        }
        record.plies[idx].facts.codes = codes;
        record.plies[idx].interpretation = interp;
    }

    // --- Causal claims (verified first, then candidates) ---
    let mut verified: Vec<CausalClaim> = Vec::new();
    let mut candidates: Vec<CausalClaim> = Vec::new();
    let complete = report.outcome == SakuiOutcome::Complete;
    // V1: every attacker move is the unique mating move.
    let attacker_plies: Vec<usize> = (1..=n).filter(|p| p % 2 == 1).collect();
    let all_unique = attacker_plies
        .iter()
        .all(|&p| record.plies[p - 1].facts.codes.iter().any(|c| c == "R-A1"));
    if complete && all_unique {
        verified.push(CausalClaim {
            claim:
                "攻め方の全ての手は、その手番で詰む唯一の王手である（代替手判定が全手番で決定済み）"
                    .to_string(),
            plies: attacker_plies.clone(),
            backing: BackingKind::DeciderComplete,
        });
    }
    // V2: order condition for drops. A drop played at attacker
    // ply i that was already available (and decided non-mating)
    // at an earlier attacker ply j could not be played earlier.
    for &i in &attacker_plies {
        if i < 3 || line[i - 1].drop_kind.is_none() {
            continue;
        }
        let mv = line[i - 1];
        for &j in &attacker_plies {
            if j >= i {
                break;
            }
            let decided_non_mating = record.plies[j - 1]
                .facts
                .alt
                .as_ref()
                .is_some_and(|a| a.decided && a.mating_alternatives == 0);
            if decided_non_mating && checking_moves(&positions[j - 1]).contains(&mv) {
                verified.push(CausalClaim {
                    claim: format!(
                        "{} は{}手目に打っても公称手数内では詰まないことが決定器で確認済みであり、{}手目まで打てない（順序条件）",
                        mv.to_usi(),
                        j,
                        i
                    ),
                    plies: (j + 1..=i).collect(),
                    backing: BackingKind::DeciderComplete,
                });
                break;
            }
        }
    }
    // V3: a meaningful interposition whose piece goes on to
    // capture attacker pieces is the core of the resistance.
    for (ply, class) in &interpositions {
        if *class != InterpositionClass::Meaningful {
            continue;
        }
        let piece = scans[ply - 1].piece_id_after;
        let captures: Vec<usize> = scans
            .iter()
            .filter(|s| {
                s.defender && s.ply > *ply && s.moved_piece_id == piece && s.captured.is_some()
            })
            .map(|s| s.ply)
            .collect();
        if !captures.is_empty() {
            let mut plies = vec![*ply];
            plies.extend(captures.iter().copied());
            let claim = CausalClaim {
                claim: format!(
                    "{}手目の合駒（中合）は、{}に攻め駒を取って抵抗する手順の中核である",
                    ply,
                    captures
                        .iter()
                        .map(|p| format!("{p}手目"))
                        .collect::<Vec<_>>()
                        .join("・")
                ),
                plies,
                backing: if complete {
                    BackingKind::DeciderComplete
                } else {
                    BackingKind::ScanFact
                },
            };
            if complete {
                verified.push(claim);
            } else {
                candidates.push(claim);
            }
        }
    }
    // V4: the nominal length rests on a meaningful interposition
    // (no futile pair in the composed line collapses).
    let (filtered_line, removed_pairs) = filter_pv(board, line);
    let _ = filtered_line;
    for (ply, class) in &interpositions {
        if *class != InterpositionClass::Meaningful {
            continue;
        }
        if removed_pairs == 0 && verify_line_modulo(board, line) {
            if complete {
                verified.push(CausalClaim {
                    claim: format!(
                        "作意の手数が成立するのは、{}手目の合駒が無駄合ではなく中合だからである（合駒の対を畳んでも手数は縮まない）",
                        ply
                    ),
                    plies: vec![*ply],
                    backing: BackingKind::DeciderComplete,
                });
            } else {
                candidates.push(CausalClaim {
                    claim: format!(
                        "{}手目の合駒は中合と分類され、作意手順の対は畳み込みで除去されない（手順全体の決定器検証が未完のため候補）",
                        ply
                    ),
                    plies: vec![*ply],
                    backing: BackingKind::ScanFact,
                });
            }
        }
    }
    // V5: the skeleton of unique defences (full enumeration).
    let unique_defences: Vec<usize> = (1..=n)
        .filter(|p| p % 2 == 0 && scans[p - 2].legal_replies == 1)
        .collect();
    if unique_defences.len() >= 2 {
        verified.push(CausalClaim {
            claim: format!(
                "受けが1通りに限定される手番（{}）が手順の骨格を作る",
                unique_defences
                    .iter()
                    .map(|p| format!("{p}手目"))
                    .collect::<Vec<_>>()
                    .join("・")
            ),
            plies: unique_defences.clone(),
            backing: BackingKind::FullEnumeration,
        });
    }
    // C1: capture -> re-drop chains (candidates).
    let mut chain_claims: Vec<(usize, usize, PieceKind)> = redrop_at
        .iter()
        .map(|(drop_ply, (cap_ply, kind))| (*cap_ply, *drop_ply, *kind))
        .collect();
    chain_claims.sort_by_key(|(cap_ply, drop_ply, _)| (*cap_ply, *drop_ply));
    for (cap_ply, drop_ply, kind) in &chain_claims {
        candidates.push(CausalClaim {
            claim: format!(
                "{}手目に取った{}は、{}手目に再投入される（持駒の因果連鎖）",
                cap_ply,
                kind_name(*kind),
                drop_ply
            ),
            plies: vec![*cap_ply, *drop_ply],
            backing: BackingKind::ScanFact,
        });
    }
    // C2: the core move (a major-piece capture with check, a
    // unique reply, and a later re-drop of the captured kind).
    for scan in &scans {
        if scan.defender {
            continue;
        }
        let Some(cap_kind) = scan.captured else {
            continue;
        };
        if !is_major(cap_kind) || scan.legal_replies != 1 {
            continue;
        }
        let hand_kind = cap_kind.as_hand_kind().map(|hk| hk.to_piece_kind());
        let redropped = hand_kind.is_some_and(|hk| {
            scans
                .iter()
                .any(|s| s.ply > scan.ply && s.mv.drop_kind == Some(hk))
        });
        if redropped {
            candidates.push(CausalClaim {
                claim: format!(
                    "{}手目は大駒（{}）を取る王手で、受けは1通りに限定され、取った{}は後に再投入される（手順の中核手）",
                    scan.ply,
                    kind_name(cap_kind),
                    kind_name(hand_kind.unwrap())
                ),
                plies: vec![scan.ply],
                backing: BackingKind::ScanFact,
            });
        }
    }
    // C3: a purely positional attacker piece (never captures)
    // that the defender's king eventually takes, not on the
    // immediately following ply.
    for scan in &scans {
        if scan.defender || scan.mv.from.is_none() {
            continue;
        }
        let piece = scan.piece_id_after;
        let piece_never_captures = scans
            .iter()
            .filter(|s| s.piece_id_after == piece || s.moved_piece_id == piece)
            .all(|s| s.captured.is_none());
        if !piece_never_captures {
            continue;
        }
        for later in &scans {
            if later.defender
                && later.ply > scan.ply + 1
                && later.captured_piece_id == Some(piece)
                && later.moved_kind_after == PieceKind::King
            {
                candidates.push(CausalClaim {
                    claim: format!(
                        "{}手目に進めた{}はその後動かず、{}手目に玉に取られた",
                        scan.ply,
                        kind_name(scan.moved_kind_after),
                        later.ply
                    ),
                    plies: vec![scan.ply, later.ply],
                    backing: BackingKind::ScanFact,
                });
            }
        }
    }
    let verified_claims = verified.len();
    let candidate_claims = candidates.len();
    verified.extend(candidates);
    record.causal_claims = verified;

    // Line-level undecided item: attacker-move necessity as a
    // whole is unverified while any attacker ply is undecided.
    if report.outcome == SakuiOutcome::Unknown {
        let any_attacker_undecided = attacker_plies.iter().any(|&p| {
            record.plies[p - 1]
                .facts
                .alt
                .as_ref()
                .is_some_and(|a| !a.decided)
        });
        if any_attacker_undecided {
            record.undecided.push(UndecidedItem {
                ply: None,
                scope: "move_necessity".to_string(),
                detail: "attacker-move necessity for the line as a whole (absence of \
                         equal-length alternative lines) is unverified: some attacker \
                         plies have undecided alternative checks"
                    .to_string(),
            });
        }
    }

    record.structure = crate::structure::try_analyze_structure(board, line);

    let details = GenDetails {
        scans,
        interpositions,
        defences,
        discrepancies,
        verified_claims,
        candidate_claims,
    };
    (record, details)
}
