//! Structural abstraction of composed lines and extended tesuji
//! recognition (REQ-008 stage 3).
//!
//! This module completes the remaining structural-analysis
//! requirements of REQ-008 without touching search or semantics:
//!
//! 1. **State transformations ([`StateTransform`])**: deterministic
//!    net changes across a ply span (defender-king displacement,
//!    attacker/defender hand deltas, captures, drops, promotions).
//! 2. **Repetition / periodic motif detection ([`RepetitionMotif`])**:
//!    translation-invariant detection of repeated even-ply
//!    sequences (2..=16-ply chases, staircases, pendulums, cyclic
//!    themes), starting on attacker plies and free of overlapping
//!    coverage.
//! 3. **Substructure segmentation ([`SubstructureSegment`])**:
//!    deterministic extraction of structural blocks (`repetition_block`,
//!    `capture_reuse_chain`, `forced_skeleton`, `mating_net`) with
//!    explicit 1-based ply spans, fact-layer backing, and per-segment
//!    state transformations.
//! 4. **Extended tesuji recognition ([`TesujiHit`])**: deterministic,
//!    observation-backed detection of the five classical tesuji named
//!    in REQ-008:
//!    - `捨駒` (`sacrifice`)
//!    - `不成` (`non_promotion`)
//!    - `限定打` (`limited_drop`)
//!    - `邪魔駒消去` (`clearance`)
//!    - `打歩詰回避` (`uchifuzume_avoidance`)
//!
//! Every entry is derived strictly from verified legal board replay
//! and move generation (`scan_fact` / `full_enumeration`); nothing
//! here fabricates unproven necessity or artistic claims.

use crate::analysis::BackingKind;
use crate::analysis_gen::scan_line;
use crate::board::{file_of, make_sq, rank_of, sq_to_usi, Board, Move, Square};
use crate::movegen::{checking_moves, in_check, is_mated, legal_moves};
use crate::piece::{Color, HandKind, PieceKind};

/// Net state transformation over a 1-based inclusive ply span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateTransform {
    pub ply_start: usize,
    pub ply_end: usize,
    pub king_start: Option<String>,
    pub king_end: Option<String>,
    /// Defender king displacement `(dx_right, dy_down)` in internal
    /// board coordinates (`file_of(end) - file_of(start)` where
    /// `0 = 9筋, 8 = 1筋`, and `rank_of(end) - rank_of(start)` where
    /// `0 = 1段, 8 = 9段`).
    pub king_delta: (i32, i32),
    /// Net hand change for the attacker, indexed by `HandKind`.
    pub attacker_hand_delta: [i16; 7],
    /// Net hand change for the defender, indexed by `HandKind`.
    pub defender_hand_delta: [i16; 7],
    pub captures: usize,
    pub drops: usize,
    pub promotions: usize,
}

/// One detected periodic motif (exact or translated repetition).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepetitionMotif {
    pub ply_start: usize,
    pub ply_end: usize,
    /// Period length in plies (even integer in `2..=16`).
    pub period_plies: usize,
    /// Number of consecutive cycles (`>= 2`).
    pub repetitions: usize,
    /// Defender king displacement per cycle `(dx_right, dy_down)`.
    pub king_step_delta: (i32, i32),
    /// Fact-layer observation describing the repeated pattern.
    pub observation: String,
}

/// One structural segment of the composed line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubstructureSegment {
    /// Segment kind: `"repetition_block"`, `"capture_reuse_chain"`,
    /// `"forced_skeleton"`, or `"mating_net"`.
    pub kind: String,
    pub ply_start: usize,
    pub ply_end: usize,
    pub backing: BackingKind,
    pub summary: String,
    pub transform: StateTransform,
}

/// One fact-backed tesuji observation at a specific ply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TesujiHit {
    pub ply: usize,
    /// Machine-readable kind: `"sacrifice"`, `"non_promotion"`,
    /// `"limited_drop"`, `"clearance"`, or `"uchifuzume_avoidance"`.
    pub kind: String,
    /// Japanese tesuji name (`捨駒`, `不成`, `限定打`, `邪魔駒消去`,
    /// `打歩詰回避`).
    pub name: String,
    /// Deterministic fact-layer observation justifying the hit.
    pub observation: String,
}

/// Entity role for a detected switchback motif (leaving an origin square
/// and returning to it after at least 2 moves).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SwitchbackRole {
    AttackerKing,
    DefenderKing,
    Piece,
}

impl SwitchbackRole {
    pub fn as_str(self) -> &'static str {
        match self {
            SwitchbackRole::AttackerKing => "attacker_king",
            SwitchbackRole::DefenderKing => "defender_king",
            SwitchbackRole::Piece => "piece",
        }
    }
}

/// One detected switchback motif: a tracked entity (attacker king, defender
/// king, or an individual board piece) leaves `origin` and returns to `origin`
/// after at least two moves (`steps >= 2`, `max_chebyshev_dist >= 1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchbackMotif {
    pub role: SwitchbackRole,
    /// Piece kind at return (e.g. `King`, `Rook`, `Knight`).
    pub piece_kind: String,
    /// 1-based ply when the entity left `origin`.
    pub ply_start: usize,
    /// 1-based ply when the entity returned to `origin`.
    pub ply_end: usize,
    /// Origin square in USI (e.g. `"3f"`, `"3d"`).
    pub origin: String,
    /// Sequence of squares visited, starting and ending at `origin`.
    pub visited: Vec<String>,
    /// Number of moves made by this entity in the excursion (`>= 2`).
    pub steps: usize,
    /// Maximum Chebyshev distance from `origin` reached during the excursion.
    pub max_chebyshev_dist: i32,
    /// Deterministic fact-layer observation.
    pub observation: String,
}

/// Top-level structural abstraction attached to an analysis record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineStructure {
    pub total_transform: StateTransform,
    pub repetitions: Vec<RepetitionMotif>,
    pub segments: Vec<SubstructureSegment>,
    pub tesuji: Vec<TesujiHit>,
    /// Switchback motifs detected for attacker king, defender king, and
    /// individual board pieces.
    pub switchbacks: Vec<SwitchbackMotif>,
    /// Composite motif: true iff both attacker king and defender king
    /// exhibit a verified switchback in this line.
    pub dual_king_switchback: bool,
}

/// Replay `line` from `board` using checked legality (`Board::try_apply`),
/// returning `None` if `line` is empty or any move is illegal.
fn checked_line_positions(board: &Board, line: &[Move]) -> Option<Vec<Board>> {
    if line.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(line.len() + 1);
    let mut pos = board.clone();
    out.push(pos.clone());
    for &mv in line {
        pos = pos.try_apply(mv)?;
        out.push(pos.clone());
    }
    Some(out)
}

/// Compute the state transformation over the 1-based inclusive span
/// `ply_start..=ply_end`.
fn compute_transform(
    positions: &[Board],
    line: &[Move],
    attacker: Color,
    ply_start: usize,
    ply_end: usize,
) -> StateTransform {
    assert!(
        ply_start >= 1 && ply_start <= ply_end && ply_end < positions.len(),
        "invalid ply span {ply_start}..={ply_end}"
    );
    let defender = attacker.opp();
    let start_pos = &positions[ply_start - 1];
    let end_pos = &positions[ply_end];
    let ks = start_pos.king_sq(defender);
    let ke = end_pos.king_sq(defender);
    let king_delta = match (ks, ke) {
        (Some(a), Some(b)) => (file_of(b) - file_of(a), rank_of(b) - rank_of(a)),
        _ => (0, 0),
    };
    let mut attacker_hand_delta = [0i16; 7];
    let mut defender_hand_delta = [0i16; 7];
    let ah_start = start_pos.hand(attacker);
    let ah_end = end_pos.hand(attacker);
    let dh_start = start_pos.hand(defender);
    let dh_end = end_pos.hand(defender);
    for i in 0..7 {
        attacker_hand_delta[i] = ah_end[i] as i16 - ah_start[i] as i16;
        defender_hand_delta[i] = dh_end[i] as i16 - dh_start[i] as i16;
    }
    let mut captures = 0usize;
    let mut drops = 0usize;
    let mut promotions = 0usize;
    for idx in (ply_start - 1)..ply_end {
        let mv = line[idx];
        if mv.from.is_none() {
            drops += 1;
        } else if positions[idx].squares[mv.to as usize].is_some() {
            captures += 1;
        }
        if mv.promote {
            promotions += 1;
        }
    }
    StateTransform {
        ply_start,
        ply_end,
        king_start: ks.map(sq_to_usi),
        king_end: ke.map(sq_to_usi),
        king_delta,
        attacker_hand_delta,
        defender_hand_delta,
        captures,
        drops,
        promotions,
    }
}

/// Translation-invariant step signature for periodic motif detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StepSig {
    defender: bool,
    piece_kind: PieceKind,
    is_drop: bool,
    promote: bool,
    move_df: i32,
    move_dr: i32,
    rel_king_df: i32,
    rel_king_dr: i32,
    king_df: i32,
    king_dr: i32,
}

fn build_step_sigs(positions: &[Board], line: &[Move], defender: Color) -> Vec<StepSig> {
    let mut sigs = Vec::with_capacity(line.len());
    for (idx, &mv) in line.iter().enumerate() {
        let before = &positions[idx];
        let after = &positions[idx + 1];
        let piece_kind = after.squares[mv.to as usize]
            .map(|p| p.kind)
            .unwrap_or(PieceKind::King);
        let (move_df, move_dr) = match mv.from {
            Some(f) => (file_of(mv.to) - file_of(f), rank_of(mv.to) - rank_of(f)),
            None => (0, 0),
        };
        let k_before = before.king_sq(defender);
        let k_after = after.king_sq(defender);
        let (rel_king_df, rel_king_dr) = match k_before {
            Some(k) => (file_of(mv.to) - file_of(k), rank_of(mv.to) - rank_of(k)),
            None => (0, 0),
        };
        let (king_df, king_dr) = match (k_before, k_after) {
            (Some(a), Some(b)) => (file_of(b) - file_of(a), rank_of(b) - rank_of(a)),
            _ => (0, 0),
        };
        sigs.push(StepSig {
            defender: idx % 2 == 1,
            piece_kind,
            is_drop: mv.from.is_none(),
            promote: mv.promote,
            move_df,
            move_dr,
            rel_king_df,
            rel_king_dr,
            king_df,
            king_dr,
        });
    }
    sigs
}

fn detect_repetitions(positions: &[Board], line: &[Move], defender: Color) -> Vec<RepetitionMotif> {
    let sigs = build_step_sigs(positions, line, defender);
    let n = sigs.len();
    let max_period = (n / 2).min(16);
    let mut found: Vec<RepetitionMotif> = Vec::new();
    let mut covered = vec![false; n];

    for period in (2..=max_period).step_by(2) {
        let mut i = 0;
        while i + 2 * period <= n {
            if covered[i..i + period].iter().any(|&c| c) {
                i += 2;
                continue;
            }
            let mut reps = 1usize;
            while i + (reps + 1) * period <= n
                && !covered[i + reps * period..i + (reps + 1) * period]
                    .iter()
                    .any(|&c| c)
                && sigs[i..i + period] == sigs[i + reps * period..i + (reps + 1) * period]
            {
                reps += 1;
            }
            if reps >= 2 {
                let end_idx = i + reps * period;
                let k_start = positions[i].king_sq(defender);
                let k_after_one = positions[i + period].king_sq(defender);
                let king_step_delta = match (k_start, k_after_one) {
                    (Some(a), Some(b)) => (file_of(b) - file_of(a), rank_of(b) - rank_of(a)),
                    _ => (0, 0),
                };
                let obs = if king_step_delta == (0, 0) {
                    format!(
                        "{}〜{}手目で{}手周期の同位置反復が{}回連続して観測された",
                        i + 1,
                        end_idx,
                        period,
                        reps
                    )
                } else {
                    format!(
                        "{}〜{}手目で{}手周期の並進反復（玉変位 dx={}, dy={}）が{}回連続して観測された",
                        i + 1,
                        end_idx,
                        period,
                        king_step_delta.0,
                        king_step_delta.1,
                        reps
                    )
                };
                found.push(RepetitionMotif {
                    ply_start: i + 1,
                    ply_end: end_idx,
                    period_plies: period,
                    repetitions: reps,
                    king_step_delta,
                    observation: obs,
                });
                for c in &mut covered[i..end_idx] {
                    *c = true;
                }
                i = end_idx;
            } else {
                // Step by 2 so motifs always align to attacker plies.
                i += 2;
            }
        }
    }
    found.sort_by_key(|m| (m.ply_start, m.period_plies));
    found
}

fn is_sliding_drop_kind(kind: PieceKind) -> bool {
    matches!(kind, PieceKind::Rook | PieceKind::Bishop | PieceKind::Lance)
}

fn piece_sacrifice_rank(kind: PieceKind) -> u8 {
    match kind {
        PieceKind::Pawn => 1,
        PieceKind::Lance | PieceKind::Knight => 2,
        PieceKind::Silver | PieceKind::Gold => 3,
        PieceKind::Tokin
        | PieceKind::PromotedLance
        | PieceKind::PromotedKnight
        | PieceKind::PromotedSilver => 4,
        PieceKind::Bishop | PieceKind::Rook => 5,
        PieceKind::Horse | PieceKind::Dragon => 6,
        PieceKind::King => 7,
    }
}

/// Whether `kind` belonging to `owner` slides along the ray from `from`
/// to `to` (assuming `from` and `to` are distinct and collinear).
fn slides_along_ray(kind: PieceKind, owner: Color, from: Square, to: Square) -> bool {
    let df = file_of(to) - file_of(from);
    let dr = rank_of(to) - rank_of(from);
    if df == 0 && dr == 0 {
        return false;
    }
    let orthogonal = df == 0 || dr == 0;
    let diagonal = df.abs() == dr.abs();
    match kind {
        PieceKind::Rook | PieceKind::Dragon => orthogonal,
        PieceKind::Bishop | PieceKind::Horse => diagonal,
        PieceKind::Lance => {
            df == 0
                && match owner {
                    Color::Black => dr < 0,
                    Color::White => dr > 0,
                }
        }
        _ => false,
    }
}

/// Squares strictly between `a` and `b` if they lie on the same
/// orthogonal or diagonal ray, otherwise `None`.
fn squares_between(a: Square, b: Square) -> Option<Vec<Square>> {
    let df = file_of(b) - file_of(a);
    let dr = rank_of(b) - rank_of(a);
    if df != 0 && dr != 0 && df.abs() != dr.abs() {
        return None;
    }
    let step_f = df.signum();
    let step_r = dr.signum();
    if step_f == 0 && step_r == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut cf = file_of(a) + step_f;
    let mut cr = rank_of(a) + step_r;
    while cf != file_of(b) || cr != rank_of(b) {
        if let Some(sq) = make_sq(cf, cr) {
            out.push(sq);
        }
        cf += step_f;
        cr += step_r;
    }
    Some(out)
}

/// Check whether dropping a pawn directly in front of the defender
/// king at `pos` would be an illegal uchifuzume (pawn-drop mate).
fn pawn_drop_would_be_uchifuzume(pos: &Board, attacker: Color) -> Option<Square> {
    if pos.turn != attacker {
        return None;
    }
    if pos.hand(attacker)[HandKind::Pawn as usize] == 0 {
        return None;
    }
    let defender = attacker.opp();
    let ksq = pos.king_sq(defender)?;
    let drop_rank = match attacker {
        Color::Black => rank_of(ksq) + 1,
        Color::White => rank_of(ksq) - 1,
    };
    let drop_sq = make_sq(file_of(ksq), drop_rank)?;
    if pos.squares[drop_sq as usize].is_some() {
        return None;
    }
    // Nifu check: attacker cannot already have an unpromoted pawn on this file.
    let f = file_of(drop_sq);
    for r in 0..9 {
        if let Some(sq) = make_sq(f, r) {
            if let Some(p) = pos.squares[sq as usize] {
                if p.color == attacker && p.kind == PieceKind::Pawn {
                    return None;
                }
            }
        }
    }
    let pawn_drop = Move {
        from: None,
        to: drop_sq,
        promote: false,
        drop_kind: Some(PieceKind::Pawn),
    };
    if legal_moves(pos).contains(&pawn_drop) {
        return None;
    }
    let next = pos.apply(pawn_drop);
    if !in_check(&next, attacker) && in_check(&next, defender) && is_mated(&next) {
        Some(drop_sq)
    } else {
        None
    }
}

fn detect_tesuji(positions: &[Board], line: &[Move], attacker: Color) -> Vec<TesujiHit> {
    if positions.len() <= line.len() {
        return Vec::new();
    }
    let defender = attacker.opp();
    let mut hits: Vec<TesujiHit> = Vec::new();
    let n = line.len();
    let mut last_uf_sq: Option<Square> = None;

    for idx in 0..n {
        if idx % 2 != 0 {
            continue;
        }
        let ply = idx + 1;
        let mv = line[idx];
        let before = &positions[idx];
        let after = &positions[idx + 1];

        // 1. 捨駒 (sacrifice): attacker places a piece on `mv.to`
        // (drop, non-capture, or capturing a strictly lower-ranked
        // piece such as a Dragon taking an interposed Pawn) and the
        // defender captures it on the very next ply.
        if idx + 1 < n {
            let reply = line[idx + 1];
            if reply.from.is_some() && reply.to == mv.to {
                let moved_kind = after.squares[mv.to as usize].map(|p| p.kind);
                let captured_kind = if mv.from.is_some() {
                    before.squares[mv.to as usize].map(|p| p.kind)
                } else {
                    None
                };
                let qualifies = match (moved_kind, captured_kind) {
                    (Some(_), None) => true,
                    (Some(mk), Some(ck)) => piece_sacrifice_rank(mk) > piece_sacrifice_rank(ck),
                    _ => false,
                };
                if qualifies {
                    hits.push(TesujiHit {
                        ply,
                        kind: "sacrifice".to_string(),
                        name: "捨駒".to_string(),
                        observation: format!(
                            "{}手目 {} に対し直後の{}手目 {} で同地点の駒が取られた",
                            ply,
                            mv.to_usi(),
                            ply + 1,
                            reply.to_usi()
                        ),
                    });
                }
            }
        }

        // 2. 不成 (non_promotion): attacker plays an unpromoted board
        // move when the promoted move to the same square was also
        // legal (covers both voluntary non-promotion where promotion
        // also checks and canonical 銀不成 / 桂不成 / 香不成 where
        // only the unpromoted piece retains the checking vector).
        if mv.from.is_some() && !mv.promote {
            let promoted_alt = Move {
                from: mv.from,
                to: mv.to,
                promote: true,
                drop_kind: None,
            };
            if legal_moves(before).contains(&promoted_alt) {
                hits.push(TesujiHit {
                    ply,
                    kind: "non_promotion".to_string(),
                    name: "不成".to_string(),
                    observation: format!(
                        "{}手目 {} は成り（{}）も合法である中で不成を選択した",
                        ply,
                        mv.to_usi(),
                        promoted_alt.to_usi()
                    ),
                });
            }
        }

        // 3. 限定打 (limited_drop): non-adjacent sliding-piece drop
        // where at least one closer square strictly between the
        // defender king and `mv.to` was also a legal checking drop of
        // the same kind (avoids false positives on standard adjacent
        // drops like 1二飛).
        if let Some(dk) = mv.drop_kind {
            if is_sliding_drop_kind(dk) {
                if let Some(ksq) = after.king_sq(defender) {
                    if let Some(closer_sqs) = squares_between(ksq, mv.to) {
                        if !closer_sqs.is_empty() {
                            let checks = checking_moves(before);
                            let closer_checks: Vec<String> = closer_sqs
                                .into_iter()
                                .filter(|&sq| {
                                    checks.contains(&Move {
                                        from: None,
                                        to: sq,
                                        promote: false,
                                        drop_kind: Some(dk),
                                    })
                                })
                                .map(sq_to_usi)
                                .collect();
                            if !closer_checks.is_empty() {
                                hits.push(TesujiHit {
                                    ply,
                                    kind: "limited_drop".to_string(),
                                    name: "限定打".to_string(),
                                    observation: format!(
                                        "{}手目 {} は玉との間の近接地点（{}）にも同種の王手打ちが合法な中での遠打・限定打",
                                        ply,
                                        mv.to_usi(),
                                        closer_checks.join("・")
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }

        // 4. 邪魔駒消去 (clearance): attacker vacates `from_sq`, the
        // square stays empty until a later attacker ply `j`, and
        // `later_mv` either lands on `from_sq` (excluding trivial
        // switchbacks), slides through `from_sq` on its movement path,
        // or delivers a sliding check through `from_sq`.
        if let Some(from_sq) = mv.from {
            let mut cleared_for: Option<usize> = None;
            for j in (idx + 2..n).step_by(2) {
                // `from_sq` must remain empty throughout idx+1..=j.
                if positions[idx + 1..=j]
                    .iter()
                    .any(|p| p.squares[from_sq as usize].is_some())
                {
                    break;
                }
                let later_mv = line[j];
                // Exclude trivial immediate switchback by the same piece.
                if later_mv.to == from_sq {
                    if !(j == idx + 2 && later_mv.from == Some(mv.to)) {
                        cleared_for = Some(j + 1);
                        break;
                    }
                    continue;
                }
                // Movement-path clearance (通り道開け).
                if let Some(later_from) = later_mv.from {
                    if let Some(path_between) = squares_between(later_from, later_mv.to) {
                        if path_between.contains(&from_sq) {
                            cleared_for = Some(j + 1);
                            break;
                        }
                    }
                }
                // Check-ray clearance (only when the landing piece actually slides along that ray).
                if let Some(ksq) = positions[j + 1].king_sq(defender) {
                    if let Some(p) = positions[j + 1].squares[later_mv.to as usize] {
                        if p.color == attacker
                            && slides_along_ray(p.kind, attacker, later_mv.to, ksq)
                        {
                            if let Some(between) = squares_between(later_mv.to, ksq) {
                                if between.contains(&from_sq) {
                                    cleared_for = Some(j + 1);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            if let Some(later_ply) = cleared_for {
                hits.push(TesujiHit {
                    ply,
                    kind: "clearance".to_string(),
                    name: "邪魔駒消去".to_string(),
                    observation: format!(
                        "{}手目 {} で空けた {} を、{}手目 {} が着地点・通過経路または王手筋として利用した",
                        ply,
                        mv.to_usi(),
                        sq_to_usi(from_sq),
                        later_ply,
                        line[later_ply - 1].to_usi()
                    ),
                });
            }
        }

        // 5. 打歩詰回避 (uchifuzume_avoidance): attacker holds a pawn,
        // does not drop it here, and dropping it directly in front of
        // the defender king would be illegal uchifuzume. Deduplicate
        // consecutive identical `uf_sq` across adjacent attacker plies.
        let cur_uf = if mv.drop_kind != Some(PieceKind::Pawn) {
            pawn_drop_would_be_uchifuzume(before, attacker)
        } else {
            None
        };
        if let Some(uf_sq) = cur_uf {
            if last_uf_sq != Some(uf_sq) {
                hits.push(TesujiHit {
                    ply,
                    kind: "uchifuzume_avoidance".to_string(),
                    name: "打歩詰回避".to_string(),
                    observation: format!(
                        "{}手目では P*{} が打歩詰（反則）となる局面で、{} を選択した",
                        ply,
                        sq_to_usi(uf_sq),
                        mv.to_usi()
                    ),
                });
            }
        }
        last_uf_sq = cur_uf;
    }

    hits
}

fn build_segments(
    board: &Board,
    positions: &[Board],
    line: &[Move],
    repetitions: &[RepetitionMotif],
) -> Vec<SubstructureSegment> {
    let attacker = board.turn;
    let n = line.len();
    let mut segments: Vec<SubstructureSegment> = Vec::new();

    // 1. Repetition blocks
    for rep in repetitions {
        segments.push(SubstructureSegment {
            kind: "repetition_block".to_string(),
            ply_start: rep.ply_start,
            ply_end: rep.ply_end,
            backing: BackingKind::ScanFact,
            summary: rep.observation.clone(),
            transform: compute_transform(positions, line, attacker, rep.ply_start, rep.ply_end),
        });
    }

    // 2. Capture -> re-drop chains (exact hand ledger)
    let scans = scan_line(board, line);
    let mut initial_hand = *board.hand(attacker);
    let mut captured_queue: Vec<(PieceKind, usize)> = Vec::new();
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
                let (_, cap_ply) = captured_queue.remove(pos);
                segments.push(SubstructureSegment {
                    kind: "capture_reuse_chain".to_string(),
                    ply_start: cap_ply,
                    ply_end: scan.ply,
                    backing: BackingKind::ScanFact,
                    summary: format!(
                        "{}手目の捕獲から{}手目の再投入（{}）までの持駒連鎖",
                        cap_ply,
                        scan.ply,
                        scan.mv.to_usi()
                    ),
                    transform: compute_transform(positions, line, attacker, cap_ply, scan.ply),
                });
            }
        }
    }

    // 3. Forced-defence skeleton runs (>= 2 consecutive forced defender plies)
    let mut run_start: Option<usize> = None;
    let mut run_count = 0usize;
    let mut run_end = 0usize;
    for ply in (2..=n).step_by(2) {
        if scans[ply - 2].legal_replies == 1 {
            if run_start.is_none() {
                run_start = Some(ply - 1);
            }
            run_count += 1;
            run_end = ply;
        } else {
            if let Some(s) = run_start {
                if run_count >= 2 {
                    segments.push(SubstructureSegment {
                        kind: "forced_skeleton".to_string(),
                        ply_start: s,
                        ply_end: run_end,
                        backing: BackingKind::FullEnumeration,
                        summary: format!(
                            "{}〜{}手目は玉方応手が1通りに限定される強制区間（{}回連続）",
                            s, run_end, run_count
                        ),
                        transform: compute_transform(positions, line, attacker, s, run_end),
                    });
                }
            }
            run_start = None;
            run_count = 0;
        }
    }
    if let Some(s) = run_start {
        if run_count >= 2 {
            segments.push(SubstructureSegment {
                kind: "forced_skeleton".to_string(),
                ply_start: s,
                ply_end: run_end,
                backing: BackingKind::FullEnumeration,
                summary: format!(
                    "{}〜{}手目は玉方応手が1通りに限定される強制区間（{}回連続）",
                    s, run_end, run_count
                ),
                transform: compute_transform(positions, line, attacker, s, run_end),
            });
        }
    }

    // 4. Final mating net (only emitted when the line ends on an odd
    // attacker ply that actually mates the defender).
    if n >= 1 && n % 2 == 1 && scans[n - 1].mated_after {
        let mut net_start = n;
        for ply in (2..n + 1).step_by(2).rev() {
            if scans[ply - 2].legal_replies != 1 {
                net_start = (ply + 1).min(n);
                break;
            }
            net_start = ply - 1;
        }
        segments.push(SubstructureSegment {
            kind: "mating_net".to_string(),
            ply_start: net_start,
            ply_end: n,
            backing: BackingKind::FullEnumeration,
            summary: format!("{}〜{}手目の収束・詰み上がり区間", net_start, n),
            transform: compute_transform(positions, line, attacker, net_start, n),
        });
    }

    segments.sort_by_key(|s| (s.ply_start, s.ply_end));
    segments
}

fn piece_kind_label(kind: PieceKind) -> &'static str {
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

fn chebyshev_sq(a: Square, b: Square) -> i32 {
    (file_of(a) - file_of(b))
        .abs()
        .max((rank_of(a) - rank_of(b)).abs())
}

/// Detect switchback motifs for the attacker king, defender king, and
/// individual tracked board pieces (by piece identity from `scan_line`).
fn detect_switchbacks(
    board: &Board,
    positions: &[Board],
    line: &[Move],
    attacker: Color,
) -> Vec<SwitchbackMotif> {
    use std::collections::HashMap;

    let defender = attacker.opp();
    let scans = scan_line(board, line);

    struct Track {
        role: SwitchbackRole,
        kind: PieceKind,
        /// `(square, ply)` where initial placement is `ply = 0` and each
        /// subsequent move appends `(mv.to, ply)`.
        path: Vec<(Square, usize)>,
    }

    let mut tracks: HashMap<u32, Track> = HashMap::new();
    // Seed initial board pieces with the exact same id numbering as `scan_line`.
    let mut next_id: u32 = 1;
    for (sq, cell) in board.squares.iter().enumerate() {
        if let Some(p) = *cell {
            let role = if p.kind == PieceKind::King {
                if p.color == attacker {
                    SwitchbackRole::AttackerKing
                } else if p.color == defender {
                    SwitchbackRole::DefenderKing
                } else {
                    SwitchbackRole::Piece
                }
            } else {
                SwitchbackRole::Piece
            };
            tracks.insert(
                next_id,
                Track {
                    role,
                    kind: p.kind,
                    path: vec![(sq as Square, 0)],
                },
            );
            next_id += 1;
        }
    }
    let _ = next_id;

    for scan in &scans {
        let pid = scan.moved_piece_id;
        let mover = positions[scan.ply - 1].turn;
        let kind_after = scan.moved_kind_after;
        if let Some(tr) = tracks.get_mut(&pid) {
            tr.kind = kind_after;
            tr.path.push((scan.mv.to, scan.ply));
        } else {
            let role = if kind_after == PieceKind::King {
                if mover == attacker {
                    SwitchbackRole::AttackerKing
                } else {
                    SwitchbackRole::DefenderKing
                }
            } else {
                SwitchbackRole::Piece
            };
            tracks.insert(
                pid,
                Track {
                    role,
                    kind: kind_after,
                    path: vec![(scan.mv.to, scan.ply)],
                },
            );
        }
    }

    let mut out: Vec<SwitchbackMotif> = Vec::new();
    for tr in tracks.values() {
        if tr.path.len() < 3 {
            continue;
        }
        // Scan non-overlapping excursions: starting at index `i`, find the
        // first later index `j >= i + 2` that returns to `tr.path[i].0`.
        let mut i = 0usize;
        while i + 2 < tr.path.len() {
            let origin = tr.path[i].0;
            let mut ret_idx: Option<usize> = None;
            for (j, &(sq, _)) in tr.path.iter().enumerate().skip(i + 2) {
                if sq == origin {
                    ret_idx = Some(j);
                    break;
                }
            }
            if let Some(j) = ret_idx {
                let steps = j - i;
                let max_dist = tr.path[i..=j]
                    .iter()
                    .map(|(sq, _)| chebyshev_sq(origin, *sq))
                    .max()
                    .unwrap_or(0);
                if steps >= 2 && max_dist > 0 {
                    let ply_start = tr.path[i + 1].1;
                    let ply_end = tr.path[j].1;
                    let visited: Vec<String> = tr.path[i..=j]
                        .iter()
                        .map(|(sq, _)| sq_to_usi(*sq))
                        .collect();
                    let origin_str = sq_to_usi(origin);
                    let role_ja = match tr.role {
                        SwitchbackRole::AttackerKing => "攻方玉",
                        SwitchbackRole::DefenderKing => "玉方玉",
                        SwitchbackRole::Piece => piece_kind_label(tr.kind),
                    };
                    let observation = format!(
                        "{}が{}手目に{}を離れ、{}（{}手移動・最大距離{}）を経て{}手目に{}へ帰還した（スイッチバック）",
                        role_ja,
                        ply_start,
                        origin_str,
                        visited.join("→"),
                        steps,
                        max_dist,
                        ply_end,
                        origin_str
                    );
                    out.push(SwitchbackMotif {
                        role: tr.role,
                        piece_kind: piece_kind_label(tr.kind).to_string(),
                        ply_start,
                        ply_end,
                        origin: origin_str,
                        visited,
                        steps,
                        max_chebyshev_dist: max_dist,
                        observation,
                    });
                    i = j;
                    continue;
                }
            }
            i += 1;
        }
    }
    out.sort_by(|a, b| {
        (a.ply_start, a.ply_end, a.role, &a.origin).cmp(&(
            b.ply_start,
            b.ply_end,
            b.role,
            &b.origin,
        ))
    });
    out
}

/// Checked structural abstraction: returns `None` if `line` is empty
/// or contains any move that is not legal from `board`.
pub fn try_analyze_structure(board: &Board, line: &[Move]) -> Option<LineStructure> {
    let positions = checked_line_positions(board, line)?;
    let attacker = board.turn;
    let defender = attacker.opp();
    let total_transform = compute_transform(&positions, line, attacker, 1, line.len());
    let repetitions = detect_repetitions(&positions, line, defender);
    let segments = build_segments(board, &positions, line, &repetitions);
    let tesuji = detect_tesuji(&positions, line, attacker);
    let switchbacks = detect_switchbacks(board, &positions, line, attacker);
    let dual_king_switchback = switchbacks
        .iter()
        .any(|s| s.role == SwitchbackRole::AttackerKing)
        && switchbacks
            .iter()
            .any(|s| s.role == SwitchbackRole::DefenderKing);
    Some(LineStructure {
        total_transform,
        repetitions,
        segments,
        tesuji,
        switchbacks,
        dual_king_switchback,
    })
}

/// Perform full deterministic structural abstraction on a legal
/// non-empty `line` from `board`. Panics if `line` is empty or illegal;
/// prefer [`try_analyze_structure`] for untrusted input.
pub fn analyze_structure(board: &Board, line: &[Move]) -> LineStructure {
    try_analyze_structure(board, line)
        .expect("analyze_structure requires a non-empty legal line from board")
}

impl StateTransform {
    pub fn validate(&self, line_len: usize, where_str: &str) -> Result<(), String> {
        if self.ply_start == 0
            || self.ply_end == 0
            || self.ply_start > self.ply_end
            || self.ply_end > line_len
        {
            return Err(format!(
                "{where_str}: invalid ply span {}..={} for line of length {line_len}",
                self.ply_start, self.ply_end
            ));
        }
        Ok(())
    }

    pub fn to_json(&self) -> String {
        let ks = match &self.king_start {
            Some(s) => json_str(s),
            None => "null".to_string(),
        };
        let ke = match &self.king_end {
            Some(s) => json_str(s),
            None => "null".to_string(),
        };
        let fmt_arr = |a: [i16; 7]| {
            a.iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!(
            "{{\"ply_start\": {}, \"ply_end\": {}, \"king_start\": {ks}, \"king_end\": {ke}, \"king_delta\": [{}, {}], \"attacker_hand_delta\": [{}], \"defender_hand_delta\": [{}], \"captures\": {}, \"drops\": {}, \"promotions\": {}}}",
            self.ply_start,
            self.ply_end,
            self.king_delta.0,
            self.king_delta.1,
            fmt_arr(self.attacker_hand_delta),
            fmt_arr(self.defender_hand_delta),
            self.captures,
            self.drops,
            self.promotions,
        )
    }
}

impl LineStructure {
    pub fn validate(&self, line_len: usize) -> Result<(), String> {
        self.total_transform
            .validate(line_len, "structure.total_transform")?;
        for (i, r) in self.repetitions.iter().enumerate() {
            if r.ply_start == 0 || r.ply_end > line_len || r.ply_start > r.ply_end {
                return Err(format!("structure.repetitions[{i}] has invalid ply span"));
            }
            if r.period_plies == 0 || r.repetitions < 2 {
                return Err(format!(
                    "structure.repetitions[{i}] needs period_plies >= 1 and repetitions >= 2"
                ));
            }
            let span = r.ply_end - r.ply_start + 1;
            if span < r.period_plies.saturating_mul(r.repetitions) {
                return Err(format!(
                    "structure.repetitions[{i}] span ({span}) shorter than period_plies * repetitions"
                ));
            }
            if r.observation.trim().is_empty() {
                return Err(format!(
                    "structure.repetitions[{i}] needs non-empty observation"
                ));
            }
        }
        for (i, s) in self.segments.iter().enumerate() {
            if !matches!(
                s.kind.as_str(),
                "repetition_block" | "capture_reuse_chain" | "forced_skeleton" | "mating_net"
            ) {
                return Err(format!(
                    "structure.segments[{i}] has unknown kind {}",
                    s.kind
                ));
            }
            if s.ply_start == 0 || s.ply_end > line_len || s.ply_start > s.ply_end {
                return Err(format!("structure.segments[{i}] has invalid ply span"));
            }
            if s.summary.trim().is_empty() {
                return Err(format!("structure.segments[{i}] needs non-empty summary"));
            }
            s.transform
                .validate(line_len, &format!("structure.segments[{i}].transform"))?;
        }
        for (i, t) in self.tesuji.iter().enumerate() {
            if t.ply == 0 || t.ply > line_len {
                return Err(format!(
                    "structure.tesuji[{i}] ply {} outside 1..={line_len}",
                    t.ply
                ));
            }
            if !matches!(
                t.kind.as_str(),
                "sacrifice"
                    | "non_promotion"
                    | "limited_drop"
                    | "clearance"
                    | "uchifuzume_avoidance"
            ) {
                return Err(format!("structure.tesuji[{i}] has unknown kind {}", t.kind));
            }
            if t.name.trim().is_empty() || t.observation.trim().is_empty() {
                return Err(format!(
                    "structure.tesuji[{i}] needs non-empty name and observation"
                ));
            }
        }
        for (i, sb) in self.switchbacks.iter().enumerate() {
            if sb.ply_start == 0 || sb.ply_end > line_len || sb.ply_start >= sb.ply_end {
                return Err(format!("structure.switchbacks[{i}] has invalid ply span"));
            }
            if sb.steps < 2 || sb.max_chebyshev_dist <= 0 {
                return Err(format!(
                    "structure.switchbacks[{i}] needs steps >= 2 and max_chebyshev_dist > 0"
                ));
            }
            if sb.visited.len() < 3
                || sb.visited.first().map(String::as_str) != Some(sb.origin.as_str())
                || sb.visited.last().map(String::as_str) != Some(sb.origin.as_str())
            {
                return Err(format!(
                    "structure.switchbacks[{i}] visited path must start and end at origin"
                ));
            }
            if sb.observation.trim().is_empty() {
                return Err(format!(
                    "structure.switchbacks[{i}] needs non-empty observation"
                ));
            }
        }
        let expected_dual = self
            .switchbacks
            .iter()
            .any(|s| s.role == SwitchbackRole::AttackerKing)
            && self
                .switchbacks
                .iter()
                .any(|s| s.role == SwitchbackRole::DefenderKing);
        if self.dual_king_switchback != expected_dual {
            return Err("structure.dual_king_switchback inconsistent with switchbacks".to_string());
        }
        Ok(())
    }

    pub fn to_json(&self) -> String {
        let reps = self
            .repetitions
            .iter()
            .map(|r| {
                format!(
                    "{{\"ply_start\": {}, \"ply_end\": {}, \"period_plies\": {}, \"repetitions\": {}, \"king_step_delta\": [{}, {}], \"observation\": {}}}",
                    r.ply_start,
                    r.ply_end,
                    r.period_plies,
                    r.repetitions,
                    r.king_step_delta.0,
                    r.king_step_delta.1,
                    json_str(&r.observation)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let segs = self
            .segments
            .iter()
            .map(|s| {
                format!(
                    "{{\"kind\": {}, \"ply_start\": {}, \"ply_end\": {}, \"backing\": {}, \"summary\": {}, \"transform\": {}}}",
                    json_str(&s.kind),
                    s.ply_start,
                    s.ply_end,
                    json_str(s.backing.as_str()),
                    json_str(&s.summary),
                    s.transform.to_json()
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let tesuji = self
            .tesuji
            .iter()
            .map(|t| {
                format!(
                    "{{\"ply\": {}, \"kind\": {}, \"name\": {}, \"observation\": {}}}",
                    t.ply,
                    json_str(&t.kind),
                    json_str(&t.name),
                    json_str(&t.observation)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let switchbacks = self
            .switchbacks
            .iter()
            .map(|sb| {
                let visited = sb
                    .visited
                    .iter()
                    .map(|sq| json_str(sq))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "{{\"role\": {}, \"piece_kind\": {}, \"ply_start\": {}, \"ply_end\": {}, \"origin\": {}, \"visited\": [{visited}], \"steps\": {}, \"max_chebyshev_dist\": {}, \"observation\": {}}}",
                    json_str(sb.role.as_str()),
                    json_str(&sb.piece_kind),
                    sb.ply_start,
                    sb.ply_end,
                    json_str(&sb.origin),
                    sb.steps,
                    sb.max_chebyshev_dist,
                    json_str(&sb.observation)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{{\"total_transform\": {}, \"repetitions\": [{reps}], \"segments\": [{segs}], \"tesuji\": [{tesuji}], \"switchbacks\": [{switchbacks}], \"dual_king_switchback\": {}}}",
            self.total_transform.to_json(),
            self.dual_king_switchback
        )
    }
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
