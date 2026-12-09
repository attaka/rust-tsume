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
use std::time::Instant;

use crate::analysis::{
    AnalysisRecord, BackingKind, CausalClaim, Interpretation, UndecidedItem, VariationLine,
};
use crate::analysis_mode::{
    aggregate_work_completeness, verify_sound_pruning_proof, AnalysisMode, AnalysisRecordV2,
    BranchJudgment, BranchProposition, BudgetResource, BudgetUsage, CacheAssumptions,
    CacheBoardKey, CheckItemJudgment, CheckItemKind, CheckScope, ComposedLengthBounds, DefectKind,
    EvidenceArtifact, EvidenceKind, EvidenceRef, FastAnalysisConfig, FastExactBranchPolicy,
    FastSessionCache, ModeConfig, OmissionKind, ProofCache, ProofCacheKey, ProofCacheProposition,
    PropositionVerdict, ProvenanceStamp, RecordedAnalysisMode, RigorousAnalysisConfig,
    SearchIncompleteCause, SoundPruningProof, StructuredUndecidedItem, UndeterminedInfo,
    UndeterminedReason, ANALYSIS_SCHEMA_VERSION_V2,
};
use crate::board::{file_of, rank_of, sq_to_usi, Board, Move, Square};
use crate::control::Control;
use crate::convention::{ConventionRuleset, SameLengthSurplusPolicy, VariableLengthPolicy};
use crate::movegen::{
    attackers_of, checking_moves, evasion_moves, in_check, is_mated, legal_moves,
};
use crate::mudaai::{filter_pv, is_interposition, is_mate_modulo, verify_line_modulo};
use crate::piece::{Color, PieceKind};
use crate::proof::{build_proof_dag_for_with_control, verify_proof_dag_covering};
use crate::sakui::{
    verify_sakui_budgeted, verify_sakui_detailed, AltBudgetPlan, AltDiscrepancy, DetailedCertKind,
    DetailedSakuiOptions, SakuiOutcome, Verdict,
};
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
struct ExactBranchOutcome {
    value: Option<(usize, Vec<Move>)>,
    leaves_used: u64,
    nodes_used: u64,
    aborted_by: Option<BudgetResource>,
}

fn measure_branch_exact_budgeted(
    attacker_pos: &Board,
    atk_mv: Move,
    alt: Move,
    raw_cap: usize,
    leaf_budget: u64,
    node_budget: u64,
) -> ExactBranchOutcome {
    struct Search<'a> {
        attacker_pos: &'a Board,
        atk_mv: Move,
        raw_cap: usize,
        leaves: u64,
        nodes: u64,
        aborted_by: Option<BudgetResource>,
        /// Set when an attacker move stayed unresolved inside the
        /// cap while its node still produced a value.
        subset_min: bool,
    }
    impl Search<'_> {
        /// Value of a completed path (`[alt, ...]`) as the composed
        /// length from the attacker node, if the composed line
        /// verifies as a modulo mate line.
        fn leaf(&mut self, path: &[Move]) -> Option<(usize, Vec<Move>)> {
            if self.leaves == 0 {
                self.aborted_by = Some(BudgetResource::ExactBranchLeaves);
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
            if self.aborted_by.is_some() || path.len() >= self.raw_cap {
                return None;
            }
            if self.nodes == 0 {
                self.aborted_by = Some(BudgetResource::ExactBranchNodes);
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
                            if self.aborted_by.is_some() {
                                break;
                            }
                        }
                        if all && self.aborted_by.is_none() {
                            worst
                        } else {
                            None
                        }
                    }
                } else {
                    None
                };
                path.pop();
                if self.aborted_by.is_some() {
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
        leaves: leaf_budget,
        nodes: node_budget,
        aborted_by: None,
        subset_min: false,
    };
    // The branch floor: 1 only when some checking move from the
    // child makes the composed three-move line filter to a
    // single composed ply (the interposition pair collapsing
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
    let mut cap = 2;
    loop {
        search.raw_cap = cap;
        search.subset_min = false;
        let mut path = vec![alt];
        let result = search.attacker(&child, &mut path);
        let leaves_used = leaf_budget.saturating_sub(search.leaves);
        let nodes_used = node_budget.saturating_sub(search.nodes);
        if let Some(aborted_by) = search.aborted_by {
            return ExactBranchOutcome {
                value: None,
                leaves_used,
                nodes_used,
                aborted_by: Some(aborted_by),
            };
        }
        if let Some((v, _)) = &result {
            if !search.subset_min || *v == floor {
                return ExactBranchOutcome {
                    value: result,
                    leaves_used,
                    nodes_used,
                    aborted_by: None,
                };
            }
        }
        if cap >= raw_cap {
            return ExactBranchOutcome {
                value: None,
                leaves_used,
                nodes_used,
                aborted_by: None,
            };
        }
        cap = (cap + 2).min(raw_cap);
    }
}

fn measure_branch_exact(
    attacker_pos: &Board,
    atk_mv: Move,
    alt: Move,
    raw_cap: usize,
) -> Option<(usize, Vec<Move>)> {
    measure_branch_exact_budgeted(
        attacker_pos,
        atk_mv,
        alt,
        raw_cap,
        EXACT_BRANCH_LEAF_BUDGET,
        EXACT_BRANCH_NODE_BUDGET,
    )
    .value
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

/// Generate a full v1 analysis record for `line` from `board`.
///
/// Deprecated in favour of [`analyze_composed_line_rigorous`] and
/// [`analyze_composed_line_fast`] (which require an explicit [`AnalysisMode`]
/// and emit schema v2). Internally keeps the rigorous contract (never
/// silently downgrades to `Fast`).
#[deprecated(
    note = "use analyze_composed_line_rigorous or analyze_composed_line_fast with explicit AnalysisMode"
)]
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
    let n = line.len();

    let (inter_class, interpositions) =
        classify_all_interpositions(board, line, &positions, &scans);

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

    let (verified_claims, candidate_claims) = populate_ply_analysis_and_claims(
        board,
        line,
        &positions,
        &scans,
        attacker,
        n,
        &inter_class,
        &interpositions,
        &defence_by_ply,
        report.outcome == SakuiOutcome::Complete,
        &mut record.plies,
        &mut record.causal_claims,
    );

    // Line-level undecided item: attacker-move necessity as a
    // whole is unverified while any attacker ply is undecided.
    if report.outcome == SakuiOutcome::Unknown {
        let any_attacker_undecided = (1..=n).filter(|p| p % 2 == 1).any(|p| {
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

fn classify_all_interpositions(
    board: &Board,
    line: &[Move],
    positions: &[Board],
    scans: &[PlyScan],
) -> (
    HashMap<usize, InterpositionClass>,
    Vec<(usize, InterpositionClass)>,
) {
    let mut inter_class: HashMap<usize, InterpositionClass> = HashMap::new();
    let mut interpositions: Vec<(usize, InterpositionClass)> = Vec::new();
    for (idx, &mv) in line.iter().enumerate() {
        let ply = idx + 1;
        if ply % 2 == 0 && is_interposition(&positions[idx], mv) {
            let class = classify_interposition_in_line(board, line, scans, ply);
            inter_class.insert(ply, class);
            interpositions.push((ply, class));
        }
    }
    (inter_class, interpositions)
}

#[allow(clippy::too_many_arguments)]
fn populate_ply_analysis_and_claims(
    board: &Board,
    line: &[Move],
    positions: &[Board],
    scans: &[PlyScan],
    attacker: Color,
    n: usize,
    inter_class: &HashMap<usize, InterpositionClass>,
    interpositions: &[(usize, InterpositionClass)],
    defence_by_ply: &HashMap<usize, DefenceMeasurement>,
    complete: bool,
    plies_out: &mut [crate::analysis::PlyAnalysis],
    claims_out: &mut Vec<CausalClaim>,
) -> (usize, usize) {
    let defender = attacker.opp();
    let inter_ids: Vec<u32> = interpositions
        .iter()
        .map(|(ply, _)| scans[ply - 1].piece_id_after)
        .collect();

    // --- Attacker hand ledger: capture -> re-drop chains ---
    let mut initial_hand = *board.hand(attacker);
    let mut captured_queue: Vec<(PieceKind, usize)> = Vec::new();
    let mut redrop_at: HashMap<usize, (usize, PieceKind)> = HashMap::new();
    for scan in scans {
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

    let final_piece_id = scans.last().map(|s| s.piece_id_after);

    for (idx, scan) in scans.iter().enumerate() {
        let ply = idx + 1;
        let pos_after = &positions[idx + 1];
        let mut codes: Vec<String> = Vec::new();
        let mut interp: Vec<Interpretation> = Vec::new();
        if !scan.defender {
            if let Some(alt) = &plies_out[idx].facts.alt {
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
            if let Some((detail, pvs)) = defence_by_ply.get(&ply) {
                if let Some(elv) = detail.equal_length {
                    let any_longer = detail
                        .branches
                        .iter()
                        .any(|b| b.total.is_some_and(|t| t > detail.chosen_total));
                    plies_out[idx].facts.equal_length_variations = Some(elv);
                    if detail.futile_interpositions > 0 {
                        plies_out[idx].facts.futile_interpositions =
                            Some(detail.futile_interpositions);
                    }
                    if !any_longer {
                        codes.push("R-D1".to_string());
                        for (alt_mv, pv) in pvs {
                            let mut vline = vec![alt_mv.to_usi()];
                            vline.extend(pv.iter().map(|m| m.to_usi()));
                            plies_out[idx].facts.variations.push(VariationLine {
                                alternative: alt_mv.to_usi(),
                                nominal_plies: detail.chosen_total,
                                line: vline,
                            });
                        }
                    }
                }
            }
            let name_obs: Option<(&str, String)> = if let Some(class) = inter_class.get(&ply) {
                match class {
                    InterpositionClass::Meaningful => Some((
                        "中合",
                        "合駒。対（合駒とその捕獲）を取り除くと手順が成立しないため、作意手数に数える有効な合駒"
                            .to_string(),
                    )),
                    InterpositionClass::Futile => Some((
                        "無駄合",
                        "合駒。対（合駒とその捕獲）を取り除いても手順が成立するため、作意手数に数えない"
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
        plies_out[idx].facts.codes = codes;
        plies_out[idx].interpretation = interp;
    }

    let mut verified: Vec<CausalClaim> = Vec::new();
    let mut candidates: Vec<CausalClaim> = Vec::new();
    let attacker_plies: Vec<usize> = (1..=n).filter(|p| p % 2 == 1).collect();
    let all_unique = attacker_plies
        .iter()
        .all(|&p| plies_out[p - 1].facts.codes.iter().any(|c| c == "R-A1"));
    if complete && all_unique {
        verified.push(CausalClaim {
            claim:
                "攻め方の全ての手は、その手番で詰む唯一の王手である（代替手判定が全手番で決定済み）"
                    .to_string(),
            plies: attacker_plies.clone(),
            backing: BackingKind::DeciderComplete,
        });
    }
    for &i in &attacker_plies {
        if i < 3 || line[i - 1].drop_kind.is_none() {
            continue;
        }
        let mv = line[i - 1];
        for &j in &attacker_plies {
            if j >= i {
                break;
            }
            let decided_non_mating = plies_out[j - 1]
                .facts
                .alt
                .as_ref()
                .is_some_and(|a| a.decided && a.mating_alternatives == 0);
            if decided_non_mating && checking_moves(&positions[j - 1]).contains(&mv) {
                verified.push(CausalClaim {
                    claim: format!(
                        "{} は{}手目に打っても無駄合除外基準の残り手数内では詰まないことが決定器で確認済みであり、{}手目まで打てない（順序条件）",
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
    for (ply, class) in interpositions {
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
    let (filtered_line, removed_pairs) = filter_pv(board, line);
    let _ = filtered_line;
    for (ply, class) in interpositions {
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
            plies: unique_defences,
            backing: BackingKind::FullEnumeration,
        });
    }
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
    for scan in scans {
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
    for scan in scans {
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
        for later in scans {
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
    *claims_out = verified;
    (verified_claims, candidate_claims)
}

/// Output of the mode-separated analysis pipeline (schema v2).
#[derive(Debug, Clone)]
pub struct AnalysisRunResult {
    pub record: AnalysisRecordV2,
    pub details: GenDetails,
}

/// Unified mode-separated entrypoint: callers must explicitly provide
/// [`ModeConfig::Fast`] or [`ModeConfig::Rigorous`] (never silently falls back).
pub fn analyze_composed_line(
    board: &Board,
    line: &[Move],
    work_id: &str,
    ruleset: &ConventionRuleset,
    config: &ModeConfig,
    proof_cache: Option<&mut ProofCache>,
) -> AnalysisRunResult {
    match config {
        ModeConfig::Fast(cfg) => {
            analyze_composed_line_fast(board, line, work_id, ruleset, cfg, proof_cache, None)
        }
        ModeConfig::Rigorous(cfg) => {
            analyze_composed_line_rigorous(board, line, work_id, ruleset, cfg, proof_cache)
        }
    }
}

/// Rigorous analysis entrypoint: prohibits early termination without a
/// mathematical necessity proof (`SoundPruningProof`), never degrades to `Fast`,
/// and claims completeness only when every required check is confirmed.
pub fn analyze_composed_line_rigorous(
    board: &Board,
    line: &[Move],
    work_id: &str,
    ruleset: &ConventionRuleset,
    config: &RigorousAnalysisConfig,
    proof_cache: Option<&mut ProofCache>,
) -> AnalysisRunResult {
    analyze_composed_line_impl(
        board,
        line,
        work_id,
        ruleset,
        AnalysisMode::Rigorous,
        &config.alt_plan,
        config.branch_node_limit,
        config.branch_slack,
        None,
        config.exact_branch_leaf_budget,
        config.exact_branch_node_budget,
        config.enable_sound_pruning,
        config.verify_pruning_independently,
        false,
        config.time_limit_ms,
        proof_cache,
        None,
    )
}

/// Fast analysis entrypoint: permits early termination of fruitless exact
/// enumerations, records omitted checks explicitly, and never claims
/// completeness (`completeness_claimable == false`).
pub fn analyze_composed_line_fast(
    board: &Board,
    line: &[Move],
    work_id: &str,
    ruleset: &ConventionRuleset,
    config: &FastAnalysisConfig,
    proof_cache: Option<&mut ProofCache>,
    fast_cache: Option<&mut FastSessionCache>,
) -> AnalysisRunResult {
    analyze_composed_line_impl(
        board,
        line,
        work_id,
        ruleset,
        AnalysisMode::Fast,
        &config.alt_plan,
        config.branch_node_limit,
        config.branch_slack,
        Some(config.exact_branch_policy),
        0,
        0,
        false,
        false,
        config.stop_on_first_defect,
        config.time_limit_ms,
        proof_cache,
        fast_cache,
    )
}

#[allow(clippy::too_many_arguments)]
fn analyze_composed_line_impl(
    board: &Board,
    line: &[Move],
    work_id: &str,
    ruleset: &ConventionRuleset,
    mode: AnalysisMode,
    alt_plan: &AltBudgetPlan,
    branch_node_limit: u64,
    branch_slack: usize,
    fast_exact_policy: Option<FastExactBranchPolicy>,
    exact_leaf_budget: u64,
    exact_node_budget: u64,
    enable_sound_pruning: bool,
    verify_pruning_independently: bool,
    stop_on_first_defect: bool,
    time_limit_ms: Option<u64>,
    mut proof_cache: Option<&mut ProofCache>,
    fast_cache: Option<&mut FastSessionCache>,
) -> AnalysisRunResult {
    let started = Instant::now();
    let deadline = time_limit_ms.map(|ms| started + std::time::Duration::from_millis(ms));
    let provenance = ProvenanceStamp::current(ruleset);
    let assumptions = CacheAssumptions::from_ruleset(ruleset);
    let mut total_usage = BudgetUsage::default();
    let mut check_items: Vec<CheckItemJudgment> = Vec::new();
    let mut extra_undetermined: Vec<StructuredUndecidedItem> = Vec::new();

    // --- Step 1a: ValidInit ---
    let valid_init_item = match board.validate_init(board.turn) {
        Ok(()) => {
            let ev = EvidenceRef {
                kind: EvidenceKind::DeterministicEnumeration,
                independently_verified: true,
                artifact: EvidenceArtifact::DeciderSummary {
                    ply: None,
                    checked_count: 1,
                    decider_mode: "valid_init".to_string(),
                },
                provenance: provenance.clone(),
            };
            CheckItemJudgment {
                kind: CheckItemKind::ValidInit,
                scope: CheckScope::Work,
                required_for_completeness: true,
                detection: PropositionVerdict::ConfirmedAbsent {
                    evidence: ev.clone(),
                },
                defect_verdict: Some(PropositionVerdict::ConfirmedAbsent { evidence: ev }),
                branch_judgments: Vec::new(),
            }
        }
        Err(err) => {
            let ev = EvidenceRef {
                kind: EvidenceKind::DeterministicEnumeration,
                independently_verified: true,
                artifact: EvidenceArtifact::Counterexample {
                    defect: DefectKind::InvalidInit,
                    ply: None,
                    mv_usi: None,
                    witness_line_usi: None,
                    composed_bound: None,
                },
                provenance: provenance.clone(),
            };
            let _ = err;
            CheckItemJudgment {
                kind: CheckItemKind::ValidInit,
                scope: CheckScope::Work,
                required_for_completeness: true,
                detection: PropositionVerdict::ConfirmedPresent {
                    evidence: ev.clone(),
                },
                defect_verdict: Some(PropositionVerdict::ConfirmedPresent { evidence: ev }),
                branch_judgments: Vec::new(),
            }
        }
    };
    check_items.push(valid_init_item);

    // --- Step 2: Detailed alternative verification ---
    let remaining_ms =
        deadline.map(|d| d.saturating_duration_since(Instant::now()).as_millis() as u64);
    let detailed = verify_sakui_detailed(
        board,
        line,
        alt_plan,
        ruleset,
        DetailedSakuiOptions {
            stop_on_first_defect: mode == AnalysisMode::Fast && stop_on_first_defect,
            time_limit_ms: remaining_ms,
            prefer_independent_cert: mode == AnalysisMode::Rigorous,
        },
        proof_cache.as_deref_mut(),
        fast_cache,
    );
    let report = &detailed.budgeted;
    let mut v1_record = AnalysisRecord::from_budgeted(work_id, line, report);

    // Record ComposedLineValidity item.
    let line_usi: Vec<String> = line.iter().map(|m| m.to_usi()).collect();
    let line_validity_item = if report.line_valid {
        let ev = EvidenceRef {
            kind: EvidenceKind::VerifiedWitnessLine,
            independently_verified: true,
            artifact: EvidenceArtifact::WitnessLine {
                ply: 1,
                alternative: None,
                line_usi: line_usi.clone(),
                composed_plies: filter_pv(board, line).0.len(),
            },
            provenance: provenance.clone(),
        };
        CheckItemJudgment {
            kind: CheckItemKind::ComposedLineValidity,
            scope: CheckScope::Work,
            required_for_completeness: true,
            detection: PropositionVerdict::ConfirmedAbsent {
                evidence: ev.clone(),
            },
            defect_verdict: Some(PropositionVerdict::ConfirmedAbsent { evidence: ev }),
            branch_judgments: Vec::new(),
        }
    } else if detailed.line_timed_out {
        let info = UndeterminedInfo {
            reason: UndeterminedReason::TimeLimitReached {
                limit_ms: time_limit_ms.unwrap_or(0),
                elapsed_ms: detailed.elapsed_ms,
            },
            partial_lower_bound: None,
            partial_upper_bound: None,
            detail: "composed line verification reached time limit".to_string(),
        };
        CheckItemJudgment {
            kind: CheckItemKind::ComposedLineValidity,
            scope: CheckScope::Work,
            required_for_completeness: true,
            detection: PropositionVerdict::Undetermined(info.clone()),
            defect_verdict: Some(PropositionVerdict::Undetermined(info)),
            branch_judgments: Vec::new(),
        }
    } else if report.outcome == SakuiOutcome::Incomplete {
        let ev = EvidenceRef {
            kind: EvidenceKind::VerifiedWitnessLine,
            independently_verified: true,
            artifact: EvidenceArtifact::Counterexample {
                defect: DefectKind::InvalidComposedLine,
                ply: None,
                mv_usi: None,
                witness_line_usi: Some(line_usi.clone()),
                composed_bound: None,
            },
            provenance: provenance.clone(),
        };
        CheckItemJudgment {
            kind: CheckItemKind::ComposedLineValidity,
            scope: CheckScope::Work,
            required_for_completeness: true,
            detection: PropositionVerdict::ConfirmedPresent {
                evidence: ev.clone(),
            },
            defect_verdict: Some(PropositionVerdict::ConfirmedPresent { evidence: ev }),
            branch_judgments: Vec::new(),
        }
    } else {
        let info = UndeterminedInfo {
            reason: UndeterminedReason::SearchIncomplete {
                cause: SearchIncompleteCause::ModuloCheckExhausted,
            },
            partial_lower_bound: None,
            partial_upper_bound: None,
            detail: "composed line verification did not complete".to_string(),
        };
        CheckItemJudgment {
            kind: CheckItemKind::ComposedLineValidity,
            scope: CheckScope::Work,
            required_for_completeness: true,
            detection: PropositionVerdict::Undetermined(info.clone()),
            defect_verdict: Some(PropositionVerdict::Undetermined(info)),
            branch_judgments: Vec::new(),
        }
    };
    check_items.push(line_validity_item);

    // Map per-ply alternative results to CheckItemJudgments + BranchJudgments.
    let mut defender_alt_decided: HashMap<(usize, Move), (Verdict, Option<DetailedCertKind>)> =
        HashMap::new();
    let mut attacker_all_unique_and_verified = report.line_valid;

    if !report.line_valid {
        attacker_all_unique_and_verified = false;
        extra_undetermined.push(StructuredUndecidedItem {
            ply: None,
            alternative_usi: None,
            scope: "line_verification".to_string(),
            reason: UndeterminedReason::EnumerationOmitted {
                omission_kind: OmissionKind::SkippedDueToLineStatus,
            },
            partial_lower_bound: None,
            partial_upper_bound: None,
            detail: "per-ply alternative checks skipped because composed line did not verify"
                .to_string(),
            blocks_completeness: true,
        });
    } else {
        for dply in &detailed.detailed_plies {
            let ply = dply.ply;
            let ply_rec = report.plies.iter().find(|r| r.ply == ply);
            let fast_budget = ply_rec.map_or(0, |r| r.fast_budget);
            let decider_pool = ply_rec.map_or(0, |r| r.decider_pool);

            let mut branch_judgments = Vec::with_capacity(dply.alts.len());
            let mut all_cert_verified = true;
            let mut defect_alt: Option<(Move, EvidenceRef)> = None;
            let mut first_unknown_info: Option<UndeterminedInfo> = None;

            for alt in &dply.alts {
                total_usage.fast_nodes_used =
                    total_usage.fast_nodes_used.saturating_add(alt.fast_nodes);
                total_usage.decider_nodes_used = total_usage
                    .decider_nodes_used
                    .saturating_add(alt.decider_nodes);
                if dply.defender {
                    defender_alt_decided.insert((ply, alt.mv), (alt.verdict, alt.cert_kind));
                }

                let prop = if dply.defender {
                    BranchProposition::DefenderAltExceedsOrEscapes {
                        chosen_total: dply.remaining_after + 1,
                    }
                } else {
                    BranchProposition::AttackerAltMatesWithin {
                        nominal_remaining: dply.remaining_after,
                    }
                };

                let alt_usage = BudgetUsage {
                    fast_nodes_used: alt.fast_nodes,
                    decider_nodes_used: alt.decider_nodes,
                    ..BudgetUsage::default()
                };

                let make_ev = |is_defect: bool| -> EvidenceRef {
                    if let Some(ref cached) = alt.cached_evidence {
                        if !is_defect {
                            return cached.clone();
                        }
                    }
                    if is_defect {
                        let dk = if dply.defender {
                            DefectKind::DefenderEscapeOrLonger
                        } else {
                            DefectKind::SideSolution
                        };
                        EvidenceRef {
                            kind: match alt.cert_kind {
                                Some(DetailedCertKind::CoveringProofDag { .. }) => {
                                    EvidenceKind::CoveringProofDag
                                }
                                Some(DetailedCertKind::UnboundedDisproof { .. }) => {
                                    EvidenceKind::UnboundedDisproofCert
                                }
                                Some(DetailedCertKind::ImmediateCheckmate) => {
                                    EvidenceKind::DeterministicEnumeration
                                }
                                None => EvidenceKind::OperationalDeciderComplete,
                            },
                            independently_verified: alt.cert_kind.is_some(),
                            artifact: EvidenceArtifact::Counterexample {
                                defect: dk,
                                ply: Some(ply),
                                mv_usi: Some(alt.mv.to_usi()),
                                witness_line_usi: None,
                                composed_bound: Some(dply.remaining_after),
                            },
                            provenance: provenance.clone(),
                        }
                    } else {
                        match alt.cert_kind {
                            Some(DetailedCertKind::CoveringProofDag { nodes, bound }) => {
                                EvidenceRef {
                                    kind: EvidenceKind::CoveringProofDag,
                                    independently_verified: true,
                                    artifact: EvidenceArtifact::Certificate {
                                        cert_id: format!(
                                            "covering_proof_dag:p{}:{}",
                                            ply,
                                            alt.mv.to_usi()
                                        ),
                                        node_count: nodes.max(1),
                                        proven_bound_strict: Some(bound),
                                    },
                                    provenance: provenance.clone(),
                                }
                            }
                            Some(DetailedCertKind::UnboundedDisproof { nodes }) => EvidenceRef {
                                kind: EvidenceKind::UnboundedDisproofCert,
                                independently_verified: true,
                                artifact: EvidenceArtifact::Certificate {
                                    cert_id: format!(
                                        "unbounded_disproof:p{}:{}",
                                        ply,
                                        alt.mv.to_usi()
                                    ),
                                    node_count: nodes.max(1),
                                    proven_bound_strict: None,
                                },
                                provenance: provenance.clone(),
                            },
                            Some(DetailedCertKind::ImmediateCheckmate) => EvidenceRef {
                                kind: EvidenceKind::DeterministicEnumeration,
                                independently_verified: true,
                                artifact: EvidenceArtifact::DeciderSummary {
                                    ply: Some(ply),
                                    checked_count: 1,
                                    decider_mode: "immediate_checkmate".to_string(),
                                },
                                provenance: provenance.clone(),
                            },
                            None => EvidenceRef {
                                kind: EvidenceKind::OperationalDeciderComplete,
                                independently_verified: false,
                                artifact: EvidenceArtifact::DeciderSummary {
                                    ply: Some(ply),
                                    checked_count: 1,
                                    decider_mode: alt_plan.cascade.mode.as_str().to_string(),
                                },
                                provenance: provenance.clone(),
                            },
                        }
                    }
                };

                let verdict = match alt.verdict {
                    Verdict::Yes => {
                        if dply.defender {
                            let ev = make_ev(false);
                            if !ev.independently_verified {
                                all_cert_verified = false;
                            }
                            PropositionVerdict::ConfirmedAbsent { evidence: ev }
                        } else {
                            let ev = make_ev(true);
                            if defect_alt.is_none() {
                                defect_alt = Some((alt.mv, ev.clone()));
                            }
                            PropositionVerdict::ConfirmedPresent { evidence: ev }
                        }
                    }
                    Verdict::No => {
                        if dply.defender {
                            let ev = make_ev(true);
                            if defect_alt.is_none() {
                                defect_alt = Some((alt.mv, ev.clone()));
                            }
                            PropositionVerdict::ConfirmedPresent { evidence: ev }
                        } else {
                            let ev = make_ev(false);
                            if !ev.independently_verified {
                                all_cert_verified = false;
                            }
                            PropositionVerdict::ConfirmedAbsent { evidence: ev }
                        }
                    }
                    Verdict::Unknown => {
                        all_cert_verified = false;
                        let reason = if alt.omitted {
                            UndeterminedReason::EnumerationOmitted {
                                omission_kind: OmissionKind::StoppedAfterProvenDefect,
                            }
                        } else if alt.timed_out {
                            UndeterminedReason::TimeLimitReached {
                                limit_ms: time_limit_ms.unwrap_or(0),
                                elapsed_ms: started.elapsed().as_millis() as u64,
                            }
                        } else {
                            UndeterminedReason::BudgetExhausted {
                                resource: if decider_pool == 0 && fast_budget == 0 {
                                    BudgetResource::FastNodes
                                } else {
                                    BudgetResource::DeciderPoolNodes
                                },
                                limit: fast_budget.saturating_add(decider_pool),
                                used: alt.fast_nodes.saturating_add(alt.decider_nodes),
                            }
                        };
                        let info = UndeterminedInfo {
                            reason,
                            partial_lower_bound: None,
                            partial_upper_bound: None,
                            detail: format!(
                                "alternative {} at ply {} remained undecided",
                                alt.mv.to_usi(),
                                ply
                            ),
                        };
                        if first_unknown_info.is_none() {
                            first_unknown_info = Some(info.clone());
                        }
                        PropositionVerdict::Undetermined(info)
                    }
                };

                branch_judgments.push(BranchJudgment {
                    ply,
                    defender: dply.defender,
                    alternative_usi: alt.mv.to_usi(),
                    proposition: prop,
                    verdict,
                    composed_length_bounds: ComposedLengthBounds::default(),
                    usage: alt_usage,
                });
            }

            let kind = if dply.defender {
                CheckItemKind::DefenderCompleteness
            } else {
                CheckItemKind::AttackerUniqueness
            };

            let item_verdict = if let Some((_, ev)) = defect_alt {
                if !dply.defender {
                    attacker_all_unique_and_verified = false;
                }
                PropositionVerdict::ConfirmedPresent { evidence: ev }
            } else if let Some(info) = first_unknown_info {
                if !dply.defender {
                    attacker_all_unique_and_verified = false;
                }
                PropositionVerdict::Undetermined(info)
            } else if dply.alts.is_empty() {
                let ev = EvidenceRef {
                    kind: EvidenceKind::DeterministicEnumeration,
                    independently_verified: true,
                    artifact: EvidenceArtifact::DeciderSummary {
                        ply: Some(ply),
                        checked_count: 0,
                        decider_mode: "zero_alternatives".to_string(),
                    },
                    provenance: provenance.clone(),
                };
                PropositionVerdict::ConfirmedAbsent { evidence: ev }
            } else {
                let ev = EvidenceRef {
                    kind: if all_cert_verified {
                        if dply.defender {
                            EvidenceKind::CoveringProofDag
                        } else {
                            EvidenceKind::UnboundedDisproofCert
                        }
                    } else {
                        EvidenceKind::OperationalDeciderComplete
                    },
                    independently_verified: all_cert_verified,
                    artifact: EvidenceArtifact::DeciderSummary {
                        ply: Some(ply),
                        checked_count: dply.alts.len(),
                        decider_mode: alt_plan.cascade.mode.as_str().to_string(),
                    },
                    provenance: provenance.clone(),
                };
                PropositionVerdict::ConfirmedAbsent { evidence: ev }
            };

            check_items.push(CheckItemJudgment {
                kind,
                scope: CheckScope::Ply(ply),
                required_for_completeness: true,
                detection: item_verdict.clone(),
                defect_verdict: Some(item_verdict),
                branch_judgments,
            });
        }
    }

    // --- Scan + Interpositions ---
    let mut discrepancies: Vec<(usize, AltDiscrepancy)> = Vec::new();
    for r in &report.plies {
        for d in &r.discrepancies {
            discrepancies.push((r.ply, *d));
        }
    }
    let positions = if report.line_valid {
        line_positions(board, line)
    } else {
        Vec::new()
    };
    let scans = if report.line_valid {
        scan_line(board, line)
    } else {
        Vec::new()
    };
    let (inter_class, interpositions) = if report.line_valid {
        classify_all_interpositions(board, line, &positions, &scans)
    } else {
        (HashMap::new(), Vec::new())
    };

    // --- Step 3: Defence-branch measurements with mode separation ---
    let mut defences: Vec<DefenceDetail> = Vec::new();
    let mut defence_by_ply: HashMap<usize, DefenceMeasurement> = HashMap::new();
    let mut all_defender_equal_length_absent = report.line_valid;

    if report.line_valid {
        for (idx, _) in line.iter().enumerate() {
            let ply = idx + 1;
            if ply % 2 != 0 {
                continue;
            }
            let alt_summary = v1_record.plies[idx].facts.alt.clone();
            let Some(alt_summary) = alt_summary else {
                all_defender_equal_length_absent = false;
                continue;
            };
            if !alt_summary.decided
                || alt_summary.alternatives == 0
                || alt_summary.mating_alternatives != alt_summary.alternatives
            {
                if alt_summary.alternatives > 0 {
                    all_defender_equal_length_absent = false;
                }
                continue;
            }

            let suffix = &line[idx - 1..];
            let attacker_pos = &positions[idx - 1];
            let atk_mv = suffix[0];
            let chosen = suffix[1];
            let def_pos = attacker_pos.apply(atk_mv);
            let (filtered, _) = filter_pv(attacker_pos, suffix);
            let chosen_total = filtered.len() - 1;
            let (real, inters) = evasion_moves(&def_pos);

            let mut detail_branches = Vec::new();
            let mut equal_pvs: Vec<(Move, Vec<Move>)> = Vec::new();
            let mut all_mate = true;
            let mut elv = 0usize;
            let mut futile_count = 0usize;
            let mut equal_branch_judgments: Vec<BranchJudgment> = Vec::new();
            let mut measurement_branch_judgments: Vec<BranchJudgment> = Vec::new();
            let mut saw_any_equal_present = false;
            let mut saw_any_equal_undetermined = false;
            let mut ply_equal_all_indep = true;

            for a in real.iter().chain(inters.iter()) {
                if *a == chosen {
                    continue;
                }
                let child = def_pos.apply(*a);
                let decider_verdict = defender_alt_decided.get(&(ply, *a)).map(|(v, _)| *v);
                let mut branch_usage = BudgetUsage::default();
                let attacker_board_key = CacheBoardKey::from_board(attacker_pos);
                let exact_cache_key = ProofCacheKey {
                    board_key: attacker_board_key,
                    proposition: ProofCacheProposition::DefenceBranchExactComposedLength {
                        atk_mv_usi: atk_mv.to_usi(),
                        alt_mv_usi: a.to_usi(),
                    },
                    assumptions: assumptions.clone(),
                };
                let ub_cache_key = ProofCacheKey {
                    board_key: attacker_board_key,
                    proposition: ProofCacheProposition::DefenceBranchUpperBound {
                        atk_mv_usi: atk_mv.to_usi(),
                        alt_mv_usi: a.to_usi(),
                    },
                    assumptions: assumptions.clone(),
                };

                // Check ProofCache for an existing exact length.
                let cached_exact = proof_cache.as_deref_mut().and_then(|pc| {
                    pc.get_exact_length(
                        &exact_cache_key,
                        Some(&ub_cache_key),
                        provenance.tool_commit.as_str(),
                    )
                });

                if let Some((total, witness_usi, ev)) = cached_exact {
                    let pv: Vec<Move> = witness_usi
                        .iter()
                        .skip(1)
                        .filter_map(|s| Move::from_usi(s))
                        .collect();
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
                    detail_branches.push(BranchDetail {
                        alternative: a.to_usi(),
                        outcome: "mate".to_string(),
                        total: Some(total),
                        method: "exact".to_string(),
                        is_futile_interposition: is_futile,
                    });
                    let eq_verdict = if !is_futile && total == chosen_total {
                        saw_any_equal_present = true;
                        PropositionVerdict::ConfirmedPresent {
                            evidence: ev.clone(),
                        }
                    } else {
                        if !ev.independently_verified {
                            ply_equal_all_indep = false;
                        }
                        PropositionVerdict::ConfirmedAbsent {
                            evidence: ev.clone(),
                        }
                    };
                    equal_branch_judgments.push(BranchJudgment {
                        ply,
                        defender: true,
                        alternative_usi: a.to_usi(),
                        proposition: BranchProposition::DefenderAltEqualLength { chosen_total },
                        verdict: eq_verdict,
                        composed_length_bounds: ComposedLengthBounds {
                            lower: Some(total),
                            upper: Some(total),
                        },
                        usage: branch_usage,
                    });
                    measurement_branch_judgments.push(BranchJudgment {
                        ply,
                        defender: true,
                        alternative_usi: a.to_usi(),
                        proposition: BranchProposition::DefenderAltExactComposedLength,
                        verdict: PropositionVerdict::ConfirmedPresent { evidence: ev },
                        composed_length_bounds: ComposedLengthBounds {
                            lower: Some(total),
                            upper: Some(total),
                        },
                        usage: branch_usage,
                    });
                    continue;
                }

                // --- Mode-specific exact / sound-pruning step ---
                let mut exact_omission: Option<OmissionKind> = None;
                let mut exact_budget_abort: Option<BudgetResource> = None;
                let mut exact_timed_out = false;

                if mode == AnalysisMode::Rigorous {
                    if deadline.is_some_and(|d| Instant::now() >= d) {
                        exact_timed_out = true;
                    } else if enable_sound_pruning {
                        if let Some((pruning_proof, pruning_dag)) =
                            try_sound_pruning_for_defence_branch(
                                attacker_pos,
                                &def_pos,
                                atk_mv,
                                *a,
                                chosen_total,
                                branch_node_limit,
                            )
                        {
                            let verified_ok = if verify_pruning_independently {
                                verify_sound_pruning_proof(
                                    attacker_pos,
                                    atk_mv,
                                    *a,
                                    &pruning_proof,
                                    pruning_dag.as_ref(),
                                )
                                .is_ok()
                            } else {
                                true
                            };
                            if verified_ok {
                                let ev = EvidenceRef {
                                    kind: EvidenceKind::SoundPruning,
                                    independently_verified: true,
                                    artifact: EvidenceArtifact::SoundPruningProof(
                                        pruning_proof.clone(),
                                    ),
                                    provenance: provenance.clone(),
                                };
                                match pruning_proof {
                                    SoundPruningProof::UpperBoundStrictlyBelowTarget {
                                        proven_bound_strict,
                                        ..
                                    } => {
                                        let ub = 1 + proven_bound_strict;
                                        detail_branches.push(BranchDetail {
                                            alternative: a.to_usi(),
                                            outcome: "mate".to_string(),
                                            total: Some(ub),
                                            method: "sound_pruning".to_string(),
                                            is_futile_interposition: false,
                                        });
                                        equal_branch_judgments.push(BranchJudgment {
                                            ply,
                                            defender: true,
                                            alternative_usi: a.to_usi(),
                                            proposition:
                                                BranchProposition::DefenderAltEqualLength {
                                                    chosen_total,
                                                },
                                            verdict: PropositionVerdict::ConfirmedAbsent {
                                                evidence: ev.clone(),
                                            },
                                            composed_length_bounds: ComposedLengthBounds {
                                                lower: None,
                                                upper: Some(ub),
                                            },
                                            usage: branch_usage,
                                        });
                                        measurement_branch_judgments.push(BranchJudgment {
                                            ply,
                                            defender: true,
                                            alternative_usi: a.to_usi(),
                                            proposition:
                                                BranchProposition::DefenderAltExactComposedLength,
                                            verdict: PropositionVerdict::ConfirmedAbsent {
                                                evidence: ev,
                                            },
                                            composed_length_bounds: ComposedLengthBounds {
                                                lower: None,
                                                upper: Some(ub),
                                            },
                                            usage: branch_usage,
                                        });
                                        continue;
                                    }
                                    SoundPruningProof::FloorAttained {
                                        floor,
                                        ref witness_line_usi,
                                    } => {
                                        let pv: Vec<Move> = witness_line_usi
                                            .iter()
                                            .skip(1)
                                            .filter_map(|s| Move::from_usi(s))
                                            .collect();
                                        let is_futile = floor == 1
                                            || is_req002_futile_defence_branch(
                                                attacker_pos,
                                                &def_pos,
                                                atk_mv,
                                                *a,
                                                &pv,
                                                floor,
                                            );
                                        if is_futile {
                                            futile_count += 1;
                                        } else if floor == chosen_total {
                                            elv += 1;
                                            equal_pvs.push((*a, pv));
                                        }
                                        if let Some(ref mut pc) = proof_cache {
                                            pc.insert_exact_length(
                                                exact_cache_key.clone(),
                                                floor,
                                                witness_line_usi.clone(),
                                                ev.clone(),
                                            );
                                        }
                                        detail_branches.push(BranchDetail {
                                            alternative: a.to_usi(),
                                            outcome: "mate".to_string(),
                                            total: Some(floor),
                                            method: "sound_pruning".to_string(),
                                            is_futile_interposition: is_futile,
                                        });
                                        let eq_verdict = if !is_futile && floor == chosen_total {
                                            saw_any_equal_present = true;
                                            PropositionVerdict::ConfirmedPresent {
                                                evidence: ev.clone(),
                                            }
                                        } else {
                                            PropositionVerdict::ConfirmedAbsent {
                                                evidence: ev.clone(),
                                            }
                                        };
                                        equal_branch_judgments.push(BranchJudgment {
                                            ply,
                                            defender: true,
                                            alternative_usi: a.to_usi(),
                                            proposition:
                                                BranchProposition::DefenderAltEqualLength {
                                                    chosen_total,
                                                },
                                            verdict: eq_verdict,
                                            composed_length_bounds: ComposedLengthBounds {
                                                lower: Some(floor),
                                                upper: Some(floor),
                                            },
                                            usage: branch_usage,
                                        });
                                        measurement_branch_judgments.push(BranchJudgment {
                                            ply,
                                            defender: true,
                                            alternative_usi: a.to_usi(),
                                            proposition:
                                                BranchProposition::DefenderAltExactComposedLength,
                                            verdict: PropositionVerdict::ConfirmedPresent {
                                                evidence: ev,
                                            },
                                            composed_length_bounds: ComposedLengthBounds {
                                                lower: Some(floor),
                                                upper: Some(floor),
                                            },
                                            usage: branch_usage,
                                        });
                                        continue;
                                    }
                                    SoundPruningProof::FutileInterpositionDominated {
                                        shortened_composed_plies,
                                        ..
                                    } => {
                                        futile_count += 1;
                                        detail_branches.push(BranchDetail {
                                            alternative: a.to_usi(),
                                            outcome: "mate".to_string(),
                                            total: Some(shortened_composed_plies),
                                            method: "sound_pruning".to_string(),
                                            is_futile_interposition: true,
                                        });
                                        equal_branch_judgments.push(BranchJudgment {
                                            ply,
                                            defender: true,
                                            alternative_usi: a.to_usi(),
                                            proposition:
                                                BranchProposition::DefenderAltEqualLength {
                                                    chosen_total,
                                                },
                                            verdict: PropositionVerdict::ConfirmedAbsent {
                                                evidence: ev.clone(),
                                            },
                                            composed_length_bounds: ComposedLengthBounds {
                                                lower: None,
                                                upper: Some(shortened_composed_plies),
                                            },
                                            usage: branch_usage,
                                        });
                                        measurement_branch_judgments.push(BranchJudgment {
                                            ply,
                                            defender: true,
                                            alternative_usi: a.to_usi(),
                                            proposition:
                                                BranchProposition::DefenderAltExactComposedLength,
                                            verdict: PropositionVerdict::ConfirmedAbsent {
                                                evidence: ev,
                                            },
                                            composed_length_bounds: ComposedLengthBounds {
                                                lower: None,
                                                upper: Some(shortened_composed_plies),
                                            },
                                            usage: branch_usage,
                                        });
                                        continue;
                                    }
                                    SoundPruningProof::TwoSidedBoundClosed { .. }
                                    | SoundPruningProof::UnboundedDisproofCertified { .. } => {}
                                }
                            }
                        }
                    }

                    if !exact_timed_out && chosen_total <= EXACT_BRANCH_MAX_CHOSEN_TOTAL {
                        let exact_out = measure_branch_exact_budgeted(
                            attacker_pos,
                            atk_mv,
                            *a,
                            chosen_total + branch_slack,
                            exact_leaf_budget,
                            exact_node_budget,
                        );
                        branch_usage.exact_leaves_used = exact_out.leaves_used;
                        branch_usage.exact_nodes_used = exact_out.nodes_used;
                        total_usage.add_assign(&BudgetUsage {
                            exact_leaves_used: exact_out.leaves_used,
                            exact_nodes_used: exact_out.nodes_used,
                            ..BudgetUsage::default()
                        });
                        if let Some((total, pv)) = exact_out.value {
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
                                equal_pvs.push((*a, pv.clone()));
                            }
                            let mut witness_usi = vec![a.to_usi()];
                            witness_usi.extend(pv.iter().map(|m| m.to_usi()));
                            let ev = EvidenceRef {
                                kind: EvidenceKind::ExactBranchMinMax,
                                independently_verified: true,
                                artifact: EvidenceArtifact::WitnessLine {
                                    ply,
                                    alternative: Some(a.to_usi()),
                                    line_usi: witness_usi.clone(),
                                    composed_plies: total,
                                },
                                provenance: provenance.clone(),
                            };
                            if let Some(ref mut pc) = proof_cache {
                                pc.insert_exact_length(
                                    exact_cache_key.clone(),
                                    total,
                                    witness_usi,
                                    ev.clone(),
                                );
                            }
                            detail_branches.push(BranchDetail {
                                alternative: a.to_usi(),
                                outcome: "mate".to_string(),
                                total: Some(total),
                                method: "exact".to_string(),
                                is_futile_interposition: is_futile,
                            });
                            let eq_verdict = if !is_futile && total == chosen_total {
                                saw_any_equal_present = true;
                                PropositionVerdict::ConfirmedPresent {
                                    evidence: ev.clone(),
                                }
                            } else {
                                PropositionVerdict::ConfirmedAbsent {
                                    evidence: ev.clone(),
                                }
                            };
                            equal_branch_judgments.push(BranchJudgment {
                                ply,
                                defender: true,
                                alternative_usi: a.to_usi(),
                                proposition: BranchProposition::DefenderAltEqualLength {
                                    chosen_total,
                                },
                                verdict: eq_verdict,
                                composed_length_bounds: ComposedLengthBounds {
                                    lower: Some(total),
                                    upper: Some(total),
                                },
                                usage: branch_usage,
                            });
                            measurement_branch_judgments.push(BranchJudgment {
                                ply,
                                defender: true,
                                alternative_usi: a.to_usi(),
                                proposition: BranchProposition::DefenderAltExactComposedLength,
                                verdict: PropositionVerdict::ConfirmedPresent { evidence: ev },
                                composed_length_bounds: ComposedLengthBounds {
                                    lower: Some(total),
                                    upper: Some(total),
                                },
                                usage: branch_usage,
                            });
                            continue;
                        }
                        exact_budget_abort = exact_out.aborted_by;
                    }
                } else {
                    // Fast mode: obey FastExactBranchPolicy.
                    match fast_exact_policy.unwrap_or(FastExactBranchPolicy::Skip) {
                        FastExactBranchPolicy::Skip => {
                            if chosen_total <= EXACT_BRANCH_MAX_CHOSEN_TOTAL {
                                exact_omission = Some(OmissionKind::FastExactBranchSkipped);
                            }
                        }
                        FastExactBranchPolicy::Cap {
                            max_leaves,
                            max_nodes,
                        } => {
                            if deadline.is_some_and(|d| Instant::now() >= d) {
                                exact_timed_out = true;
                            } else if chosen_total <= EXACT_BRANCH_MAX_CHOSEN_TOTAL {
                                let exact_out = measure_branch_exact_budgeted(
                                    attacker_pos,
                                    atk_mv,
                                    *a,
                                    chosen_total + branch_slack,
                                    max_leaves,
                                    max_nodes,
                                );
                                branch_usage.exact_leaves_used = exact_out.leaves_used;
                                branch_usage.exact_nodes_used = exact_out.nodes_used;
                                total_usage.add_assign(&BudgetUsage {
                                    exact_leaves_used: exact_out.leaves_used,
                                    exact_nodes_used: exact_out.nodes_used,
                                    ..BudgetUsage::default()
                                });
                                if let Some((total, pv)) = exact_out.value {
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
                                        equal_pvs.push((*a, pv.clone()));
                                    }
                                    let mut witness_usi = vec![a.to_usi()];
                                    witness_usi.extend(pv.iter().map(|m| m.to_usi()));
                                    let ev = EvidenceRef {
                                        kind: EvidenceKind::ExactBranchMinMax,
                                        independently_verified: true,
                                        artifact: EvidenceArtifact::WitnessLine {
                                            ply,
                                            alternative: Some(a.to_usi()),
                                            line_usi: witness_usi.clone(),
                                            composed_plies: total,
                                        },
                                        provenance: provenance.clone(),
                                    };
                                    if let Some(ref mut pc) = proof_cache {
                                        pc.insert_exact_length(
                                            exact_cache_key.clone(),
                                            total,
                                            witness_usi,
                                            ev.clone(),
                                        );
                                    }
                                    detail_branches.push(BranchDetail {
                                        alternative: a.to_usi(),
                                        outcome: "mate".to_string(),
                                        total: Some(total),
                                        method: "exact".to_string(),
                                        is_futile_interposition: is_futile,
                                    });
                                    let eq_verdict = if !is_futile && total == chosen_total {
                                        saw_any_equal_present = true;
                                        PropositionVerdict::ConfirmedPresent {
                                            evidence: ev.clone(),
                                        }
                                    } else {
                                        PropositionVerdict::ConfirmedAbsent {
                                            evidence: ev.clone(),
                                        }
                                    };
                                    equal_branch_judgments.push(BranchJudgment {
                                        ply,
                                        defender: true,
                                        alternative_usi: a.to_usi(),
                                        proposition: BranchProposition::DefenderAltEqualLength {
                                            chosen_total,
                                        },
                                        verdict: eq_verdict,
                                        composed_length_bounds: ComposedLengthBounds {
                                            lower: Some(total),
                                            upper: Some(total),
                                        },
                                        usage: branch_usage,
                                    });
                                    measurement_branch_judgments.push(BranchJudgment {
                                        ply,
                                        defender: true,
                                        alternative_usi: a.to_usi(),
                                        proposition:
                                            BranchProposition::DefenderAltExactComposedLength,
                                        verdict: PropositionVerdict::ConfirmedPresent {
                                            evidence: ev,
                                        },
                                        composed_length_bounds: ComposedLengthBounds {
                                            lower: Some(total),
                                            upper: Some(total),
                                        },
                                        usage: branch_usage,
                                    });
                                    continue;
                                }
                                exact_omission = Some(OmissionKind::FastExactBranchCapped);
                            }
                        }
                    }
                }

                // --- Solver path (witness upper bound only) ---
                let mut solver_upper: Option<(usize, usize, Vec<Move>, bool)> = None; // (raw_total, composed_total, pv, is_futile)
                let mut solver_timed_out = exact_timed_out;

                if !solver_timed_out {
                    let cached_ub = proof_cache.as_deref_mut().and_then(|pc| {
                        pc.get_upper_bound(
                            &ub_cache_key,
                            &exact_cache_key,
                            provenance.tool_commit.as_str(),
                        )
                    });
                    if let Some((ub, witness_usi, _ev, _is_exact)) = cached_ub {
                        let pv: Vec<Move> = witness_usi
                            .iter()
                            .skip(1)
                            .filter_map(|s| Move::from_usi(s))
                            .collect();
                        let is_futile = is_req002_futile_defence_branch(
                            attacker_pos,
                            &def_pos,
                            atk_mv,
                            *a,
                            &pv,
                            ub,
                        );
                        solver_upper = Some((ub, ub, pv, is_futile));
                    } else {
                        let exact_bound = chosen_total.saturating_sub(1);
                        let full_bound = exact_bound + branch_slack;
                        let mut bounds = vec![exact_bound];
                        if full_bound > exact_bound {
                            bounds.push(full_bound);
                        }
                        for (stage, &bound) in bounds.iter().enumerate() {
                            if deadline.is_some_and(|d| Instant::now() >= d) {
                                solver_timed_out = true;
                                break;
                            }
                            let last = stage + 1 == bounds.len();
                            match exclusion_solver(branch_node_limit).solve(&child, bound) {
                                SolveResult::Mate { plies, pv, nodes } => {
                                    branch_usage.solver_nodes_used =
                                        branch_usage.solver_nodes_used.saturating_add(nodes);
                                    total_usage.solver_nodes_used =
                                        total_usage.solver_nodes_used.saturating_add(nodes);
                                    let raw_total = 1 + plies;
                                    let mut full = vec![atk_mv, *a];
                                    full.extend(pv.iter().copied());
                                    let composed_total =
                                        filter_pv(attacker_pos, &full).0.len().saturating_sub(1);
                                    let verified = verify_line_modulo(attacker_pos, &full)
                                        && composed_total <= raw_total;
                                    if verified {
                                        let is_futile = is_req002_futile_defence_branch(
                                            attacker_pos,
                                            &def_pos,
                                            atk_mv,
                                            *a,
                                            &pv,
                                            composed_total,
                                        );
                                        let mut witness_usi = vec![a.to_usi()];
                                        witness_usi.extend(pv.iter().map(|m| m.to_usi()));
                                        let ev = EvidenceRef {
                                            kind: EvidenceKind::VerifiedWitnessLine,
                                            independently_verified: false,
                                            artifact: EvidenceArtifact::WitnessLine {
                                                ply,
                                                alternative: Some(a.to_usi()),
                                                line_usi: witness_usi.clone(),
                                                composed_plies: composed_total,
                                            },
                                            provenance: provenance.clone(),
                                        };
                                        let ub_for_cache =
                                            if is_futile { composed_total } else { raw_total };
                                        if let Some(ref mut pc) = proof_cache {
                                            pc.insert_upper_bound(
                                                ub_cache_key.clone(),
                                                ub_for_cache,
                                                witness_usi,
                                                ev,
                                            );
                                        }
                                        solver_upper =
                                            Some((raw_total, composed_total, pv, is_futile));
                                        break;
                                    } else if last {
                                        break;
                                    }
                                }
                                SolveResult::NoMateWithinDepth { nodes } => {
                                    branch_usage.solver_nodes_used =
                                        branch_usage.solver_nodes_used.saturating_add(nodes);
                                    total_usage.solver_nodes_used =
                                        total_usage.solver_nodes_used.saturating_add(nodes);
                                    if last {
                                        break;
                                    }
                                }
                                SolveResult::Unknown { nodes } => {
                                    branch_usage.solver_nodes_used =
                                        branch_usage.solver_nodes_used.saturating_add(nodes);
                                    total_usage.solver_nodes_used =
                                        total_usage.solver_nodes_used.saturating_add(nodes);
                                    if last {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }

                // --- Proposition split per §4.1 ---
                // Remember: Step 2 decider proved `Yes` within `chosen_total` when
                // `decider_verdict == Some(Verdict::Yes)`. A solver witness with
                // `total > chosen_total` (like z147 B*5d / N*6d returning total=8)
                // is only a loose upper bound and NEVER refutes `chosen_total`.
                let (eq_verdict, eq_bounds, exact_verdict) =
                    if let Some((raw_total, composed_total, pv, is_futile)) = solver_upper {
                        let covering_ub = if is_futile { composed_total } else { raw_total };
                        let effective_ub = match decider_verdict {
                            Some(Verdict::Yes) => covering_ub.min(chosen_total),
                            _ => covering_ub,
                        };

                        if is_futile {
                            futile_count += 1;
                        } else if composed_total == chosen_total {
                            elv += 1;
                            equal_pvs.push((*a, pv));
                        }
                        detail_branches.push(BranchDetail {
                            alternative: a.to_usi(),
                            outcome: "mate".to_string(),
                            total: Some(composed_total),
                            method: "solver".to_string(),
                            is_futile_interposition: is_futile,
                        });

                        let eq_v = if is_futile || effective_ub < chosen_total {
                            ply_equal_all_indep = false;
                            PropositionVerdict::ConfirmedAbsent {
                                evidence: EvidenceRef {
                                    kind: EvidenceKind::OperationalDeciderComplete,
                                    independently_verified: false,
                                    artifact: EvidenceArtifact::DeciderSummary {
                                        ply: Some(ply),
                                        checked_count: 1,
                                        decider_mode: "solver_upper_bound_below_chosen".to_string(),
                                    },
                                    provenance: provenance.clone(),
                                },
                            }
                        } else {
                            saw_any_equal_undetermined = true;
                            ply_equal_all_indep = false;
                            PropositionVerdict::Undetermined(UndeterminedInfo {
                                reason: UndeterminedReason::BoundaryOpen {
                                    lower_bound: None,
                                    upper_bound: Some(effective_ub),
                                    gap_detail: format!(
                                        "solver witness gives upper bound <= {effective_ub}, \
                                         lower bound vs {chosen_total} is not closed"
                                    ),
                                },
                                partial_lower_bound: None,
                                partial_upper_bound: Some(effective_ub),
                                detail: format!(
                                    "branch {} at ply {} has upper bound <= {effective_ub} \
                                     without closed lower bound for equal-length judgment",
                                    a.to_usi(),
                                    ply
                                ),
                            })
                        };

                        let exact_reason = if solver_timed_out {
                            UndeterminedReason::TimeLimitReached {
                                limit_ms: time_limit_ms.unwrap_or(0),
                                elapsed_ms: started.elapsed().as_millis() as u64,
                            }
                        } else if let Some(okind) = exact_omission {
                            UndeterminedReason::EnumerationOmitted {
                                omission_kind: okind,
                            }
                        } else if let Some(res) = exact_budget_abort {
                            UndeterminedReason::BudgetExhausted {
                                resource: res,
                                limit: match res {
                                    BudgetResource::ExactBranchLeaves => exact_leaf_budget,
                                    BudgetResource::ExactBranchNodes => exact_node_budget,
                                    _ => branch_node_limit,
                                },
                                used: match res {
                                    BudgetResource::ExactBranchLeaves => {
                                        branch_usage.exact_leaves_used
                                    }
                                    BudgetResource::ExactBranchNodes => {
                                        branch_usage.exact_nodes_used
                                    }
                                    _ => branch_usage.solver_nodes_used,
                                },
                            }
                        } else {
                            UndeterminedReason::BoundaryOpen {
                                lower_bound: None,
                                upper_bound: Some(effective_ub),
                                gap_detail: "exact branch min-max value not established"
                                    .to_string(),
                            }
                        };
                        let exact_v = PropositionVerdict::Undetermined(UndeterminedInfo {
                            reason: exact_reason,
                            partial_lower_bound: None,
                            partial_upper_bound: Some(effective_ub),
                            detail: format!(
                                "exact composed length of {} at ply {} is undetermined \
                                 (witness upper bound <= {effective_ub})",
                                a.to_usi(),
                                ply
                            ),
                        });
                        (
                            eq_v,
                            ComposedLengthBounds {
                                lower: None,
                                upper: Some(effective_ub),
                            },
                            exact_v,
                        )
                    } else {
                        all_mate = false;
                        detail_branches.push(BranchDetail {
                            alternative: a.to_usi(),
                            outcome: "unknown".to_string(),
                            total: None,
                            method: "solver".to_string(),
                            is_futile_interposition: false,
                        });
                        saw_any_equal_undetermined = true;
                        ply_equal_all_indep = false;
                        let ub_hint = match decider_verdict {
                            Some(Verdict::Yes) => Some(chosen_total),
                            _ => None,
                        };
                        let reason_eq = if solver_timed_out {
                            UndeterminedReason::TimeLimitReached {
                                limit_ms: time_limit_ms.unwrap_or(0),
                                elapsed_ms: started.elapsed().as_millis() as u64,
                            }
                        } else {
                            UndeterminedReason::SearchIncomplete {
                                cause: SearchIncompleteCause::SolverReturnedUnknown,
                            }
                        };
                        let reason_exact = if let Some(okind) = exact_omission {
                            UndeterminedReason::EnumerationOmitted {
                                omission_kind: okind,
                            }
                        } else if let Some(res) = exact_budget_abort {
                            UndeterminedReason::BudgetExhausted {
                                resource: res,
                                limit: exact_leaf_budget,
                                used: branch_usage.exact_leaves_used,
                            }
                        } else {
                            reason_eq.clone()
                        };
                        (
                            PropositionVerdict::Undetermined(UndeterminedInfo {
                                reason: reason_eq,
                                partial_lower_bound: None,
                                partial_upper_bound: ub_hint,
                                detail: format!(
                                    "equal-length status of {} at ply {} could not be settled",
                                    a.to_usi(),
                                    ply
                                ),
                            }),
                            ComposedLengthBounds {
                                lower: None,
                                upper: ub_hint,
                            },
                            PropositionVerdict::Undetermined(UndeterminedInfo {
                                reason: reason_exact,
                                partial_lower_bound: None,
                                partial_upper_bound: ub_hint,
                                detail: format!(
                                    "exact composed length of {} at ply {} is undetermined",
                                    a.to_usi(),
                                    ply
                                ),
                            }),
                        )
                    };

                equal_branch_judgments.push(BranchJudgment {
                    ply,
                    defender: true,
                    alternative_usi: a.to_usi(),
                    proposition: BranchProposition::DefenderAltEqualLength { chosen_total },
                    verdict: eq_verdict,
                    composed_length_bounds: eq_bounds,
                    usage: branch_usage,
                });
                measurement_branch_judgments.push(BranchJudgment {
                    ply,
                    defender: true,
                    alternative_usi: a.to_usi(),
                    proposition: BranchProposition::DefenderAltExactComposedLength,
                    verdict: exact_verdict,
                    composed_length_bounds: eq_bounds,
                    usage: branch_usage,
                });
            }

            if saw_any_equal_present || saw_any_equal_undetermined || !all_mate {
                all_defender_equal_length_absent = false;
            }

            // Record CheckItemJudgment for DefenderEqualLengthVariation (detection fact under R0).
            let eq_item_verdict = if saw_any_equal_present {
                PropositionVerdict::ConfirmedPresent {
                    evidence: EvidenceRef {
                        kind: EvidenceKind::ExactBranchMinMax,
                        independently_verified: ply_equal_all_indep,
                        artifact: EvidenceArtifact::DeciderSummary {
                            ply: Some(ply),
                            checked_count: equal_branch_judgments.len(),
                            decider_mode: "equal_length_present".to_string(),
                        },
                        provenance: provenance.clone(),
                    },
                }
            } else if saw_any_equal_undetermined {
                PropositionVerdict::Undetermined(UndeterminedInfo {
                    reason: UndeterminedReason::BoundaryOpen {
                        lower_bound: None,
                        upper_bound: Some(chosen_total),
                        gap_detail: format!(
                            "one or more defence branches at ply {ply} have open lower bounds"
                        ),
                    },
                    partial_lower_bound: None,
                    partial_upper_bound: Some(chosen_total),
                    detail: format!("equal-length variation absence at ply {ply} is not closed"),
                })
            } else {
                PropositionVerdict::ConfirmedAbsent {
                    evidence: EvidenceRef {
                        kind: if ply_equal_all_indep {
                            EvidenceKind::SoundPruning
                        } else {
                            EvidenceKind::OperationalDeciderComplete
                        },
                        independently_verified: ply_equal_all_indep,
                        artifact: EvidenceArtifact::DeciderSummary {
                            ply: Some(ply),
                            checked_count: equal_branch_judgments.len(),
                            decider_mode: "equal_length_absent".to_string(),
                        },
                        provenance: provenance.clone(),
                    },
                }
            };

            check_items.push(CheckItemJudgment {
                kind: CheckItemKind::DefenderEqualLengthVariation,
                scope: CheckScope::Ply(ply),
                // Under Issue #222 §5 R0, equal-length defender variations are a
                // detection fact (not a completeness defect).
                required_for_completeness: false,
                detection: eq_item_verdict,
                defect_verdict: None,
                branch_judgments: equal_branch_judgments,
            });

            // Record CheckItemJudgment for BranchComposedLengthMeasurement (exact values for R-D1).
            let all_meas_closed = measurement_branch_judgments
                .iter()
                .all(|b| !matches!(b.verdict, PropositionVerdict::Undetermined(_)));
            let meas_verdict = if all_meas_closed {
                PropositionVerdict::ConfirmedPresent {
                    evidence: EvidenceRef {
                        kind: EvidenceKind::ExactBranchMinMax,
                        independently_verified: true,
                        artifact: EvidenceArtifact::DeciderSummary {
                            ply: Some(ply),
                            checked_count: measurement_branch_judgments.len(),
                            decider_mode: "exact_branch_measurement".to_string(),
                        },
                        provenance: provenance.clone(),
                    },
                }
            } else {
                PropositionVerdict::Undetermined(UndeterminedInfo {
                    reason: if mode == AnalysisMode::Fast
                        && fast_exact_policy == Some(FastExactBranchPolicy::Skip)
                    {
                        UndeterminedReason::EnumerationOmitted {
                            omission_kind: OmissionKind::FastExactBranchSkipped,
                        }
                    } else {
                        UndeterminedReason::BoundaryOpen {
                            lower_bound: None,
                            upper_bound: Some(chosen_total),
                            gap_detail: format!(
                                "not all branches at ply {ply} have closed exact composed length"
                            ),
                        }
                    },
                    partial_lower_bound: None,
                    partial_upper_bound: Some(chosen_total),
                    detail: format!("exact branch length measurement incomplete at ply {ply}"),
                })
            };
            check_items.push(CheckItemJudgment {
                kind: CheckItemKind::BranchComposedLengthMeasurement,
                scope: CheckScope::Ply(ply),
                required_for_completeness: false,
                detection: meas_verdict,
                defect_verdict: None,
                branch_judgments: measurement_branch_judgments,
            });

            let mut detail = DefenceDetail {
                ply,
                chosen_total,
                branches: detail_branches,
                equal_length: if all_mate && !saw_any_equal_undetermined {
                    Some(elv)
                } else {
                    None
                },
                futile_interpositions: futile_count,
            };
            if detail.branches.len() != alt_summary.alternatives {
                detail.equal_length = None;
            }
            defences.push(detail.clone());
            defence_by_ply.insert(ply, (detail, equal_pvs));
        }
    }

    // --- Step 4a: MainlineSurplusHand ---
    if report.line_valid {
        let final_board = positions.last().expect("positions non-empty");
        let has_surplus = final_board.hand(board.turn).iter().any(|&c| c > 0);
        let surplus_item = if !has_surplus {
            let ev = EvidenceRef {
                kind: EvidenceKind::DeterministicEnumeration,
                independently_verified: true,
                artifact: EvidenceArtifact::DeciderSummary {
                    ply: Some(line.len()),
                    checked_count: 1,
                    decider_mode: "empty_attacker_hand_at_mate".to_string(),
                },
                provenance: provenance.clone(),
            };
            CheckItemJudgment {
                kind: CheckItemKind::MainlineSurplusHand,
                scope: CheckScope::Work,
                required_for_completeness: true,
                detection: PropositionVerdict::ConfirmedAbsent {
                    evidence: ev.clone(),
                },
                defect_verdict: Some(PropositionVerdict::ConfirmedAbsent { evidence: ev }),
                branch_judgments: Vec::new(),
            }
        } else if attacker_all_unique_and_verified {
            let ev = EvidenceRef {
                kind: EvidenceKind::DeterministicEnumeration,
                independently_verified: true,
                artifact: EvidenceArtifact::Counterexample {
                    defect: DefectKind::MainlineSurplusHand,
                    ply: Some(line.len()),
                    mv_usi: line.last().map(|m| m.to_usi()),
                    witness_line_usi: Some(line_usi.clone()),
                    composed_bound: Some(line.len()),
                },
                provenance: provenance.clone(),
            };
            CheckItemJudgment {
                kind: CheckItemKind::MainlineSurplusHand,
                scope: CheckScope::Work,
                required_for_completeness: true,
                detection: PropositionVerdict::ConfirmedPresent {
                    evidence: ev.clone(),
                },
                defect_verdict: Some(PropositionVerdict::ConfirmedPresent { evidence: ev }),
                branch_judgments: Vec::new(),
            }
        } else {
            let info = UndeterminedInfo {
                reason: UndeterminedReason::BoundaryOpen {
                    lower_bound: None,
                    upper_bound: Some(line.len()),
                    gap_detail:
                        "attacker hand non-empty at leaf but alternative lines not fully ruled out"
                            .to_string(),
                },
                partial_lower_bound: None,
                partial_upper_bound: Some(line.len()),
                detail: "mainline surplus hand requires attacker uniqueness to confirm".to_string(),
            };
            CheckItemJudgment {
                kind: CheckItemKind::MainlineSurplusHand,
                scope: CheckScope::Work,
                required_for_completeness: true,
                detection: PropositionVerdict::Undetermined(info.clone()),
                defect_verdict: Some(PropositionVerdict::Undetermined(info)),
                branch_judgments: Vec::new(),
            }
        };
        check_items.push(surplus_item);
    }

    // --- Step 4b: ConventionExtra policies ---
    let var_len_item = match ruleset.variable_length_defence {
        VariableLengthPolicy::Undetermined => {
            let info = UndeterminedInfo {
                reason: UndeterminedReason::ConventionPolicyUndetermined {
                    policy_name: "variable_length_defence".to_string(),
                },
                partial_lower_bound: None,
                partial_upper_bound: None,
                detail: "ConventionRuleset::variable_length_defence is Undetermined".to_string(),
            };
            CheckItemJudgment {
                kind: CheckItemKind::ConventionExtraVariableLength,
                scope: CheckScope::Work,
                required_for_completeness: true,
                detection: PropositionVerdict::Undetermined(info.clone()),
                defect_verdict: Some(PropositionVerdict::Undetermined(info)),
                branch_judgments: Vec::new(),
            }
        }
        VariableLengthPolicy::AllowedNote => {
            let ev = EvidenceRef {
                kind: EvidenceKind::DeterministicEnumeration,
                independently_verified: true,
                artifact: EvidenceArtifact::DeciderSummary {
                    ply: None,
                    checked_count: 0,
                    decider_mode: "convention_allowed_note".to_string(),
                },
                provenance: provenance.clone(),
            };
            CheckItemJudgment {
                kind: CheckItemKind::ConventionExtraVariableLength,
                scope: CheckScope::Work,
                required_for_completeness: false,
                detection: PropositionVerdict::ConfirmedAbsent {
                    evidence: ev.clone(),
                },
                defect_verdict: Some(PropositionVerdict::ConfirmedAbsent { evidence: ev }),
                branch_judgments: Vec::new(),
            }
        }
        VariableLengthPolicy::Defect => {
            let any_def_defect = check_items.iter().any(|it| {
                it.kind == CheckItemKind::DefenderCompleteness
                    && matches!(
                        it.defect_verdict,
                        Some(PropositionVerdict::ConfirmedPresent { .. })
                    )
            });
            let any_def_unk = check_items.iter().any(|it| {
                it.kind == CheckItemKind::DefenderCompleteness
                    && matches!(it.defect_verdict, Some(PropositionVerdict::Undetermined(_)))
            });
            if !report.line_valid || any_def_unk {
                let info = UndeterminedInfo {
                    reason: UndeterminedReason::BoundaryOpen {
                        lower_bound: None,
                        upper_bound: None,
                        gap_detail: "variable-length defence depends on defender completeness"
                            .to_string(),
                    },
                    partial_lower_bound: None,
                    partial_upper_bound: None,
                    detail: "variable-length defence status undetermined".to_string(),
                };
                CheckItemJudgment {
                    kind: CheckItemKind::ConventionExtraVariableLength,
                    scope: CheckScope::Work,
                    required_for_completeness: true,
                    detection: PropositionVerdict::Undetermined(info.clone()),
                    defect_verdict: Some(PropositionVerdict::Undetermined(info)),
                    branch_judgments: Vec::new(),
                }
            } else if any_def_defect {
                let ev = EvidenceRef {
                    kind: EvidenceKind::OperationalDeciderComplete,
                    independently_verified: false,
                    artifact: EvidenceArtifact::Counterexample {
                        defect: DefectKind::ConventionViolation,
                        ply: None,
                        mv_usi: None,
                        witness_line_usi: None,
                        composed_bound: None,
                    },
                    provenance: provenance.clone(),
                };
                CheckItemJudgment {
                    kind: CheckItemKind::ConventionExtraVariableLength,
                    scope: CheckScope::Work,
                    required_for_completeness: true,
                    detection: PropositionVerdict::ConfirmedPresent {
                        evidence: ev.clone(),
                    },
                    defect_verdict: Some(PropositionVerdict::ConfirmedPresent { evidence: ev }),
                    branch_judgments: Vec::new(),
                }
            } else {
                let all_def_indep = check_items
                    .iter()
                    .filter(|it| it.kind == CheckItemKind::DefenderCompleteness)
                    .all(|it| {
                        matches!(
                            it.defect_verdict,
                            Some(PropositionVerdict::ConfirmedAbsent { ref evidence })
                                if evidence.independently_verified
                        )
                    });
                let ev = EvidenceRef {
                    kind: if all_def_indep {
                        EvidenceKind::CoveringProofDag
                    } else {
                        EvidenceKind::OperationalDeciderComplete
                    },
                    independently_verified: all_def_indep,
                    artifact: EvidenceArtifact::DeciderSummary {
                        ply: None,
                        checked_count: check_items.len(),
                        decider_mode: "defender_completeness_covered".to_string(),
                    },
                    provenance: provenance.clone(),
                };
                CheckItemJudgment {
                    kind: CheckItemKind::ConventionExtraVariableLength,
                    scope: CheckScope::Work,
                    required_for_completeness: true,
                    detection: PropositionVerdict::ConfirmedAbsent {
                        evidence: ev.clone(),
                    },
                    defect_verdict: Some(PropositionVerdict::ConfirmedAbsent { evidence: ev }),
                    branch_judgments: Vec::new(),
                }
            }
        }
    };
    check_items.push(var_len_item);

    let surplus_extra_item = match ruleset.same_length_surplus_hand {
        SameLengthSurplusPolicy::Undetermined => {
            let info = UndeterminedInfo {
                reason: UndeterminedReason::ConventionPolicyUndetermined {
                    policy_name: "same_length_surplus_hand".to_string(),
                },
                partial_lower_bound: None,
                partial_upper_bound: None,
                detail: "ConventionRuleset::same_length_surplus_hand is Undetermined".to_string(),
            };
            CheckItemJudgment {
                kind: CheckItemKind::ConventionExtraSameLengthSurplus,
                scope: CheckScope::Work,
                required_for_completeness: true,
                detection: PropositionVerdict::Undetermined(info.clone()),
                defect_verdict: Some(PropositionVerdict::Undetermined(info)),
                branch_judgments: Vec::new(),
            }
        }
        SameLengthSurplusPolicy::AllowedNote => {
            let ev = EvidenceRef {
                kind: EvidenceKind::DeterministicEnumeration,
                independently_verified: true,
                artifact: EvidenceArtifact::DeciderSummary {
                    ply: None,
                    checked_count: 0,
                    decider_mode: "convention_allowed_note".to_string(),
                },
                provenance: provenance.clone(),
            };
            CheckItemJudgment {
                kind: CheckItemKind::ConventionExtraSameLengthSurplus,
                scope: CheckScope::Work,
                required_for_completeness: false,
                detection: PropositionVerdict::ConfirmedAbsent {
                    evidence: ev.clone(),
                },
                defect_verdict: Some(PropositionVerdict::ConfirmedAbsent { evidence: ev }),
                branch_judgments: Vec::new(),
            }
        }
        SameLengthSurplusPolicy::Defect => {
            if all_defender_equal_length_absent {
                let all_eq_indep = check_items
                    .iter()
                    .filter(|it| it.kind == CheckItemKind::DefenderEqualLengthVariation)
                    .all(|it| {
                        matches!(
                            it.detection,
                            PropositionVerdict::ConfirmedAbsent { ref evidence }
                                if evidence.independently_verified
                        )
                    });
                let ev = EvidenceRef {
                    kind: if all_eq_indep {
                        EvidenceKind::SoundPruning
                    } else {
                        EvidenceKind::OperationalDeciderComplete
                    },
                    independently_verified: all_eq_indep,
                    artifact: EvidenceArtifact::DeciderSummary {
                        ply: None,
                        checked_count: 1,
                        decider_mode: "no_equal_length_variations".to_string(),
                    },
                    provenance: provenance.clone(),
                };
                CheckItemJudgment {
                    kind: CheckItemKind::ConventionExtraSameLengthSurplus,
                    scope: CheckScope::Work,
                    required_for_completeness: true,
                    detection: PropositionVerdict::ConfirmedAbsent {
                        evidence: ev.clone(),
                    },
                    defect_verdict: Some(PropositionVerdict::ConfirmedAbsent { evidence: ev }),
                    branch_judgments: Vec::new(),
                }
            } else {
                let info = UndeterminedInfo {
                    reason: UndeterminedReason::BoundaryOpen {
                        lower_bound: None,
                        upper_bound: None,
                        gap_detail:
                            "same-length surplus hand requires dedicated variation-hand checker"
                                .to_string(),
                    },
                    partial_lower_bound: None,
                    partial_upper_bound: None,
                    detail: "same-length alternative surplus hand is unchecked".to_string(),
                };
                CheckItemJudgment {
                    kind: CheckItemKind::ConventionExtraSameLengthSurplus,
                    scope: CheckScope::Work,
                    required_for_completeness: true,
                    detection: PropositionVerdict::Undetermined(info.clone()),
                    defect_verdict: Some(PropositionVerdict::Undetermined(info)),
                    branch_judgments: Vec::new(),
                }
            }
        }
    };
    check_items.push(surplus_extra_item);

    // --- Populate fact/interpretation/causal claims on plies ---
    let (verified_claims, candidate_claims) = if report.line_valid {
        populate_ply_analysis_and_claims(
            board,
            line,
            &positions,
            &scans,
            board.turn,
            line.len(),
            &inter_class,
            &interpositions,
            &defence_by_ply,
            report.outcome == SakuiOutcome::Complete,
            &mut v1_record.plies,
            &mut v1_record.causal_claims,
        )
    } else {
        (0, 0)
    };
    if report.line_valid {
        v1_record.structure = crate::structure::try_analyze_structure(board, line);
    }

    // --- Step 5: Centralized completeness aggregation ---
    total_usage.elapsed_ms = started.elapsed().as_millis() as u64;
    let agg = aggregate_work_completeness(
        RecordedAnalysisMode::from(mode),
        &check_items,
        &extra_undetermined,
    );
    let cache_telemetry = proof_cache.as_ref().map(|pc| pc.stats).unwrap_or_default();

    let record = AnalysisRecordV2 {
        schema_version: ANALYSIS_SCHEMA_VERSION_V2,
        work_id: work_id.to_string(),
        tool_commit: v1_record.tool_commit,
        analysis_mode: RecordedAnalysisMode::from(mode),
        ruleset: *ruleset,
        line: v1_record.line,
        outcome: report.outcome,
        completeness: agg.completeness,
        completeness_claimable: agg.completeness_claimable,
        display_label: agg.display_label,
        defects: agg.defects,
        check_items,
        undetermined: agg.undetermined,
        undetermined_summary: agg.undetermined_summary,
        omitted_enumerations: agg.omitted_enumerations,
        budget_usage: total_usage,
        cache_telemetry,
        plies: v1_record.plies,
        causal_claims: v1_record.causal_claims,
        structure: v1_record.structure,
        counterfactuals: Vec::new(),
        legacy_outcome: None,
    };

    let details = GenDetails {
        scans,
        interpositions,
        defences,
        discrepancies,
        verified_claims,
        candidate_claims,
    };
    AnalysisRunResult { record, details }
}

/// Attempt to build an independently verifiable [`SoundPruningProof`] for a
/// defence alternative `alt` in `Rigorous` mode.
fn try_sound_pruning_for_defence_branch(
    attacker_pos: &Board,
    def_pos: &Board,
    atk_mv: Move,
    alt: Move,
    chosen_total: usize,
    node_limit: u64,
) -> Option<(SoundPruningProof, Option<crate::proof::ProofDag>)> {
    let child = def_pos.apply(alt);
    let attacker = attacker_pos.turn;

    // 1) Floor = 1 (futile interposition whose immediate capture mates in 1)
    //    or Floor = 2 (immediate 1-move checkmate from child).
    for c in checking_moves(&child) {
        let full = [atk_mv, alt, c];
        if verify_line_modulo(attacker_pos, &full) {
            let composed = filter_pv(attacker_pos, &full).0.len().saturating_sub(1);
            if composed == 1 || (composed == 2 && chosen_total >= 2) {
                return Some((
                    SoundPruningProof::FloorAttained {
                        floor: composed,
                        witness_line_usi: vec![alt.to_usi(), c.to_usi()],
                    },
                    None,
                ));
            }
        }
    }

    // 2) Verified covering ProofDag with `1 + proven_bound_strict < chosen_total`.
    if chosen_total > 2 {
        let max_child_plies = chosen_total - 2;
        let dag_budget = node_limit.clamp(1_000, 50_000);
        let mut ctl = Control::new(None, None, Some(dag_budget));
        let built = build_proof_dag_for_with_control(&child, attacker, max_child_plies, &mut ctl);
        if let Some(dag) = built.dag {
            let mut vctl = Control::unlimited();
            if let Ok(Some(vp)) = verify_proof_dag_covering(&child, &dag, attacker, &mut vctl) {
                if 1 + vp.upper_bound < chosen_total {
                    let dag_nodes = dag.len();
                    let proof = SoundPruningProof::UpperBoundStrictlyBelowTarget {
                        target_total: chosen_total,
                        proven_bound_strict: vp.upper_bound,
                        proof_dag_nodes: dag_nodes,
                        proof_dag_cert_id: format!(
                            "proof_dag:{}:{}",
                            atk_mv.to_usi(),
                            alt.to_usi()
                        ),
                    };
                    return Some((proof, Some(dag)));
                }
            }
        }
    }

    // 3) Futile interposition whose immediate capture has a verified modulo
    //    continuation strictly shorter or collapsing to <= chosen_total.
    if is_interposition(def_pos, alt) {
        for cap in checking_moves(&child) {
            if cap.from.is_none() || cap.to != alt.to {
                continue;
            }
            let after_cap = child.apply(cap);
            let mut ctl = Control::new(None, None, Some(node_limit.min(100_000)));
            let built = build_proof_dag_for_with_control(
                &after_cap,
                attacker,
                chosen_total.saturating_sub(2),
                &mut ctl,
            );
            if let Some(dag) = built.dag {
                let mut vctl = Control::unlimited();
                if let Ok(Some(vp)) =
                    verify_proof_dag_covering(&after_cap, &dag, attacker, &mut vctl)
                {
                    let mut cont = vec![cap];
                    cont.extend_from_slice(&vp.pv);
                    let mut shortened = vec![atk_mv];
                    shortened.extend_from_slice(&cont);
                    if verify_line_modulo(attacker_pos, &shortened) {
                        let composed = filter_pv(attacker_pos, &shortened)
                            .0
                            .len()
                            .saturating_sub(1);
                        if composed < chosen_total {
                            return Some((
                                SoundPruningProof::FutileInterpositionDominated {
                                    capture_move_usi: cap.to_usi(),
                                    witness_line_usi: cont.iter().map(|m| m.to_usi()).collect(),
                                    shortened_composed_plies: composed,
                                },
                                None,
                            ));
                        }
                    }
                }
            }
        }
    }

    None
}
