//! Generic counterfactual causal explanation engine (REQ-008 Phase 3).
//!
//! This module extracts deterministic positional, ray, hand, king-movement,
//! and attack-line differences between a composed line (`sakui`) and an
//! alternative move at any ply, formulates causal hypotheses, and tests them
//! with single-factor counterfactual interventions backed by the nominal
//! `Solver`.
//!
//! Epistemic discipline is enforced by type (`ClaimStatus`):
//! - `ObservedFact`: deterministic board / ray / hand / move difference.
//! - `CausalHypothesis`: proposed causal link derived from observed facts
//!   (not yet tested counterfactually).
//! - `Verified`: confirmed by an explicit counterfactual intervention whose
//!   nominal-solver verdict flipped (or held) as predicted.
//! - `Refuted`: falsified by a counterfactual intervention.
//! - `Undetermined`: counterfactual intervention hit budget exhaustion or
//!   was inapplicable / illegal.
//!
//! Mere correlation in a variation PV is NEVER promoted to `Verified`.
//! Zero work-specific hardcoding is permitted anywhere in this module.

use std::collections::BTreeSet;

use crate::board::{file_of, make_sq, rank_of, sq_to_usi, Board, Move, Square};
use crate::movegen::{attackers_of, in_check};
use crate::mudaai::{filter_pv, is_interposition};
use crate::piece::{Color, Piece, PieceKind};
use crate::solver::{SolveResult, Solver};

/// Five-level epistemic status required by REQ-008 Phase 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimStatus {
    /// Deterministic board/move/ray/hand observation.
    ObservedFact,
    /// Structured causal hypothesis not yet verified by intervention.
    CausalHypothesis,
    /// Causally verified via counterfactual intervention + nominal solver.
    Verified,
    /// Falsified via counterfactual intervention + nominal solver.
    Refuted,
    /// Intervention could not be decided (budget exhaustion or illegal board).
    Undetermined,
}

impl ClaimStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ClaimStatus::ObservedFact => "observed_fact",
            ClaimStatus::CausalHypothesis => "causal_hypothesis",
            ClaimStatus::Verified => "verified",
            ClaimStatus::Refuted => "refuted",
            ClaimStatus::Undetermined => "undetermined",
        }
    }
}

/// Six generic causal factor categories required by REQ-008 Phase 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CausalFactorKind {
    /// Piece placement, sliding attack rays, and ray blocking.
    PiecePositionAndRays,
    /// Interposition square and interposed piece kind.
    InterpositionSquareAndKind,
    /// Hand piece acquisition and later reuse.
    HandAcquisitionAndReuse,
    /// Attacker and/or defender king movement and relative geometry.
    KingMovement,
    /// Pivot in the attacker's primary attack line / checking vector.
    AttackLinePivot,
    /// Necessary or sufficient condition tested via counterfactual isolation.
    NecessaryOrSufficientCondition,
}

impl CausalFactorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CausalFactorKind::PiecePositionAndRays => "piece_position_and_rays",
            CausalFactorKind::InterpositionSquareAndKind => "interposition_square_and_kind",
            CausalFactorKind::HandAcquisitionAndReuse => "hand_acquisition_and_reuse",
            CausalFactorKind::KingMovement => "king_movement",
            CausalFactorKind::AttackLinePivot => "attack_line_pivot",
            CausalFactorKind::NecessaryOrSufficientCondition => "necessary_or_sufficient_condition",
        }
    }
}

/// Scope of causal verification: explicitly separates a local single-position
/// counterfactual flip from a global necessity/sufficiency proof or a
/// multi-factor interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationScope {
    /// Descriptive observation or untested hypothesis.
    Observation,
    /// Single-position counterfactual intervention flipped the mate/escape verdict.
    LocalCounterfactualFlip,
    /// Verified necessary condition along the composed line.
    GlobalNecessity,
    /// Verified sufficient condition within the evaluated bound.
    GlobalSufficiency,
    /// Multiple factors jointly required (single factors insufficient alone).
    MultiFactorInteraction,
}

impl VerificationScope {
    pub fn as_str(self) -> &'static str {
        match self {
            VerificationScope::Observation => "observation",
            VerificationScope::LocalCounterfactualFlip => "local_counterfactual_flip",
            VerificationScope::GlobalNecessity => "global_necessity",
            VerificationScope::GlobalSufficiency => "global_sufficiency",
            VerificationScope::MultiFactorInteraction => "multi_factor_interaction",
        }
    }

    pub fn label_ja(self) -> &'static str {
        match self {
            VerificationScope::Observation => "観測・仮説",
            VerificationScope::LocalCounterfactualFlip => "局所反実仮想反転",
            VerificationScope::GlobalNecessity => "作意全体での必要条件",
            VerificationScope::GlobalSufficiency => "十分条件",
            VerificationScope::MultiFactorInteraction => "複数要因の相互作用",
        }
    }
}

/// One structured causal claim with explicit epistemic status, verification
/// scope, and evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CausalFinding {
    pub factor: CausalFactorKind,
    pub status: ClaimStatus,
    pub scope: VerificationScope,
    /// Human-readable statement of the fact, hypothesis, or verified causal link.
    pub statement: String,
    /// Deterministic evidence or counterfactual test summary.
    pub evidence: String,
}

/// Difference in sliding-piece reach and blocking between two positions for a
/// specific piece kind owned by `owner`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlidingRayDiff {
    pub owner: Color,
    pub kind: PieceKind,
    pub sakui_sq: Square,
    pub alt_sq: Square,
    /// Squares reachable along orthogonal/diagonal rays in `sakui` but not `alt`.
    pub lost_squares: Vec<Square>,
    /// Squares reachable along orthogonal/diagonal rays in `alt` but not `sakui`.
    pub gained_squares: Vec<Square>,
    /// Pieces blocking rays from `sakui_sq` (square, blocking piece).
    pub sakui_blockers: Vec<(Square, Piece)>,
    /// Pieces blocking rays from `alt_sq` (square, blocking piece).
    pub alt_blockers: Vec<(Square, Piece)>,
}

/// Structured comparison report between the composed move (`sakui[ply-1]`)
/// and an alternative move at `ply`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlternativeComparison {
    pub ply: usize,
    pub sakui_move: String,
    pub alt_move: String,
    /// Nominal remaining plies of the composed continuation from `ply`.
    pub sakui_nominal_plies: usize,
    /// Nominal remaining plies of the alternative continuation (if provided).
    pub alt_nominal_plies: Option<usize>,
    /// All extracted facts, hypotheses, and counterfactual verification outcomes.
    pub findings: Vec<CausalFinding>,
    /// Detailed sliding-ray diffs for displaced sliding pieces.
    pub ray_diffs: Vec<SlidingRayDiff>,
}

impl AlternativeComparison {
    pub fn count_by_status(&self, status: ClaimStatus) -> usize {
        self.findings.iter().filter(|f| f.status == status).count()
    }

    pub fn to_json(&self) -> String {
        let alt_nom = match self.alt_nominal_plies {
            Some(n) => n.to_string(),
            None => "null".to_string(),
        };
        let findings = self
            .findings
            .iter()
            .map(|f| {
                format!(
                    "{{\"factor\": {}, \"status\": {}, \"scope\": {}, \"statement\": {}, \"evidence\": {}}}",
                    json_str(f.factor.as_str()),
                    json_str(f.status.as_str()),
                    json_str(f.scope.as_str()),
                    json_str(&f.statement),
                    json_str(&f.evidence)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{{\"ply\": {}, \"sakui_move\": {}, \"alt_move\": {}, \"sakui_nominal_plies\": {}, \"alt_nominal_plies\": {alt_nom}, \"findings\": [{findings}]}}",
            self.ply,
            json_str(&self.sakui_move),
            json_str(&self.alt_move),
            self.sakui_nominal_plies
        )
    }
}

fn kind_ja(kind: PieceKind) -> &'static str {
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

fn hand_kind_ja(idx: usize) -> &'static str {
    match idx {
        0 => "歩",
        1 => "香",
        2 => "桂",
        3 => "銀",
        4 => "金",
        5 => "角",
        6 => "飛",
        _ => "?",
    }
}

fn is_sliding_piece(kind: PieceKind) -> bool {
    matches!(
        kind,
        PieceKind::Rook
            | PieceKind::Dragon
            | PieceKind::Bishop
            | PieceKind::Horse
            | PieceKind::Lance
    )
}

/// Ray directions `(df, dr)` for a sliding piece owned by `owner`.
fn sliding_dirs(kind: PieceKind, owner: Color) -> &'static [(i32, i32)] {
    match kind {
        PieceKind::Rook | PieceKind::Dragon => &[(1, 0), (-1, 0), (0, 1), (0, -1)],
        PieceKind::Bishop | PieceKind::Horse => &[(1, 1), (1, -1), (-1, 1), (-1, -1)],
        PieceKind::Lance => match owner {
            Color::Black => &[(0, -1)],
            Color::White => &[(0, 1)],
        },
        _ => &[],
    }
}

/// Compute all squares reachable along sliding rays from `sq` on `board`,
/// together with the first blocking piece on each ray.
pub fn sliding_reach_and_blockers(
    board: &Board,
    sq: Square,
    owner: Color,
    kind: PieceKind,
) -> (BTreeSet<Square>, Vec<(Square, Piece)>) {
    let mut reach = BTreeSet::new();
    let mut blockers = Vec::new();
    let sf = file_of(sq);
    let sr = rank_of(sq);
    for &(df, dr) in sliding_dirs(kind, owner) {
        let mut cf = sf + df;
        let mut cr = sr + dr;
        while let Some(nsq) = make_sq(cf, cr) {
            if let Some(p) = board.squares[nsq as usize] {
                blockers.push((nsq, p));
                if p.color != owner {
                    reach.insert(nsq);
                }
                break;
            }
            reach.insert(nsq);
            cf += df;
            cr += dr;
        }
    }
    (reach, blockers)
}

/// Compare two positions `sakui_pos` and `alt_pos` for displaced sliding
/// pieces of the same `(owner, kind)`.
fn diff_sliding_pieces(sakui_pos: &Board, alt_pos: &Board) -> Vec<SlidingRayDiff> {
    let mut diffs = Vec::new();
    for owner in [Color::Black, Color::White] {
        for kind in [
            PieceKind::Rook,
            PieceKind::Dragon,
            PieceKind::Bishop,
            PieceKind::Horse,
            PieceKind::Lance,
        ] {
            let mut s_sqs: Vec<Square> = Vec::new();
            let mut a_sqs: Vec<Square> = Vec::new();
            for sq in 0..81usize {
                if sakui_pos.squares[sq] == Some(Piece { color: owner, kind }) {
                    s_sqs.push(sq as Square);
                }
                if alt_pos.squares[sq] == Some(Piece { color: owner, kind }) {
                    a_sqs.push(sq as Square);
                }
            }
            // Match moved pieces when counts agree and exactly one moved.
            let only_s: Vec<Square> = s_sqs
                .iter()
                .copied()
                .filter(|sq| !a_sqs.contains(sq))
                .collect();
            let only_a: Vec<Square> = a_sqs
                .iter()
                .copied()
                .filter(|sq| !s_sqs.contains(sq))
                .collect();
            if only_s.len() == 1 && only_a.len() == 1 {
                let s_sq = only_s[0];
                let a_sq = only_a[0];
                let (s_reach, s_blockers) =
                    sliding_reach_and_blockers(sakui_pos, s_sq, owner, kind);
                let (a_reach, a_blockers) = sliding_reach_and_blockers(alt_pos, a_sq, owner, kind);
                let lost_squares: Vec<Square> = s_reach.difference(&a_reach).copied().collect();
                let gained_squares: Vec<Square> = a_reach.difference(&s_reach).copied().collect();
                diffs.push(SlidingRayDiff {
                    owner,
                    kind,
                    sakui_sq: s_sq,
                    alt_sq: a_sq,
                    lost_squares,
                    gained_squares,
                    sakui_blockers: s_blockers,
                    alt_blockers: a_blockers,
                });
            }
        }
    }
    diffs
}

/// Advance past an immediate recapture of an interposition so two interposition
/// branches are compared at their aligned post-recapture positions (when both
/// are immediately captured), or return the immediate post-move positions.
fn aligned_comparison_boards(
    parent: &Board,
    sakui_mv: Move,
    sakui_rest: &[Move],
    alt_mv: Move,
    alt_rest: Option<&[Move]>,
) -> (Board, Board, usize, usize) {
    let s1 = parent.apply(sakui_mv);
    let a1 = parent.apply(alt_mv);
    let s_recap = is_interposition(parent, sakui_mv)
        && sakui_rest
            .first()
            .is_some_and(|m| m.from.is_some() && m.to == sakui_mv.to);
    let a_recap = is_interposition(parent, alt_mv)
        && alt_rest
            .and_then(|r| r.first())
            .is_some_and(|m| m.from.is_some() && m.to == alt_mv.to);
    if s_recap && a_recap {
        let s2 = s1.apply(sakui_rest[0]);
        let a2 = a1.apply(alt_rest.unwrap()[0]);
        (s2, a2, 2, 2)
    } else if s_recap {
        // E.g. sakui is an interposition immediately captured (2 plies), while
        // alt is a king evasion (1 ply). Compare the post-recapture board of
        // sakui against `a1` (note: turn differs; we handle that explicitly
        // before running counterfactuals).
        let s2 = s1.apply(sakui_rest[0]);
        (s2, a1, 2, 1)
    } else {
        (s1, a1, 1, 1)
    }
}

/// Run a nominal `Solver` query from `board` with `max_plies` and `node_limit`,
/// automatically handling attacker-to-move vs defender-to-move.
fn query_nominal(
    solver: &mut Solver,
    board: &Board,
    attacker: Color,
    max_plies: usize,
    node_limit: u64,
) -> SolveResult {
    if board.turn == attacker {
        solver.solve_persistent(board, max_plies, node_limit)
    } else {
        solver.solve_defender_persistent(board, max_plies, node_limit)
    }
}

/// Rebuild a mutated `Board` via SFEN round-trip so cached Zobrist hashes and
/// king-square indices are 100% consistent.
fn rebuild_board(board: &Board) -> Option<Board> {
    Board::from_sfen(&board.to_sfen()).ok()
}

/// Validate that a counterfactually modified board is legal to solve:
/// defender king exists, and the side NOT to move is not in check.
fn is_counterfactual_board_legal(board: &Board, attacker: Color) -> bool {
    let defender = attacker.opp();
    if board.king_sq(defender).is_none() {
        return false;
    }
    // Side not to move cannot be in check.
    if in_check(board, board.turn.opp()) {
        return false;
    }
    // If defender is to move, defender must be in check (tsume-shogi invariant).
    if board.turn == defender && !in_check(board, defender) {
        return false;
    }
    true
}

/// Compare `sakui[ply - 1]` against `alt_move` at 1-based `ply` from `root`.
///
/// - `alt_pv`: optional verified continuation AFTER `alt_move` (i.e. `alt_pv[0]`
///   is the reply to `alt_move`). When supplied, enables hand-reuse tracking,
///   attack-line pivot detection, and counterfactual depth calibration.
/// - `cf_node_limit`: node budget per counterfactual verification query (`0`
///   disables solver interventions and keeps hypotheses as `CausalHypothesis`).
pub fn compare_alternative(
    root: &Board,
    sakui: &[Move],
    ply: usize,
    alt_move: Move,
    alt_pv: Option<&[Move]>,
    cf_node_limit: u64,
) -> Option<AlternativeComparison> {
    if ply == 0 || ply > sakui.len() {
        return None;
    }
    let mut parent = root.clone();
    for &mv in &sakui[..ply - 1] {
        parent = parent.try_apply(mv)?;
    }
    let sakui_mv = sakui[ply - 1];
    if sakui_mv == alt_move {
        return None;
    }
    // Verify `alt_move` is legal at `parent`.
    parent.try_apply(alt_move)?;

    let attacker = root.turn;
    let defender = attacker.opp();
    let sakui_rest = &sakui[ply..];

    // Nominal remaining plies from `ply`.
    let sakui_nominal_plies = if ply.is_multiple_of(2) && ply >= 2 {
        let mut atk_pos = root.clone();
        for &mv in &sakui[..ply - 2] {
            atk_pos = atk_pos.apply(mv);
        }
        let (f, _) = filter_pv(&atk_pos, &sakui[ply - 2..]);
        f.len().saturating_sub(1)
    } else {
        let (f, _) = filter_pv(&parent, &sakui[ply - 1..]);
        f.len()
    };

    let alt_nominal_plies = alt_pv.map(|pv| {
        if ply.is_multiple_of(2) && ply >= 2 {
            let mut atk_pos = root.clone();
            for &mv in &sakui[..ply - 2] {
                atk_pos = atk_pos.apply(mv);
            }
            let mut full = Vec::with_capacity(pv.len() + 2);
            full.push(sakui[ply - 2]);
            full.push(alt_move);
            full.extend_from_slice(pv);
            let (f, _) = filter_pv(&atk_pos, &full);
            f.len().saturating_sub(1)
        } else {
            let mut full = Vec::with_capacity(pv.len() + 1);
            full.push(alt_move);
            full.extend_from_slice(pv);
            let (f, _) = filter_pv(&parent, &full);
            f.len()
        }
    });

    let mut findings: Vec<CausalFinding> = Vec::new();

    // 1. Interposition square & kind analysis (Factor 2)
    let sakui_is_inter = is_interposition(&parent, sakui_mv);
    let alt_is_inter = is_interposition(&parent, alt_move);
    if sakui_is_inter || alt_is_inter {
        let s_kind = sakui_mv.drop_kind.or_else(|| {
            sakui_mv
                .from
                .and_then(|f| parent.squares[f as usize].map(|p| p.kind))
        });
        let a_kind = alt_move.drop_kind.or_else(|| {
            alt_move
                .from
                .and_then(|f| parent.squares[f as usize].map(|p| p.kind))
        });
        let stmt = match (sakui_is_inter, alt_is_inter) {
            (true, true) => {
                let mut parts = Vec::new();
                if sakui_mv.to != alt_move.to {
                    parts.push(format!(
                        "合駒地点が異なる（作意: {} / 代替: {}）",
                        sq_to_usi(sakui_mv.to),
                        sq_to_usi(alt_move.to)
                    ));
                } else {
                    parts.push(format!("合駒地点は同一（{}）", sq_to_usi(sakui_mv.to)));
                }
                if s_kind != a_kind {
                    parts.push(format!(
                        "合駒駒種が異なる（作意: {} / 代替: {}）",
                        s_kind.map(kind_ja).unwrap_or("?"),
                        a_kind.map(kind_ja).unwrap_or("?")
                    ));
                } else {
                    parts.push(format!(
                        "合駒駒種は同一（{}）",
                        s_kind.map(kind_ja).unwrap_or("?")
                    ));
                }
                parts.join("、")
            }
            (true, false) => format!(
                "作意 {} は合駒（{}）だが、代替 {} は非合駒応手（移動/捕獲）である",
                sakui_mv.to_usi(),
                s_kind.map(kind_ja).unwrap_or("?"),
                alt_move.to_usi()
            ),
            (false, true) => format!(
                "作意 {} は非合駒応手だが、代替 {} は合駒（{}）である",
                sakui_mv.to_usi(),
                alt_move.to_usi(),
                a_kind.map(kind_ja).unwrap_or("?")
            ),
            (false, false) => unreachable!(),
        };
        findings.push(CausalFinding {
            factor: CausalFactorKind::InterpositionSquareAndKind,
            status: ClaimStatus::ObservedFact,
            scope: VerificationScope::Observation,
            statement: stmt,
            evidence: format!("ply={ply}, sakui_inter={sakui_is_inter}, alt_inter={alt_is_inter}"),
        });
    }

    // Aligned post-move / post-recapture boards
    let (s_board, a_board, s_adv, a_adv) =
        aligned_comparison_boards(&parent, sakui_mv, sakui_rest, alt_move, alt_pv);

    // 2. Piece position, sliding rays, and blocking analysis (Factor 1)
    let ray_diffs = diff_sliding_pieces(&s_board, &a_board);
    for rd in &ray_diffs {
        let same_file = file_of(rd.sakui_sq) == file_of(rd.alt_sq);
        let same_rank = rank_of(rd.sakui_sq) == rank_of(rd.alt_sq);
        let gained_preview: Vec<String> = rd
            .gained_squares
            .iter()
            .take(6)
            .map(|&s| sq_to_usi(s))
            .collect();
        let lost_preview: Vec<String> = rd
            .lost_squares
            .iter()
            .take(6)
            .map(|&s| sq_to_usi(s))
            .collect();
        let axis_note = if same_file {
            "同筋・段違い（横利き段が変化）"
        } else if same_rank {
            "同段・筋違い（縦利き筋が変化）"
        } else {
            "筋・段ともに変化"
        };
        findings.push(CausalFinding {
            factor: CausalFactorKind::PiecePositionAndRays,
            status: ClaimStatus::ObservedFact,
            scope: VerificationScope::Observation,
            statement: format!(
                "{}の位置が {}（作意）と {}（代替）で異なり（{}）、代替側で新たに利く升 [{}]・失われる升 [{}] が生じる",
                kind_ja(rd.kind),
                sq_to_usi(rd.sakui_sq),
                sq_to_usi(rd.alt_sq),
                axis_note,
                gained_preview.join(","),
                lost_preview.join(",")
            ),
            evidence: format!(
                "sakui_blockers={}, alt_blockers={}",
                rd.sakui_blockers
                    .iter()
                    .map(|(sq, p)| format!("{}{}", sq_to_usi(*sq), kind_ja(p.kind)))
                    .collect::<Vec<_>>()
                    .join("/"),
                rd.alt_blockers
                    .iter()
                    .map(|(sq, p)| format!("{}{}", sq_to_usi(*sq), kind_ja(p.kind)))
                    .collect::<Vec<_>>()
                    .join("/")
            ),
        });
    }

    // 3. Hand acquisition & reuse analysis (Factor 3)
    let s_ah = s_board.hand(attacker);
    let a_ah = a_board.hand(attacker);
    let mut hand_diffs: Vec<(usize, i16)> = Vec::new();
    for idx in 0..7 {
        let delta = a_ah[idx] as i16 - s_ah[idx] as i16;
        if delta != 0 {
            hand_diffs.push((idx, delta));
        }
    }
    if !hand_diffs.is_empty() {
        let desc: Vec<String> = hand_diffs
            .iter()
            .map(|(idx, d)| {
                if *d > 0 {
                    format!("{}+{}", hand_kind_ja(*idx), d)
                } else {
                    format!("{}{}", hand_kind_ja(*idx), d)
                }
            })
            .collect();
        // Check whether any differing hand kind is dropped later in sakui or alt_pv.
        let mut reuse_notes: Vec<String> = Vec::new();
        for &(idx, _) in &hand_diffs {
            let hk = match idx {
                0 => PieceKind::Pawn,
                1 => PieceKind::Lance,
                2 => PieceKind::Knight,
                3 => PieceKind::Silver,
                4 => PieceKind::Gold,
                5 => PieceKind::Bishop,
                6 => PieceKind::Rook,
                _ => continue,
            };
            let used_in_sakui = sakui_rest.iter().any(|m| m.drop_kind == Some(hk));
            let used_in_alt = alt_pv.is_some_and(|pv| pv.iter().any(|m| m.drop_kind == Some(hk)));
            if used_in_sakui || used_in_alt {
                reuse_notes.push(format!(
                    "{}（作意再投入={}, 代替再投入={}）",
                    kind_ja(hk),
                    used_in_sakui,
                    used_in_alt
                ));
            }
        }
        findings.push(CausalFinding {
            factor: CausalFactorKind::HandAcquisitionAndReuse,
            status: ClaimStatus::ObservedFact,
            scope: VerificationScope::Observation,
            statement: format!("攻方持駒に差分がある（代替−作意: {}）", desc.join("・")),
            evidence: if reuse_notes.is_empty() {
                "後続手順での再投入差分なし".to_string()
            } else {
                reuse_notes.join("; ")
            },
        });
    }

    // 4. King movement & dual-king geometry (Factor 4)
    let s_dk = s_board.king_sq(defender);
    let a_dk = a_board.king_sq(defender);
    let s_ak = s_board.king_sq(attacker);
    let a_ak = a_board.king_sq(attacker);
    if s_dk != a_dk || s_ak != a_ak {
        findings.push(CausalFinding {
            factor: CausalFactorKind::KingMovement,
            status: ClaimStatus::ObservedFact,
            scope: VerificationScope::Observation,
            statement: format!(
                "玉位置が異なる（玉方玉: {} vs {} / 攻方玉: {} vs {}）",
                s_dk.map(sq_to_usi).unwrap_or_else(|| "-".to_string()),
                a_dk.map(sq_to_usi).unwrap_or_else(|| "-".to_string()),
                s_ak.map(sq_to_usi).unwrap_or_else(|| "-".to_string()),
                a_ak.map(sq_to_usi).unwrap_or_else(|| "-".to_string())
            ),
            evidence: format!("s_adv={s_adv}, a_adv={a_adv}"),
        });
    }

    // Also check if either king sits on a sliding ray in `alt_pv` or `sakui_rest`
    // (dual-king ray blocking observation).
    if let Some(ak_sq) = s_ak {
        let mut blocking_pieces = Vec::new();
        for sq in 0..81usize {
            if let Some(p) = s_board.squares[sq] {
                if p.color == attacker && is_sliding_piece(p.kind) {
                    let (_, blockers) =
                        sliding_reach_and_blockers(&s_board, sq as Square, p.color, p.kind);
                    if blockers.iter().any(|(bsq, _)| *bsq == ak_sq) {
                        blocking_pieces.push(format!(
                            "{}{}",
                            sq_to_usi(sq as Square),
                            kind_ja(p.kind)
                        ));
                    }
                }
            }
        }
        if !blocking_pieces.is_empty() {
            findings.push(CausalFinding {
                factor: CausalFactorKind::KingMovement,
                status: ClaimStatus::ObservedFact,
                scope: VerificationScope::Observation,
                statement: format!(
                    "作意側局面では攻方玉（{}）が自駒の遠距離利き（{}）を遮断している",
                    sq_to_usi(ak_sq),
                    blocking_pieces.join("・")
                ),
                evidence: format!("attacker_king={}", sq_to_usi(ak_sq)),
            });
        }
    }

    // 5. Attack-line pivot detection (Factor 5)
    if let Some(apv) = alt_pv {
        let s_next_atk = if s_adv == 2 {
            sakui_rest.get(2).copied()
        } else {
            sakui_rest.first().copied()
        };
        let a_next_atk = if a_adv == 2 {
            apv.get(2).copied()
        } else {
            apv.first().copied()
        };
        if let (Some(sm), Some(am)) = (s_next_atk, a_next_atk) {
            if sm != am {
                findings.push(CausalFinding {
                    factor: CausalFactorKind::AttackLinePivot,
                    status: ClaimStatus::ObservedFact,
                    scope: VerificationScope::Observation,
                    statement: format!(
                        "後続の攻め筋が分岐する（作意: {} / 代替: {}）",
                        sm.to_usi(),
                        am.to_usi()
                    ),
                    evidence: format!(
                        "sakui_nominal={sakui_nominal_plies}, alt_nominal={}",
                        alt_nominal_plies
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "unknown".to_string())
                    ),
                });
            }
        }
    }

    // 6. Counterfactual isolation & verification (Factor 6)
    // Only test single-factor counterfactuals when we have aligned turns
    // (`s_board.turn == a_board.turn`) and a concrete shorter alternative
    // (`alt_nom < sakui_nominal_plies`), so we test whether isolating a single
    // observed factor flips the outcome from `NoMateWithinDepth` (at `test_bound`)
    // to `Mate` (within `test_bound`).
    let shorter_alt = alt_nominal_plies.filter(|&a_nom| a_nom < sakui_nominal_plies);
    if let Some(alt_nom) = shorter_alt {
        // Depth remaining from `s_board` (which is `s_adv` plies after `parent`).
        // `sakui_nominal_plies` counts from `ply` (so from `s_board` it is
        // `sakui_nominal_plies - s_adv`, and `alt_nom` from `a_board` is
        // `alt_nom - a_adv`).
        if s_board.turn == a_board.turn && s_adv == a_adv && alt_nom > a_adv {
            let target_bound = alt_nom - a_adv;
            let mut solver = Solver::new(cf_node_limit);

            // Hypothesis & Counterfactual A: Sliding piece position isolation
            if ray_diffs.len() == 1 && hand_diffs.is_empty() && s_dk == a_dk && s_ak == a_ak {
                let rd = &ray_diffs[0];
                // Construct CF board: start from `s_board`, move ONLY the
                // sliding piece from `rd.sakui_sq` to `rd.alt_sq`.
                let mut raw_cf = s_board.clone();
                raw_cf.squares[rd.sakui_sq as usize] = None;
                raw_cf.squares[rd.alt_sq as usize] = Some(Piece {
                    color: rd.owner,
                    kind: rd.kind,
                });
                let cf_board = rebuild_board(&raw_cf).unwrap_or(raw_cf);
                let hyp_stmt = format!(
                    "{}の位置差（{}→{}）が{}手以内での早詰み成立の十分条件である",
                    kind_ja(rd.kind),
                    sq_to_usi(rd.sakui_sq),
                    sq_to_usi(rd.alt_sq),
                    alt_nom
                );
                if cf_node_limit == 0 {
                    findings.push(CausalFinding {
                        factor: CausalFactorKind::NecessaryOrSufficientCondition,
                        status: ClaimStatus::CausalHypothesis,
                        scope: VerificationScope::Observation,
                        statement: hyp_stmt,
                        evidence: "反実仮想予算0のため未検証".to_string(),
                    });
                } else if !is_counterfactual_board_legal(&cf_board, attacker) {
                    findings.push(CausalFinding {
                        factor: CausalFactorKind::NecessaryOrSufficientCondition,
                        status: ClaimStatus::Undetermined,
                        scope: VerificationScope::LocalCounterfactualFlip,
                        statement: hyp_stmt,
                        evidence: "反実仮想局面が非合法のため判定不能".to_string(),
                    });
                } else {
                    let base_res =
                        query_nominal(&mut solver, &s_board, attacker, target_bound, cf_node_limit);
                    let cf_res = query_nominal(
                        &mut solver,
                        &cf_board,
                        attacker,
                        target_bound,
                        cf_node_limit,
                    );
                    let (status, ev) = match (&base_res, &cf_res) {
                        (
                            SolveResult::NoMateWithinDepth { nodes: bn },
                            SolveResult::Mate { plies, nodes: cn, .. },
                        ) => (
                            ClaimStatus::Verified,
                            format!(
                                "作意局面は{target_bound}手以内不詰(nodes={bn})だが、{}のみ{}→{}へ移動した反実仮想局面は{}手で詰み(nodes={cn})",
                                kind_ja(rd.kind),
                                sq_to_usi(rd.sakui_sq),
                                sq_to_usi(rd.alt_sq),
                                plies
                            ),
                        ),
                        (
                            SolveResult::NoMateWithinDepth { nodes: bn },
                            SolveResult::NoMateWithinDepth { nodes: cn },
                        ) => (
                            ClaimStatus::Refuted,
                            format!(
                                "作意局面(nodes={bn})・反実仮想局面(nodes={cn})ともに{target_bound}手以内不詰（位置差のみでは不十分）"
                            ),
                        ),
                        (SolveResult::Mate { plies, .. }, _) => (
                            ClaimStatus::Refuted,
                            format!("作意局面自体が{plies}手（<={target_bound}）で詰むため前提不成立"),
                        ),
                        _ => (
                            ClaimStatus::Undetermined,
                            format!("予算内で未決定（base={base_res:?}, cf={cf_res:?}）"),
                        ),
                    };
                    findings.push(CausalFinding {
                        factor: CausalFactorKind::NecessaryOrSufficientCondition,
                        status,
                        scope: VerificationScope::LocalCounterfactualFlip,
                        statement: hyp_stmt,
                        evidence: ev,
                    });
                }
            }

            // Hypothesis & Counterfactual B: Hand difference isolation
            if !hand_diffs.is_empty() && ray_diffs.is_empty() && s_dk == a_dk && s_ak == a_ak {
                let mut raw_cf = s_board.clone();
                // Copy both hands from `a_board` while keeping board identical.
                raw_cf.hand_black = a_board.hand_black;
                raw_cf.hand_white = a_board.hand_white;
                let cf_board = rebuild_board(&raw_cf).unwrap_or(raw_cf);
                let hyp_stmt = format!(
                    "合駒駒種による持駒差分が{}手以内での早詰み成立の十分条件である",
                    alt_nom
                );
                if cf_node_limit == 0 {
                    findings.push(CausalFinding {
                        factor: CausalFactorKind::NecessaryOrSufficientCondition,
                        status: ClaimStatus::CausalHypothesis,
                        scope: VerificationScope::Observation,
                        statement: hyp_stmt,
                        evidence: "反実仮想予算0のため未検証".to_string(),
                    });
                } else if !is_counterfactual_board_legal(&cf_board, attacker) {
                    findings.push(CausalFinding {
                        factor: CausalFactorKind::NecessaryOrSufficientCondition,
                        status: ClaimStatus::Undetermined,
                        scope: VerificationScope::LocalCounterfactualFlip,
                        statement: hyp_stmt,
                        evidence: "反実仮想局面が非合法のため判定不能".to_string(),
                    });
                } else {
                    let base_res =
                        query_nominal(&mut solver, &s_board, attacker, target_bound, cf_node_limit);
                    let cf_res = query_nominal(
                        &mut solver,
                        &cf_board,
                        attacker,
                        target_bound,
                        cf_node_limit,
                    );
                    let (status, ev) = match (&base_res, &cf_res) {
                        (
                            SolveResult::NoMateWithinDepth { nodes: bn },
                            SolveResult::Mate { plies, nodes: cn, .. },
                        ) => (
                            ClaimStatus::Verified,
                            format!(
                                "盤面同一のまま持駒のみ代替側へ置換した反実仮想局面で{target_bound}手以内不詰(nodes={bn})→{}手詰(nodes={cn})へ反転",
                                plies
                            ),
                        ),
                        (
                            SolveResult::NoMateWithinDepth { nodes: bn },
                            SolveResult::NoMateWithinDepth { nodes: cn },
                        ) => (
                            ClaimStatus::Refuted,
                            format!(
                                "持駒のみ置換しても{target_bound}手以内不詰のまま(base_nodes={bn}, cf_nodes={cn})"
                            ),
                        ),
                        (SolveResult::Mate { plies, .. }, _) => (
                            ClaimStatus::Refuted,
                            format!("作意局面自体が{plies}手（<={target_bound}）で詰むため前提不成立"),
                        ),
                        _ => (
                            ClaimStatus::Undetermined,
                            format!("予算内で未決定（base={base_res:?}, cf={cf_res:?}）"),
                        ),
                    };
                    findings.push(CausalFinding {
                        factor: CausalFactorKind::NecessaryOrSufficientCondition,
                        status,
                        scope: VerificationScope::LocalCounterfactualFlip,
                        statement: hyp_stmt,
                        evidence: ev,
                    });
                }
            }

            // When multiple factors change simultaneously (e.g., piece position
            // AND hand/king differ), test each factor in isolation to distinguish
            // necessary vs sufficient conditions.
            if !ray_diffs.is_empty() && (!hand_diffs.is_empty() || s_dk != a_dk || s_ak != a_ak) {
                let rd = &ray_diffs[0];
                findings.push(CausalFinding {
                    factor: CausalFactorKind::PiecePositionAndRays,
                    status: ClaimStatus::CausalHypothesis,
            scope: VerificationScope::Observation,
                    statement: format!(
                        "{}の位置差（{}→{}）と他要因（持駒/玉位置）の複合が手数差（{}手 vs {}手）に寄与している可能性",
                        kind_ja(rd.kind),
                        sq_to_usi(rd.sakui_sq),
                        sq_to_usi(rd.alt_sq),
                        sakui_nominal_plies,
                        alt_nom
                    ),
                    evidence: "複合変化のため単独反実仮想で分離検証が必要".to_string(),
                });
            }
        } else if !ray_diffs.is_empty() {
            // Different turn alignment (e.g. interposition+recapture vs king move):
            // record as explicit CausalHypothesis rather than overclaiming Verified.
            let rd = &ray_diffs[0];
            findings.push(CausalFinding {
                factor: CausalFactorKind::PiecePositionAndRays,
                status: ClaimStatus::CausalHypothesis,
            scope: VerificationScope::Observation,
                statement: format!(
                    "{}の位置差（作意: {} / 代替: {}）が攻め筋と詰み手数差（{}手 vs {}手）に影響している仮説",
                    kind_ja(rd.kind),
                    sq_to_usi(rd.sakui_sq),
                    sq_to_usi(rd.alt_sq),
                    sakui_nominal_plies,
                    alt_nom
                ),
                evidence: format!(
                    "手番・手数進行が異なる比較（s_adv={s_adv}, a_adv={a_adv}）のため仮説段階を維持"
                ),
            });
        }
    }

    // Keep attackers_of import live for ray-control inspection when needed
    let _ = attackers_of;

    Some(AlternativeComparison {
        ply,
        sakui_move: sakui_mv.to_usi(),
        alt_move: alt_move.to_usi(),
        sakui_nominal_plies,
        alt_nominal_plies,
        findings,
        ray_diffs,
    })
}

/// Test a specific counterfactual hypothesis about a single sliding-piece move
/// or blocker removal at an arbitrary position `board`:
/// "Does replacing `piece` at `from_sq` with `to_sq` (or removing a blocker at
/// `remove_sq`) flip mate within `bound` nominal plies?"
///
/// This is a completely generic counterfactual probe usable for e.g. testing
/// why an attacker move fails in one rook configuration (`3g` blocked by `2g`
/// king) while succeeding in another (`3h` unblocked on rank `h`).
pub fn verify_piece_relocation_counterfactual(
    board: &Board,
    attacker: Color,
    from_sq: Square,
    to_sq: Square,
    bound: usize,
    node_limit: u64,
) -> CausalFinding {
    let Some(piece) = board.squares[from_sq as usize] else {
        return CausalFinding {
            factor: CausalFactorKind::NecessaryOrSufficientCondition,
            status: ClaimStatus::Undetermined,
            scope: VerificationScope::LocalCounterfactualFlip,
            statement: format!(
                "{}に駒が存在しないため移動反実仮想を適用不可",
                sq_to_usi(from_sq)
            ),
            evidence: "empty_source_square".to_string(),
        };
    };
    if board.squares[to_sq as usize].is_some() {
        return CausalFinding {
            factor: CausalFactorKind::NecessaryOrSufficientCondition,
            status: ClaimStatus::Undetermined,
            scope: VerificationScope::LocalCounterfactualFlip,
            statement: format!(
                "{}が占有されているため{}の移動反実仮想を適用不可",
                sq_to_usi(to_sq),
                kind_ja(piece.kind)
            ),
            evidence: "occupied_target_square".to_string(),
        };
    }
    let mut raw_cf = board.clone();
    raw_cf.squares[from_sq as usize] = None;
    raw_cf.squares[to_sq as usize] = Some(piece);
    let cf = rebuild_board(&raw_cf).unwrap_or(raw_cf);
    let stmt = format!(
        "{}を{}から{}へ移すと{}手以内の詰み成否が反転する",
        kind_ja(piece.kind),
        sq_to_usi(from_sq),
        sq_to_usi(to_sq),
        bound
    );
    if !is_counterfactual_board_legal(&cf, attacker) {
        return CausalFinding {
            factor: CausalFactorKind::NecessaryOrSufficientCondition,
            status: ClaimStatus::Undetermined,
            scope: VerificationScope::LocalCounterfactualFlip,
            statement: stmt,
            evidence: "counterfactual_board_illegal".to_string(),
        };
    }
    let mut solver = Solver::new(node_limit);
    let base_res = query_nominal(&mut solver, board, attacker, bound, node_limit);
    let cf_res = query_nominal(&mut solver, &cf, attacker, bound, node_limit);
    match (&base_res, &cf_res) {
        (
            SolveResult::NoMateWithinDepth { nodes: bn },
            SolveResult::Mate {
                plies, nodes: cn, ..
            },
        ) => CausalFinding {
            factor: CausalFactorKind::NecessaryOrSufficientCondition,
            status: ClaimStatus::Verified,
            scope: VerificationScope::LocalCounterfactualFlip,
            statement: stmt,
            evidence: format!(
                "元局面は{bound}手以内不詰(nodes={bn})、{}→{}移動局面は{}手詰(nodes={cn})",
                sq_to_usi(from_sq),
                sq_to_usi(to_sq),
                plies
            ),
        },
        (
            SolveResult::Mate {
                plies, nodes: bn, ..
            },
            SolveResult::NoMateWithinDepth { nodes: cn },
        ) => CausalFinding {
            factor: CausalFactorKind::NecessaryOrSufficientCondition,
            status: ClaimStatus::Verified,
            scope: VerificationScope::LocalCounterfactualFlip,
            statement: stmt,
            evidence: format!(
                "元局面は{}手詰(nodes={bn})、{}→{}移動局面は{bound}手以内不詰(nodes={cn})",
                plies,
                sq_to_usi(from_sq),
                sq_to_usi(to_sq)
            ),
        },
        (SolveResult::NoMateWithinDepth { .. }, SolveResult::NoMateWithinDepth { .. })
        | (SolveResult::Mate { .. }, SolveResult::Mate { .. }) => CausalFinding {
            factor: CausalFactorKind::NecessaryOrSufficientCondition,
            status: ClaimStatus::Refuted,
            scope: VerificationScope::LocalCounterfactualFlip,
            statement: stmt,
            evidence: format!("成否反転せず（base={base_res:?}, cf={cf_res:?}）"),
        },
        _ => CausalFinding {
            factor: CausalFactorKind::NecessaryOrSufficientCondition,
            status: ClaimStatus::Undetermined,
            scope: VerificationScope::LocalCounterfactualFlip,
            statement: stmt,
            evidence: format!("予算内で未決定（base={base_res:?}, cf={cf_res:?}）"),
        },
    }
}

/// Test multi-factor interaction between sliding-piece position (`from_sq -> to_sq`)
/// and hand state (`alt_board`'s hands) on `base_board` at `bound` plies.
///
/// Explicitly separates:
/// 1. Factor A alone (piece relocation only)
/// 2. Factor B alone (hand substitution only)
/// 3. Joint A + B (both applied simultaneously)
///
/// This distinguishes single-factor sufficiency from true multi-factor
/// interaction (`VerificationScope::MultiFactorInteraction`).
pub fn verify_multi_factor_interaction(
    base_board: &Board,
    alt_board: &Board,
    attacker: Color,
    from_sq: Square,
    to_sq: Square,
    bound: usize,
    node_limit: u64,
) -> Vec<CausalFinding> {
    let mut out = Vec::new();
    let Some(piece) = base_board.squares[from_sq as usize] else {
        return out;
    };
    let mut solver = Solver::new(node_limit);
    let base_res = query_nominal(&mut solver, base_board, attacker, bound, node_limit);

    // Factor A alone: relocate piece only
    let mut raw_a = base_board.clone();
    raw_a.squares[from_sq as usize] = None;
    raw_a.squares[to_sq as usize] = Some(piece);
    let cf_a = rebuild_board(&raw_a).unwrap_or(raw_a);
    let res_a = if is_counterfactual_board_legal(&cf_a, attacker) {
        Some(query_nominal(
            &mut solver,
            &cf_a,
            attacker,
            bound,
            node_limit,
        ))
    } else {
        None
    };

    // Factor B alone: copy hands only
    let mut raw_b = base_board.clone();
    raw_b.hand_black = alt_board.hand_black;
    raw_b.hand_white = alt_board.hand_white;
    let cf_b = rebuild_board(&raw_b).unwrap_or(raw_b);
    let res_b = if is_counterfactual_board_legal(&cf_b, attacker) {
        Some(query_nominal(
            &mut solver,
            &cf_b,
            attacker,
            bound,
            node_limit,
        ))
    } else {
        None
    };

    // Joint A + B
    let mut raw_ab = cf_a.clone();
    raw_ab.hand_black = alt_board.hand_black;
    raw_ab.hand_white = alt_board.hand_white;
    let cf_ab = rebuild_board(&raw_ab).unwrap_or(raw_ab);
    let res_ab = if is_counterfactual_board_legal(&cf_ab, attacker) {
        Some(query_nominal(
            &mut solver,
            &cf_ab,
            attacker,
            bound,
            node_limit,
        ))
    } else {
        None
    };

    let base_no = matches!(base_res, SolveResult::NoMateWithinDepth { .. });
    let a_mate = matches!(res_a, Some(SolveResult::Mate { .. }));
    let b_mate = matches!(res_b, Some(SolveResult::Mate { .. }));
    let ab_mate = matches!(res_ab, Some(SolveResult::Mate { .. }));

    let (status, scope, stmt) = if base_no && !a_mate && !b_mate && ab_mate {
        (
            ClaimStatus::Verified,
            VerificationScope::MultiFactorInteraction,
            format!(
                "{}位置（{}→{}）単独・持駒単独では{bound}手以内不詰のままだが、両要因の複合で詰みへ反転する（相互作用）",
                kind_ja(piece.kind),
                sq_to_usi(from_sq),
                sq_to_usi(to_sq)
            ),
        )
    } else if base_no && (a_mate || b_mate) {
        (
            ClaimStatus::Verified,
            VerificationScope::LocalCounterfactualFlip,
            format!(
                "単独要因介入で{bound}手以内詰みへ反転（位置単独={a_mate}, 持駒単独={b_mate}, 複合={ab_mate}）"
            ),
        )
    } else if base_no
        && matches!(res_a, Some(SolveResult::NoMateWithinDepth { .. }))
        && matches!(res_b, Some(SolveResult::NoMateWithinDepth { .. }))
        && matches!(res_ab, Some(SolveResult::NoMateWithinDepth { .. }))
    {
        (
            ClaimStatus::Refuted,
            VerificationScope::MultiFactorInteraction,
            format!(
                "{}位置（{}→{}）・持駒・両複合のいずれでも{bound}手以内不詰のまま（別要因が必要）",
                kind_ja(piece.kind),
                sq_to_usi(from_sq),
                sq_to_usi(to_sq)
            ),
        )
    } else {
        (
            ClaimStatus::Undetermined,
            VerificationScope::MultiFactorInteraction,
            format!(
                "{}位置（{}→{}）と持駒の相互作用検証は予算内未確定",
                kind_ja(piece.kind),
                sq_to_usi(from_sq),
                sq_to_usi(to_sq)
            ),
        )
    };
    out.push(CausalFinding {
        factor: CausalFactorKind::NecessaryOrSufficientCondition,
        status,
        scope,
        statement: stmt,
        evidence: format!("base={base_res:?}, A_only={res_a:?}, B_only={res_b:?}, AB={res_ab:?}"),
    });
    out
}

/// Generic counterfactual necessity analysis for a detected [`crate::structure::SwitchbackMotif`]:
/// tests whether leaving the origin (`ply_start`) and returning to the origin (`ply_end`)
/// are necessary within the remaining sakui length (作意手数).
pub fn analyze_switchback_necessity(
    root: &Board,
    sakui: &[Move],
    sb: &crate::structure::SwitchbackMotif,
    node_limit: u64,
) -> Vec<CausalFinding> {
    let mut out = Vec::new();
    let mut positions = Vec::with_capacity(sakui.len() + 1);
    let mut cur = root.clone();
    positions.push(cur.clone());
    for &mv in sakui {
        let Some(next) = cur.try_apply(mv) else {
            return out;
        };
        cur = next;
        positions.push(cur.clone());
    }
    let attacker = root.turn;
    let mut solver = Solver::new(node_limit);

    // Check return-ply necessity (`sb.ply_end`).
    if sb.ply_end >= 1 && sb.ply_end <= sakui.len() {
        let idx = sb.ply_end - 1;
        let pos = &positions[idx];
        let chosen = sakui[idx];
        let (filtered, _) = filter_pv(pos, &sakui[idx..]);
        let rem = filtered.len();

        if sb.ply_end % 2 == 1 {
            // Attacker return move: check if any OTHER checking move (not returning
            // to `origin`) mates within `rem` plies.
            let checks = crate::movegen::checking_moves(pos);
            let mut other_mating = 0usize;
            let mut other_unknown = 0usize;
            let mut other_tested = 0usize;
            for mv in checks {
                if mv == chosen {
                    continue;
                }
                other_tested += 1;
                if node_limit == 0 {
                    other_unknown += 1;
                    continue;
                }
                let child = pos.apply(mv);
                match solver.solve_defender_persistent(&child, rem.saturating_sub(1), node_limit) {
                    SolveResult::Mate { .. } => other_mating += 1,
                    SolveResult::NoMateWithinDepth { .. } => {}
                    SolveResult::Unknown { .. } => other_unknown += 1,
                }
            }
            let (status, scope, stmt) = if node_limit == 0 {
                (
                    ClaimStatus::CausalHypothesis,
                    VerificationScope::Observation,
                    format!(
                        "{}手目の帰還手 {}（{}へ帰還）が作意手数維持に必要である仮説",
                        sb.ply_end,
                        chosen.to_usi(),
                        sb.origin
                    ),
                )
            } else if other_unknown == 0 && other_mating == 0 {
                (
                    ClaimStatus::Verified,
                    VerificationScope::GlobalNecessity,
                    format!(
                        "{}手目の帰還手 {}（{}へのスイッチバック帰還）は残り{}手以内で詰む唯一の王手である（他{}手はすべて不詰）",
                        sb.ply_end,
                        chosen.to_usi(),
                        sb.origin,
                        rem,
                        other_tested
                    ),
                )
            } else if other_mating > 0 {
                (
                    ClaimStatus::Refuted,
                    VerificationScope::GlobalNecessity,
                    format!(
                        "{}手目の帰還手 {} 以外にも残り{}手以内で詰む王手が{}手存在する",
                        sb.ply_end,
                        chosen.to_usi(),
                        rem,
                        other_mating
                    ),
                )
            } else {
                (
                    ClaimStatus::Undetermined,
                    VerificationScope::GlobalNecessity,
                    format!(
                        "{}手目の帰還手 {} の唯一性は予算内未確定（未決定={}手）",
                        sb.ply_end,
                        chosen.to_usi(),
                        other_unknown
                    ),
                )
            };
            out.push(CausalFinding {
                factor: CausalFactorKind::KingMovement,
                status,
                scope,
                statement: stmt,
                evidence: format!(
                    "ply={}, role={}, tested={}, mating={}, unknown={}",
                    sb.ply_end,
                    sb.role.as_str(),
                    other_tested,
                    other_mating,
                    other_unknown
                ),
            });
        } else if idx >= 1 {
            // Defender return move: verify whether returning to `origin` is the
            // unique non-futile longest defence (all other evasions are futile
            // interpositions or shorter mates).
            let (detail, _) = crate::analysis_gen::measure_defence_branches(
                &positions[idx - 1],
                &sakui[idx - 1..],
                node_limit.max(10_000),
                6,
            );
            let (status, scope, stmt) = if detail.equal_length == Some(0) {
                (
                    ClaimStatus::Verified,
                    VerificationScope::GlobalNecessity,
                    format!(
                        "{}手目の帰還手 {}（{}への玉方帰還）は実質的な最長応手として一意である（他{}手はすべて早詰みまたはREQ-002無駄合 {}手）",
                        sb.ply_end,
                        chosen.to_usi(),
                        sb.origin,
                        detail.branches.len(),
                        detail.futile_interpositions
                    ),
                )
            } else if let Some(elv) = detail.equal_length {
                (
                    ClaimStatus::Refuted,
                    VerificationScope::GlobalNecessity,
                    format!(
                        "{}手目の帰還手 {} には同手数の本質的変化が{}手存在する",
                        sb.ply_end,
                        chosen.to_usi(),
                        elv
                    ),
                )
            } else {
                (
                    ClaimStatus::Undetermined,
                    VerificationScope::GlobalNecessity,
                    format!(
                        "{}手目の帰還手 {} の最長一意性は予算内未確定",
                        sb.ply_end,
                        chosen.to_usi()
                    ),
                )
            };
            out.push(CausalFinding {
                factor: CausalFactorKind::KingMovement,
                status,
                scope,
                statement: stmt,
                evidence: format!(
                    "ply={}, role={}, chosen_total={}, elv={:?}, futile={}",
                    sb.ply_end,
                    sb.role.as_str(),
                    detail.chosen_total,
                    detail.equal_length,
                    detail.futile_interpositions
                ),
            });
        }
    }
    let _ = attacker;
    out
}

/// Render a human-readable Japanese explanation strictly separating observed facts,
/// verified causal links (with verification scope), refuted hypotheses, unverified
/// hypotheses, and undetermined items. Uses the unified term 「作意手数」.
pub fn render_japanese_explanation(
    work_id: &str,
    sakui: &[Move],
    structure: Option<&crate::structure::LineStructure>,
    comparisons: &[AlternativeComparison],
    extra_findings: &[CausalFinding],
) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# 作品解説レポート: {work_id}（作意手数 {}手）",
        sakui.len()
    );
    let _ = writeln!(
        out,
        "- 作意手順（USI）: `{}`",
        sakui
            .iter()
            .map(|m| m.to_usi())
            .collect::<Vec<_>>()
            .join(" ")
    );

    if let Some(st) = structure {
        let _ = writeln!(out, "\n## 1. 構造・モチーフ（観測事実）");
        if st.dual_king_switchback {
            let _ = writeln!(
                out,
                "- **双玉スイッチバック**を検出（攻方玉・玉方玉の双方が初期位置へ帰還）"
            );
        }
        for sb in &st.switchbacks {
            let _ = writeln!(out, "- {}", sb.observation);
        }
        for t in &st.tesuji {
            let _ = writeln!(out, "- [{}] {}", t.name, t.observation);
        }
    }

    let mut verified = Vec::new();
    let mut observed = Vec::new();
    let mut hypotheses = Vec::new();
    let mut refuted = Vec::new();
    let mut undetermined = Vec::new();

    for cmp in comparisons {
        let prefix = format!(
            "{}手目（作意 {} [{}手] vs 代替 {} [{}手]）",
            cmp.ply,
            cmp.sakui_move,
            cmp.sakui_nominal_plies,
            cmp.alt_move,
            cmp.alt_nominal_plies
                .map(|n| n.to_string())
                .unwrap_or_else(|| "未計測".to_string())
        );
        for f in &cmp.findings {
            let entry = format!(
                "{prefix}: [{} / {}] {}（根拠: {}）",
                f.factor.as_str(),
                f.scope.label_ja(),
                f.statement,
                f.evidence
            );
            match f.status {
                ClaimStatus::Verified => verified.push(entry),
                ClaimStatus::ObservedFact => observed.push(entry),
                ClaimStatus::CausalHypothesis => hypotheses.push(entry),
                ClaimStatus::Refuted => refuted.push(entry),
                ClaimStatus::Undetermined => undetermined.push(entry),
            }
        }
    }
    for f in extra_findings {
        let entry = format!(
            "[{} / {}] {}（根拠: {}）",
            f.factor.as_str(),
            f.scope.label_ja(),
            f.statement,
            f.evidence
        );
        match f.status {
            ClaimStatus::Verified => verified.push(entry),
            ClaimStatus::ObservedFact => observed.push(entry),
            ClaimStatus::CausalHypothesis => hypotheses.push(entry),
            ClaimStatus::Refuted => refuted.push(entry),
            ClaimStatus::Undetermined => undetermined.push(entry),
        }
    }

    let sections = [
        ("## 2. 検証済みの因果関係（Verified）", &verified),
        ("## 3. 観測事実（ObservedFact）", &observed),
        ("## 4. 反証された仮説（Refuted）", &refuted),
        ("## 5. 仮説（CausalHypothesis・未検証）", &hypotheses),
        ("## 6. 未確定事項（Undetermined）", &undetermined),
    ];
    for (title, items) in sections {
        if !items.is_empty() {
            let _ = writeln!(out, "\n{title}");
            for item in items {
                let _ = writeln!(out, "- {item}");
            }
        }
    }
    out
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
