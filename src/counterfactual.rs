//! Counterfactual operations on a composed line and its root
//! position (REQ-008 stage 2-2).
//!
//! The alternative checks of `verify_sakui` answer one kind of
//! counterfactual: "what if a different move were played at this
//! ply?" This module defines the wider family the structural
//! analysis needs -- removing or relocating a piece, changing a
//! hand, swapping two plies of the line, playing a later move
//! earlier -- and evaluates each operation with the same
//! discipline: the operation and the resulting position must be
//! *legal* (defined below), and the verdict is three-valued
//! (`Holds` / `Fails` / `Undetermined`), decided by the decider
//! (`verify_sakui_budgeted` for position and order-swap
//! operations, the exclusion search for play-earlier) or by a
//! deterministic legality rule. Nothing here rests on the fast
//! prover (stage 2-1).
//!
//! ## Position legality
//!
//! A counterfactual position is legal when:
//!
//! 1. the defender (the side not to move) has exactly one king
//!    on the board, and the attacker (the side to move) has at
//!    most one -- a composed tsume position conventionally
//!    omits the attacker's king, and the engine works on such
//!    positions;
//! 2. per-kind totals across the board and both hands (promoted
//!    pieces counted as their base kind) do not exceed the
//!    standard piece set: 18 pawns, 4 each of lance / knight /
//!    silver / gold, 2 each of bishop / rook;
//! 3. there is no nifu (two unpromoted pawns of one colour on
//!    one file);
//! 4. there is no immobile piece: a pawn or lance on its farthest
//!    rank, a knight on its two farthest ranks (the same dead
//!    ranks `movegen` refuses drops on).
//!
//! Hand changes are transfers against the unused remainder of
//! the standard set: increasing a hand is possible only while
//! unused pieces of that kind remain, decreasing returns pieces
//! to the pool. The rule is colour-symmetric, so the defender's
//! hand is handled exactly like the attacker's. A king can never
//! be removed or held in hand.
//!
//! ## Verdicts
//!
//! For a position operation or a ply swap, the question is
//! whether the composed line is still a *complete* solution of
//! the modified position / reordered line: the line must replay
//! legally, and `verify_sakui_budgeted` must prove it complete.
//! A replay failure is a definitional `Fails` (the line no longer
//! exists); a verified counterexample is a decider `Fails`; a
//! budget exhaustion is `Undetermined`, never a verdict either
//! way. For play-earlier, the question is whether the source
//! move, played at the target ply, still mates within that ply's
//! nominal remaining length, decided by the exclusion search at
//! the resulting defender node.

use crate::board::{file_of, rank_of, Board, Move, Square};
use crate::movegen::{checking_moves, legal_moves};
use crate::piece::{Color, HandKind, PieceKind};
use crate::sakui::{nominal_remaining, verify_sakui_budgeted, AltBudgetPlan, SakuiOutcome};
use crate::solver::{SolveResult, Solver};

/// One counterfactual operation. Ply numbers are 1-based, as in
/// the analysis records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CfOp {
    /// Remove the piece on `sq` from the board (it returns to
    /// the unused piece pool). A king cannot be removed.
    RemovePiece { sq: Square },
    /// Move the piece on `from` to the empty square `to`,
    /// unchanged (kind, promotion and colour preserved).
    MovePiece { from: Square, to: Square },
    /// Set one hand count to an absolute value; the difference is
    /// transferred to / from the unused piece pool.
    SetHand {
        color: Color,
        kind: HandKind,
        count: u8,
    },
    /// Swap the moves at plies `a` and `b` of the line. The two
    /// plies must have the same parity (both attacker or both
    /// defender plies): a cross-parity swap breaks the turn order
    /// by construction and is rejected as an illegal operation.
    SwapPlies { a: usize, b: usize },
    /// Play the attacker move of `source_ply` at `target_ply`
    /// instead (both attacker plies, `target_ply < source_ply`).
    PlayEarlier {
        source_ply: usize,
        target_ply: usize,
    },
}

impl CfOp {
    /// Short machine-readable description of the operation, for
    /// records and reports.
    pub fn describe(&self) -> String {
        match self {
            CfOp::RemovePiece { sq } => {
                format!("remove_piece:{}", crate::board::sq_to_usi(*sq))
            }
            CfOp::MovePiece { from, to } => format!(
                "move_piece:{}>{}",
                crate::board::sq_to_usi(*from),
                crate::board::sq_to_usi(*to)
            ),
            CfOp::SetHand { color, kind, count } => format!(
                "set_hand:{}:{}={}",
                match color {
                    Color::Black => "b",
                    Color::White => "w",
                },
                kind_name(*kind),
                count
            ),
            CfOp::SwapPlies { a, b } => format!("swap_plies:{a}<>{b}"),
            CfOp::PlayEarlier {
                source_ply,
                target_ply,
            } => format!("play_earlier:{source_ply}>{target_ply}"),
        }
    }
}

fn kind_name(kind: HandKind) -> &'static str {
    match kind {
        HandKind::Pawn => "pawn",
        HandKind::Lance => "lance",
        HandKind::Knight => "knight",
        HandKind::Silver => "silver",
        HandKind::Gold => "gold",
        HandKind::Bishop => "bishop",
        HandKind::Rook => "rook",
    }
}

/// Three-valued verdict of a counterfactual operation: the
/// counterfactual proposition holds, provably fails, or could
/// not be decided within budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CfVerdict {
    Holds,
    Fails,
    Undetermined,
}

impl CfVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            CfVerdict::Holds => "holds",
            CfVerdict::Fails => "fails",
            CfVerdict::Undetermined => "undetermined",
        }
    }
}

/// The recorded outcome of one counterfactual operation.
#[derive(Debug, Clone, PartialEq)]
pub struct CfOutcome {
    /// [`CfOp::describe`] of the operation.
    pub op: String,
    /// Whether the operation and the resulting position / line
    /// are legal. When false, there is no verdict.
    pub legal: bool,
    /// The verdict, when the operation was legal.
    pub verdict: Option<CfVerdict>,
    /// How the verdict (or the illegality) is backed:
    /// `"decider"` (the decider decided), `"legality_rule"` (a
    /// deterministic legality / replay fact), `"none"`.
    pub backing: &'static str,
    /// Human-readable detail: the illegality reason, the replay
    /// failure ply, the counterexample, or the deciding
    /// measurement.
    pub detail: String,
}

impl CfOutcome {
    fn illegal(op: &CfOp, reason: String) -> CfOutcome {
        CfOutcome {
            op: op.describe(),
            legal: false,
            verdict: None,
            backing: "legality_rule",
            detail: reason,
        }
    }

    fn decided(op: &CfOp, verdict: CfVerdict, backing: &'static str, detail: String) -> CfOutcome {
        CfOutcome {
            op: op.describe(),
            legal: true,
            verdict: Some(verdict),
            backing,
            detail,
        }
    }

    /// Serialise as one JSON object (hand-written, like the
    /// analysis record's serialiser).
    pub fn to_json(&self) -> String {
        let verdict = match self.verdict {
            Some(v) => format!("\"{}\"", v.as_str()),
            None => "null".to_string(),
        };
        format!(
            "{{\"op\": {}, \"legal\": {}, \"verdict\": {verdict}, \"backing\": {}, \"detail\": {}}}",
            json_str(&self.op),
            self.legal,
            json_str(self.backing),
            json_str(&self.detail),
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

/// The dead-rank rule of `movegen::drop_square_ok`, applied to a
/// piece already on the board: a pawn / lance on its farthest
/// rank or a knight on its two farthest ranks can never move.
fn is_immobile(color: Color, kind: PieceKind, rank: i32) -> bool {
    match color {
        Color::Black => match kind {
            PieceKind::Pawn | PieceKind::Lance => rank == 0,
            PieceKind::Knight => rank <= 1,
            _ => false,
        },
        Color::White => match kind {
            PieceKind::Pawn | PieceKind::Lance => rank == 8,
            PieceKind::Knight => rank >= 7,
            _ => false,
        },
    }
}

/// Standard piece-set total per hand kind (both colours
/// combined).
fn set_total(kind: HandKind) -> u32 {
    match kind {
        HandKind::Pawn => 18,
        HandKind::Lance | HandKind::Knight | HandKind::Silver | HandKind::Gold => 4,
        HandKind::Bishop | HandKind::Rook => 2,
    }
}

/// Validate a position against the counterfactual legality rules
/// of this module (see the module doc). Reads only the squares
/// and hands, so it can be applied to a board whose cached
/// hashes have not been rebuilt.
pub fn validate_cf_position(board: &Board) -> Result<(), String> {
    let mut kings = [0u32; 2];
    let mut totals = [0u32; 7];
    let mut pawn_files = [[false; 9]; 2];
    for (sq, cell) in board.squares.iter().enumerate() {
        let Some(piece) = cell else {
            continue;
        };
        let ci = (piece.color == Color::White) as usize;
        if piece.kind == PieceKind::King {
            kings[ci] += 1;
            continue;
        }
        let hk = piece
            .kind
            .as_hand_kind()
            .ok_or_else(|| format!("piece on square {} has no hand kind", sq + 1))?;
        totals[hk as usize] += 1;
        let rank = rank_of(sq as Square);
        if is_immobile(piece.color, piece.kind, rank) {
            return Err(format!(
                "immobile {:?} on {} (dead rank)",
                piece.kind,
                crate::board::sq_to_usi(sq as Square)
            ));
        }
        if piece.kind == PieceKind::Pawn {
            let f = file_of(sq as Square) as usize;
            if pawn_files[ci][f] {
                return Err(format!(
                    "nifu: two {:?} pawns on file {}",
                    piece.color,
                    9 - f
                ));
            }
            pawn_files[ci][f] = true;
        }
    }
    let defender = (board.turn.opp() == Color::White) as usize;
    let attacker = 1 - defender;
    if kings[defender] != 1 {
        return Err(format!(
            "the defender must have exactly one king on the board (found {})",
            kings[defender]
        ));
    }
    if kings[attacker] > 1 {
        return Err("the attacker has more than one king on the board".to_string());
    }
    for hk in HandKind::ALL {
        totals[hk as usize] += board.hand(Color::Black)[hk as usize] as u32
            + board.hand(Color::White)[hk as usize] as u32;
        if totals[hk as usize] > set_total(hk) {
            return Err(format!(
                "too many {:?} across board and hands ({} > {})",
                hk.to_piece_kind(),
                totals[hk as usize],
                set_total(hk)
            ));
        }
    }
    Ok(())
}

/// Apply a position operation to `board` and rebuild the board
/// through an SFEN round-trip, so every cached hash and
/// occupancy bitset is recomputed from the new squares / hands.
/// The caller validates the result with
/// [`validate_cf_position`]; the round-trip itself re-checks the
/// material totals.
fn apply_position_op(board: &Board, op: &CfOp) -> Result<Board, String> {
    let mut b = board.clone();
    match *op {
        CfOp::RemovePiece { sq } => {
            let piece = b.squares[sq as usize]
                .ok_or_else(|| format!("no piece on {}", crate::board::sq_to_usi(sq)))?;
            if piece.kind == PieceKind::King {
                return Err("a king cannot be removed".to_string());
            }
            b.squares[sq as usize] = None;
        }
        CfOp::MovePiece { from, to } => {
            if from == to {
                return Err("from and to are the same square".to_string());
            }
            let piece = b.squares[from as usize]
                .ok_or_else(|| format!("no piece on {}", crate::board::sq_to_usi(from)))?;
            if b.squares[to as usize].is_some() {
                return Err(format!(
                    "target square {} is occupied",
                    crate::board::sq_to_usi(to)
                ));
            }
            b.squares[to as usize] = Some(piece);
            b.squares[from as usize] = None;
        }
        CfOp::SetHand { color, kind, count } => {
            b.hand_mut(color)[kind as usize] = count;
        }
        _ => return Err("not a position operation".to_string()),
    }
    Board::from_sfen(&b.to_sfen())
}

/// The positions of a line: index `i` is the position before
/// ply `i + 1`. The line must replay legally; callers check that
/// first (see [`replay_failure`]).
fn line_positions(board: &Board, line: &[Move]) -> Vec<Board> {
    let mut out = Vec::with_capacity(line.len() + 1);
    let mut pos = board.clone();
    out.push(pos.clone());
    for &mv in line {
        pos = pos.apply(mv);
        out.push(pos.clone());
    }
    out
}

/// The first ply (1-based) at which `line` is not a legal move
/// from `board`, if any. Deterministic (full legal-move
/// enumeration at each ply).
fn replay_failure(board: &Board, line: &[Move]) -> Option<usize> {
    let mut pos = board.clone();
    for (idx, &mv) in line.iter().enumerate() {
        if !legal_moves(&pos).contains(&mv) {
            return Some(idx + 1);
        }
        pos = pos.apply(mv);
    }
    None
}

/// Evaluate one counterfactual operation on `line` from `board`.
/// `plan` is the alternative-check budget plan used for the
/// decider calls, exactly as in the generation pipeline.
pub fn evaluate_counterfactual(
    board: &Board,
    line: &[Move],
    op: &CfOp,
    plan: &AltBudgetPlan,
) -> CfOutcome {
    match *op {
        CfOp::RemovePiece { .. } | CfOp::MovePiece { .. } | CfOp::SetHand { .. } => {
            let modified = match apply_position_op(board, op) {
                Ok(b) => b,
                Err(e) => return CfOutcome::illegal(op, e),
            };
            if let Err(e) = validate_cf_position(&modified) {
                return CfOutcome::illegal(op, e);
            }
            decide_line_question(op, &modified, line, plan)
        }
        CfOp::SwapPlies { a, b } => {
            if a == 0 || b == 0 || a > line.len() || b > line.len() || a == b {
                return CfOutcome::illegal(
                    op,
                    format!(
                        "swap plies must be two distinct plies within 1..={}",
                        line.len()
                    ),
                );
            }
            if a % 2 != b % 2 {
                return CfOutcome::illegal(
                    op,
                    "swap plies must have the same parity (turn order)".to_string(),
                );
            }
            let mut swapped = line.to_vec();
            swapped.swap(a - 1, b - 1);
            decide_line_question(op, board, &swapped, plan)
        }
        CfOp::PlayEarlier {
            source_ply,
            target_ply,
        } => evaluate_play_earlier(board, line, op, source_ply, target_ply, plan),
    }
}

/// The shared question of the position and swap operations: is
/// `line` still a complete solution from `board`?
fn decide_line_question(
    op: &CfOp,
    board: &Board,
    line: &[Move],
    plan: &AltBudgetPlan,
) -> CfOutcome {
    if let Some(ply) = replay_failure(board, line) {
        return CfOutcome::decided(
            op,
            CfVerdict::Fails,
            "legality_rule",
            format!(
                "the line is not legal at ply {ply} ({})",
                line[ply - 1].to_usi()
            ),
        );
    }
    let report = verify_sakui_budgeted(board, line, plan);
    match report.outcome {
        SakuiOutcome::Complete => CfOutcome::decided(
            op,
            CfVerdict::Holds,
            "decider",
            "the decider proved the line complete under the counterfactual".to_string(),
        ),
        SakuiOutcome::Incomplete => {
            let detail = match &report.counterexample {
                Some(cx) => format!(
                    "the decider refuted the line: counterexample {} at ply {}",
                    cx.mv.to_usi(),
                    cx.ply
                ),
                None => "the decider refuted the line itself".to_string(),
            };
            CfOutcome::decided(op, CfVerdict::Fails, "decider", detail)
        }
        SakuiOutcome::Unknown => CfOutcome::decided(
            op,
            CfVerdict::Undetermined,
            "decider",
            "the decider could not decide the line within the applied budget".to_string(),
        ),
    }
}

/// Play-earlier: the source move at the target ply's node,
/// decided against that ply's nominal remaining length.
fn evaluate_play_earlier(
    board: &Board,
    line: &[Move],
    op: &CfOp,
    source_ply: usize,
    target_ply: usize,
    plan: &AltBudgetPlan,
) -> CfOutcome {
    if source_ply == 0
        || target_ply == 0
        || source_ply > line.len()
        || target_ply >= source_ply
        || source_ply.is_multiple_of(2)
        || target_ply.is_multiple_of(2)
    {
        return CfOutcome::illegal(
            op,
            "play-earlier needs two attacker plies with target < source".to_string(),
        );
    }
    if replay_failure(board, line).is_some() {
        return CfOutcome::illegal(op, "the composed line itself does not replay".to_string());
    }
    let positions = line_positions(board, line);
    let node = &positions[target_ply - 1];
    let mv = line[source_ply - 1];
    if !checking_moves(node).contains(&mv) {
        return CfOutcome::decided(
            op,
            CfVerdict::Fails,
            "legality_rule",
            format!(
                "{} is not a legal checking move at ply {target_ply}",
                mv.to_usi()
            ),
        );
    }
    let remaining = nominal_remaining(&positions, line, target_ply - 1);
    let child = node.apply(mv);
    let pool = plan.budget_for(target_ply).decider_pool();
    let result = Solver::new(pool).solve_defender(&child, remaining);
    match result {
        SolveResult::Mate { .. } => CfOutcome::decided(
            op,
            CfVerdict::Holds,
            "decider",
            format!(
                "{} mates within the nominal remaining ({remaining} plies) at ply {target_ply}",
                mv.to_usi()
            ),
        ),
        SolveResult::NoMateWithinDepth { .. } => CfOutcome::decided(
            op,
            CfVerdict::Fails,
            "decider",
            format!(
                "{} does not mate within the nominal remaining ({remaining} plies) at ply {target_ply}: the decider refutes it there",
                mv.to_usi()
            ),
        ),
        SolveResult::Unknown { .. } => CfOutcome::decided(
            op,
            CfVerdict::Undetermined,
            "decider",
            format!(
                "{} at ply {target_ply} could not be decided within the decider pool",
                mv.to_usi()
            ),
        ),
    }
}
