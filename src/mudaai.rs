//! Futile interposition (mudaai) handling, ported from the approach that
//! worked for KHO (`script/mudaai_filter.py`): never invent or rewrite a
//! move, only delete an interposition + its capture (a pair, or a whole
//! consecutive chain), and only when the shortened line passes a full
//! independent replay whose final position is strict mate or mate modulo
//! futile interpositions.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::movegen::{captures_on, checking_moves, evasion_moves, in_check, is_mated, legal_moves};
use crate::piece::{Color, PieceKind};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Cross-call thread-local cache of *proven* `mate_modulo` results. An `Ok`
/// result is a budget-independent fact about the position (budget
/// or depth exhaustion returns `Err`, never a verdict), so it may be
/// shared between calls without global mutex contention; the exclusion
/// search asks about the same terminal positions at many search nodes.
/// Capped: once full, results simply stop being stored.
///
/// The key is [`Board::position_key`] (~128 bits), not the 64-bit
/// Zobrist key: this cache is consulted by the independent line
/// verifier, so a collision would let the filter and the verifier
/// agree on a wrong verdict for a different position.
const MATE_MODULO_CACHE_CAP: usize = 200_000;

/// Board-layout key for `mate_modulo`: `(board_hash, board_hash2, defender_is_white)`.
/// `mate_modulo` never reads the attacker's hand and is monotone in the defender's
/// hand `H_D`:
/// - `mate_modulo(B, H_D) == true` implies `mate_modulo(B, H_D') == true` for all `H_D' <= H_D`.
/// - `mate_modulo(B, H_D) == false` implies `mate_modulo(B, H_D') == false` for all `H_D' >= H_D`.
type MateModuloBoardKey = (u64, u64, bool);

#[inline]
fn mate_modulo_board_key(board: &Board) -> MateModuloBoardKey {
    (
        board.board_hash,
        board.board_hash2,
        board.turn == Color::White,
    )
}

#[inline]
fn hand_leq(a: &[u8; 7], b: &[u8; 7]) -> bool {
    a[0] <= b[0]
        && a[1] <= b[1]
        && a[2] <= b[2]
        && a[3] <= b[3]
        && a[4] <= b[4]
        && a[5] <= b[5]
        && a[6] <= b[6]
}

type MateModuloEntries = Vec<([u8; 7], bool)>;

thread_local! {
    static MATE_MODULO_CACHE: RefCell<HashMap<MateModuloBoardKey, MateModuloEntries>> =
        RefCell::new(HashMap::new());
}

fn mate_modulo_cache_get(bkey: MateModuloBoardKey, def_hand: &[u8; 7]) -> Option<bool> {
    MATE_MODULO_CACHE.with(|c| {
        let map = c.borrow();
        let entries = map.get(&bkey)?;
        for &(ref h, val) in entries {
            if val {
                if hand_leq(def_hand, h) {
                    return Some(true);
                }
            } else if hand_leq(h, def_hand) {
                return Some(false);
            }
        }
        None
    })
}

fn mate_modulo_cache_put(bkey: MateModuloBoardKey, def_hand: [u8; 7], value: bool) {
    MATE_MODULO_CACHE.with(|c| {
        let mut map = c.borrow_mut();
        if let Some(entries) = map.get_mut(&bkey) {
            // Avoid redundant entries already dominated by an existing one, and
            // prune weaker entries dominated by the new one.
            for &(ref h, val) in entries.iter() {
                if val == value
                    && ((value && hand_leq(&def_hand, h)) || (!value && hand_leq(h, &def_hand)))
                {
                    return;
                }
            }
            entries.retain(|&(ref h, val)| {
                if val != value {
                    return true;
                }
                if value {
                    !hand_leq(h, &def_hand)
                } else {
                    !hand_leq(&def_hand, h)
                }
            });
            if entries.len() < 16 {
                entries.push((def_hand, value));
            }
        } else if map.len() < MATE_MODULO_CACHE_CAP {
            map.insert(bkey, vec![(def_hand, value)]);
        }
    });
}

pub const MATE_MODULO_NODE_BUDGET: u64 = 50_000;

/// True if `mv` (a legal defence on `board`, defender to move and in check)
/// blocks a check without moving the king or capturing a piece.
pub fn is_interposition(board: &Board, mv: Move) -> bool {
    if !in_check(board, board.turn) {
        return false;
    }
    if let Some(from) = mv.from {
        if let Some(p) = board.squares[from as usize] {
            if p.kind == PieceKind::King {
                return false;
            }
        }
        if board.squares[mv.to as usize].is_some() {
            return false; // captures the checking piece: a real defence
        }
    }
    true
}

/// True if `board` (defender to move, in check) is mate modulo mudaai:
/// every legal defence is an interposition that some attacker capture
/// turns into another mate-modulo position. Budget exhaustion, depth
/// exhaustion, deadline, or cancellation returns `Err(StopReason)`,
/// which callers must treat as "not verified", never as mate.
fn mate_modulo_ctl(board: &Board, depth: usize, ctl: &mut Control) -> Result<bool, StopReason> {
    ctl.step()?;
    if depth == 0 && !in_check(board, board.turn) {
        return Ok(false);
    }
    let bkey = mate_modulo_board_key(board);
    let def_hand = *board.hand(board.turn);
    if let Some(v) = mate_modulo_cache_get(bkey, &def_hand) {
        return Ok(v);
    }
    if depth > 40 {
        if is_mated(board) {
            return Ok(true);
        }
        return Err(StopReason::NodeBudget);
    }
    // Defences of an in-check position, generated directly (the
    // union of `evasion_moves` is exactly the legal move set here);
    // filtering the full legal list spent most of its time on drops
    // to irrelevant squares.
    let (real, inters) = evasion_moves(board);
    if !real.is_empty() {
        // A real defence (king move or capture of the checking piece) remains.
        // Regardless of defender's hand, this board layout has a real defence,
        // so store `[0; 7]` (dominates all `def_hand >= [0; 7]`).
        mate_modulo_cache_put(bkey, [0u8; 7], false);
        return Ok(false);
    }
    if inters.is_empty() {
        mate_modulo_cache_put(bkey, def_hand, true);
        return Ok(true);
    }
    // Fast pre-pass: if any interposition cannot be captured while maintaining
    // check, this position is immediately not mate-modulo.
    let mut work = board.clone();
    let mut inter_caps: Vec<(Move, Vec<Move>)> = Vec::with_capacity(inters.len());
    let mut drop_count_on_sq = [0u8; 81];
    let mut result = true;
    for mv in inters {
        let undo_inter = work.make_move(mv);
        let captures = captures_on(&work, mv.to);
        if captures.is_empty() {
            work.unmake_move(mv, undo_inter);
            result = false;
            break;
        }
        let mut checking_caps = Vec::with_capacity(captures.len());
        for cap in captures {
            let undo_cap = work.make_move(cap);
            let still_check = in_check(&work, work.turn);
            work.unmake_move(cap, undo_cap);
            if still_check {
                checking_caps.push(cap);
            }
        }
        work.unmake_move(mv, undo_inter);
        if checking_caps.is_empty() {
            result = false;
            break;
        }
        if mv.from.is_none() {
            drop_count_on_sq[mv.to as usize] = drop_count_on_sq[mv.to as usize].saturating_add(1);
        }
        inter_caps.push((mv, checking_caps));
    }
    if result {
        // Track squares where a full-hand dominance probe already proved all
        // drop interpositions on `sq` futile (`H_D - e_p <= H_D`).
        let mut drop_sq_proven = [false; 81];
        let mut drop_sq_probed = [false; 81];
        for (mv, checking_caps) in inter_caps {
            if mv.from.is_none() {
                let sq = mv.to as usize;
                if drop_sq_proven[sq] {
                    continue;
                }
                // When multiple piece types can drop on the same square `sq`,
                // probe with the defender's full (undecremented) hand `def_hand`
                // on the captured board: if `true`, monotonicity in `H_D` proves
                // every drop piece type on `sq` futile in a single call.
                if drop_count_on_sq[sq] >= 2 && !drop_sq_probed[sq] && depth < 32 {
                    drop_sq_probed[sq] = true;
                    let undo_inter = work.make_move(mv);
                    let mut all_drops_futile = false;
                    for &cap in &checking_caps {
                        let undo_cap = work.make_move(cap);
                        let mut probe_board = work.clone();
                        // Restore defender's hand to `def_hand` (strictly >= current hand).
                        *probe_board.hand_mut(probe_board.turn) = def_hand;
                        let sub = mate_modulo_ctl(&probe_board, depth + 1, ctl);
                        work.unmake_move(cap, undo_cap);
                        if matches!(sub, Ok(true)) {
                            all_drops_futile = true;
                            break;
                        }
                        if let Err(StopReason::Cancelled | StopReason::Deadline) = sub {
                            work.unmake_move(mv, undo_inter);
                            return sub;
                        }
                    }
                    work.unmake_move(mv, undo_inter);
                    if all_drops_futile {
                        drop_sq_proven[sq] = true;
                        continue;
                    }
                }
            }
            let undo_inter = work.make_move(mv);
            let mut futile = false;
            for cap in checking_caps {
                let undo_cap = work.make_move(cap);
                let sub = mate_modulo_ctl(&work, depth + 1, ctl);
                work.unmake_move(cap, undo_cap);
                if sub? {
                    futile = true;
                    break;
                }
            }
            work.unmake_move(mv, undo_inter);
            if !futile {
                result = false;
                break;
            }
        }
    }
    mate_modulo_cache_put(bkey, def_hand, result);
    Ok(result)
}

/// Replay `pv` from `board`: every attacker move is a legal checking
/// move, every defender move is legal, and the line ends with the
/// *defender* to move in strict mate or mate modulo mudaai.
pub fn verify_line_modulo(board: &Board, pv: &[Move]) -> bool {
    if pv.is_empty() {
        return false;
    }
    verify_line_modulo_for(board, pv, board.turn)
}

/// Role-explicit form of [`verify_line_modulo`]: `attacker` is the
/// attacking colour (which need not be the side to move at `board`).
/// Rejects any line whose final position has the attacker to move
/// (e.g. the attacker mated or mate-modulo by a reverse check).
pub fn verify_line_modulo_for(board: &Board, pv: &[Move], attacker: Color) -> bool {
    let mut ctl = Control::unlimited();
    verify_line_modulo_controlled(board, pv, attacker, &mut ctl).unwrap_or(false)
}

/// Controlled form of [`verify_line_modulo_for`], honouring [`Control`]
/// budget, deadline, and cancellation across replay and `mate_modulo`.
pub fn verify_line_modulo_controlled(
    board: &Board,
    pv: &[Move],
    attacker: Color,
    ctl: &mut Control,
) -> Result<bool, StopReason> {
    ctl.check_now()?;
    let mut cur = board.clone();
    for mv in pv {
        ctl.step()?;
        let legal = if cur.turn == attacker {
            checking_moves(&cur)
        } else {
            legal_moves(&cur)
        };
        if !legal.contains(mv) {
            return Ok(false);
        }
        cur = cur.apply(*mv);
    }
    if cur.turn != attacker.opp() {
        return Ok(false);
    }
    if is_mated(&cur) {
        return Ok(true);
    }
    if !in_check(&cur, cur.turn) {
        return Ok(false);
    }
    is_mate_modulo_controlled(&cur, ctl)
}

/// Controlled form of [`is_mate_modulo_checked`], sharing [`Control`]
/// stop flag / deadline / node budget while capping internal
/// `mate_modulo` work at [`MATE_MODULO_NODE_BUDGET`].
pub fn is_mate_modulo_controlled(board: &Board, ctl: &mut Control) -> Result<bool, StopReason> {
    is_mate_modulo_capped(board, ctl, MATE_MODULO_NODE_BUDGET)
}

/// Funded form of [`is_mate_modulo_controlled`]: the internal
/// `mate_modulo` work is capped only by the caller's own remaining
/// node budget (shared stop flag and deadline), not by the fixed
/// [`MATE_MODULO_NODE_BUDGET`]. The exclusion search
/// (`crate::solver::Solver`) uses this form: its verdicts at
/// interposition-only defender nodes rest on this check, so a fixed
/// internal cap made the whole search abort deterministically once
/// a position's modulo tree exceeded the cap, no matter how much
/// budget the search itself still had (z053: abort at exactly
/// 2,084,675 nodes for outer budgets of 20M / 200M / 500M alike).
/// Budget or deadline exhaustion still returns `Err`, which callers
/// must treat as "undecided", never as "not mate".
pub fn is_mate_modulo_funded(board: &Board, ctl: &mut Control) -> Result<bool, StopReason> {
    is_mate_modulo_capped(board, ctl, u64::MAX)
}

fn is_mate_modulo_capped(board: &Board, ctl: &mut Control, cap: u64) -> Result<bool, StopReason> {
    ctl.check_now()?;
    let mut sub_ctl = ctl.sub_budget(cap);
    let res = mate_modulo_ctl(board, 0, &mut sub_ctl);
    ctl.absorb_child(&sub_ctl);
    if let Some(reason) = ctl.stop_reason() {
        return Err(reason);
    }
    res
}

/// Checked variant: `None` when the node budget ran out, so callers
/// that must not confuse "unproven" with "not mate" (the sakui
/// verifier) can keep the two apart.
pub fn is_mate_modulo_checked(board: &Board) -> Option<bool> {
    let mut ctl = Control::unlimited();
    is_mate_modulo_controlled(board, &mut ctl).ok()
}

/// Public wrapper: is this defender-to-move position mate modulo mudaai?
/// Budget exhaustion counts as "not verified" (false).
pub fn is_mate_modulo(board: &Board) -> bool {
    is_mate_modulo_checked(board).unwrap_or(false)
}

/// Indices i where pv[i] is a defender interposition and pv[i+1] captures it.
fn pair_starts_ctl(
    board: &Board,
    pv: &[Move],
    ctl: &mut Control,
) -> Result<Vec<usize>, StopReason> {
    let attacker = board.turn;
    let mut cur = board.clone();
    let mut starts = Vec::new();
    for (i, mv) in pv.iter().enumerate() {
        ctl.step()?;
        if cur.turn != attacker
            && i + 1 < pv.len()
            && is_interposition(&cur, *mv)
            && pv[i + 1].from.is_some()
            && pv[i + 1].to == mv.to
        {
            starts.push(i);
        }
        if !legal_moves(&cur).contains(mv) {
            return Ok(Vec::new());
        }
        cur = cur.apply(*mv);
    }
    Ok(starts)
}

/// Group pair starts into maximal runs spaced exactly 2 plies apart.
fn chains(starts: &[usize]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for &s in starts {
        if let Some(last) = out.last_mut() {
            if s == *last.last().unwrap() + 2 {
                last.push(s);
                continue;
            }
        }
        out.push(vec![s]);
    }
    out
}

/// Delete futile interposition pairs/chains from `pv` under [`Control`],
/// keeping a deletion only when the shortened line passes
/// `verify_line_modulo_controlled`.
pub fn filter_pv_controlled(
    board: &Board,
    pv: &[Move],
    ctl: &mut Control,
) -> Result<(Vec<Move>, usize), StopReason> {
    let mut pv: Vec<Move> = pv.to_vec();
    let mut removed = 0usize;
    loop {
        ctl.check_now()?;
        let starts = pair_starts_ctl(board, &pv, ctl)?;
        if starts.is_empty() {
            break;
        }
        let mut accepted = false;
        for chain in chains(&starts) {
            let mut groups: Vec<Vec<usize>> = Vec::new();
            if chain.len() > 1 {
                groups.push(chain.clone());
            }
            for s in &chain {
                groups.push(vec![*s]);
            }
            for group in groups {
                ctl.check_now()?;
                let drop: HashSet<usize> = group.iter().flat_map(|&s| [s, s + 1]).collect();
                let candidate: Vec<Move> = pv
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !drop.contains(i))
                    .map(|(_, m)| *m)
                    .collect();
                if !candidate.is_empty()
                    && verify_line_modulo_controlled(board, &candidate, board.turn, ctl)?
                {
                    removed += group.len();
                    pv = candidate;
                    accepted = true;
                    break;
                }
            }
            if accepted {
                break;
            }
        }
        if !accepted {
            break;
        }
    }
    Ok((pv, removed))
}

/// Delete futile interposition pairs/chains from `pv`, keeping a deletion
/// only when the shortened line passes `verify_line_modulo`.
/// Returns (filtered_pv, removed_pair_count).
pub fn filter_pv(board: &Board, pv: &[Move]) -> (Vec<Move>, usize) {
    let mut ctl = Control::unlimited();
    filter_pv_controlled(board, pv, &mut ctl).unwrap_or_else(|_| (pv.to_vec(), 0))
}

/// Truncate `pv` at the earliest prefix that already ends in mate
/// modulo mudaai (tail truncation, 2026-12-04, at the user's
/// direction): replay the line, and at every defender-to-move
/// position whose next PV move is an interposition, test whether the
/// prefix up to that point passes `verify_line_modulo_controlled`.
/// The first passing prefix is returned; the tail after it -- futile
/// interpositions played out to a strict mate -- is dropped whole.
///
/// Unlike [`filter_pv_controlled`], which *deletes* a pair in the
/// middle of the line and splices the remainder onto a changed
/// position, truncation never rewrites or splices a move: every kept
/// move is played from exactly the position the original line played
/// it from. It therefore also applies to movement-dependent futile
/// interpositions, whose capture advances the capturing piece (the
/// pair cannot be deleted, because the later moves depend on the
/// advanced position), as long as they sit in the line's tail: once
/// a position is mate modulo mudaai, no later move of the line is
/// needed. Interpositions in the middle of the line (followed by a
/// real defence) are out of scope here and remain the job of
/// [`filter_pv_controlled`].
///
/// Returns (truncated_pv, cut_ply_count). A line containing an
/// illegal move, or with no mate-modulo prefix, is returned
/// unchanged with a cut of 0.
pub fn truncate_pv_controlled(
    board: &Board,
    pv: &[Move],
    ctl: &mut Control,
) -> Result<(Vec<Move>, usize), StopReason> {
    let attacker = board.turn;
    let mut cur = board.clone();
    for k in 1..pv.len() {
        ctl.step()?;
        if !legal_moves(&cur).contains(&pv[k - 1]) {
            return Ok((pv.to_vec(), 0));
        }
        cur = cur.apply(pv[k - 1]);
        if cur.turn == attacker {
            continue; // truncation points are defender-to-move positions
        }
        // Mate modulo requires *every* defence to be an
        // interposition; if the line's own next defence is a real
        // one (king move / capture of the checking piece), this
        // position cannot qualify, so skip the verification.
        if !is_interposition(&cur, pv[k]) {
            continue;
        }
        if verify_line_modulo_controlled(board, &pv[..k], attacker, ctl)? {
            return Ok((pv[..k].to_vec(), pv.len() - k));
        }
    }
    Ok((pv.to_vec(), 0))
}

/// Truncate `pv` at the earliest mate-modulo prefix (see
/// [`truncate_pv_controlled`]). Returns (truncated_pv, cut_ply_count).
pub fn truncate_pv(board: &Board, pv: &[Move]) -> (Vec<Move>, usize) {
    let mut ctl = Control::unlimited();
    truncate_pv_controlled(board, pv, &mut ctl).unwrap_or_else(|_| (pv.to_vec(), 0))
}

/// Full modulo cleanup of a line: tail truncation, then pair
/// deletion, then tail truncation again (pair deletion can expose a
/// new mate-modulo tail). Every step keeps a shortening only when
/// the shortened line passes `verify_line_modulo_controlled`, so a
/// successful result always verifies modulo mudaai whenever the
/// input line did.
/// Returns (cleaned_pv, removed_pair_count, cut_ply_count).
pub fn filter_and_truncate_pv_controlled(
    board: &Board,
    pv: &[Move],
    ctl: &mut Control,
) -> Result<(Vec<Move>, usize, usize), StopReason> {
    let (pv, cut1) = truncate_pv_controlled(board, pv, ctl)?;
    let (pv, removed) = filter_pv_controlled(board, &pv, ctl)?;
    let (pv, cut2) = truncate_pv_controlled(board, &pv, ctl)?;
    Ok((pv, removed, cut1 + cut2))
}

/// Non-controlled form of [`filter_and_truncate_pv_controlled`].
/// Returns (cleaned_pv, removed_pair_count, cut_ply_count).
pub fn filter_and_truncate_pv(board: &Board, pv: &[Move]) -> (Vec<Move>, usize, usize) {
    let mut ctl = Control::unlimited();
    filter_and_truncate_pv_controlled(board, pv, &mut ctl).unwrap_or_else(|_| (pv.to_vec(), 0, 0))
}

/// Floor and no-deadline default for the node budget of one
/// [`select_nominal_pv`] call. The selection is presentation-layer
/// post-processing bounded by the caller's deadline and stop flag as
/// well: when either budget runs out, the caller keeps the incumbent
/// line, so a stop here never degrades a proven result.
/// `DfpnSolver` passes a dedicated sub-deadline (the time remaining
/// at the step minus a capped cleaning reserve) rather than its own
/// deadline, so the post-processing steps that follow selection keep
/// their share of the budget.
///
/// The budget actually used is derived from the time remaining to
/// the caller's deadline by [`selection_node_limit`]: a fixed cap
/// turned out to be the binding constraint for the hardest works
/// (z003's selection needs more than this many nodes; z221 / z045 /
/// z048 / z041 need more than 150M), so the cap must scale with the
/// time budget instead of sitting at one absolute value. This
/// constant remains as the floor (short deadlines still get a
/// meaningful budget) and as the budget when no deadline is given.
pub const SELECT_NOMINAL_NODE_LIMIT: u64 = 500_000_000;

/// Assumed selection speed used to translate a time budget into a
/// node budget, in nodes per millisecond. Deliberately set far above
/// the observed selection speed (~0.5M nodes/sec on the bench host),
/// so that whenever a deadline exists the deadline -- not the derived
/// node budget -- is what stops the search.
pub const SELECT_NOMINAL_NODES_PER_MS: u64 = 5_000;

/// Absolute runaway cap for [`selection_node_limit`]. High enough
/// that no realistic deadline / speed combination reaches it before
/// the deadline does; it exists so the selection stays bounded even
/// if a caller hands it an effectively unbounded deadline.
pub const SELECT_NOMINAL_NODE_LIMIT_MAX: u64 = 50_000_000_000;

/// Node budget for one [`select_nominal_pv`] call, derived from the
/// time remaining to the caller's deadline (`None` = no deadline).
/// See [`SELECT_NOMINAL_NODE_LIMIT`] for why the budget is derived
/// rather than fixed.
pub fn selection_node_limit(remaining_ms: Option<u64>) -> u64 {
    match remaining_ms {
        Some(ms) => {
            let by_time = (ms as u128 * SELECT_NOMINAL_NODES_PER_MS as u128)
                .min(SELECT_NOMINAL_NODE_LIMIT_MAX as u128) as u64;
            by_time.clamp(SELECT_NOMINAL_NODE_LIMIT, SELECT_NOMINAL_NODE_LIMIT_MAX)
        }
        None => SELECT_NOMINAL_NODE_LIMIT,
    }
}

/// How far past the incumbent line's length the nominal (mudaai
/// exclusion) search may look. An incumbent extracted from the strict
/// proof can be *shorter* than the nominal value (its defender
/// under-resisted) or much longer (it carries futile interposition
/// pairs the nominal accounting discards); the search depth must
/// cover the nominal value in both directions.
pub const SELECT_NOMINAL_EXTRA_PLIES: usize = 24;

/// Re-derive the presented line under the nominal (mudaai exclusion)
/// accounting, so the presented length is the nominal game value
/// rather than whatever line the strict proof happened to extract.
///
/// Rationale (Issue: PV selection soundness). The strict df-pn proof
/// optimises only for *existence* of mate; the line extracted from it
/// follows arbitrary defences, so its length routinely disagrees with
/// the work's nominal (sakui) length in both directions: futile
/// interposition pairs inflate it, early-collapsing defences deflate
/// it. Post-processing (pair removal, truncation) cannot repair this
/// in general, because removing an interposition pair whose capture
/// displaces the capturing piece breaks the rest of the line.
///
/// The exclusion solver ([`crate::solver::Solver`] with
/// `exclude_mudaai`) implements the nominal counting directly: futile
/// interpositions are not defences, and its iterative deepening
/// returns a line at the first depth that solves, i.e. a
/// defender-maximal line of exactly the nominal value. This function
/// runs that search from the root with a depth cap of
/// `incumbent.len() + SELECT_NOMINAL_EXTRA_PLIES` and returns its
/// line when
///
/// * the search reports `Mate`,
/// * the line differs from the incumbent (an equal line needs no
///   replacement), and
/// * the line passes the independent structural gate
///   [`verify_line_modulo`].
///
/// Anything else (no mate within the cap, budget / deadline / stop,
/// gate failure) returns `None` and the caller keeps the incumbent.
/// The nominal length itself is never an input: the depth is derived
/// by the search's own deepening, so this stays a blind solve.
pub fn select_nominal_pv(
    board: &Board,
    incumbent: &[Move],
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    deadline: Option<std::time::Instant>,
) -> Option<Vec<Move>> {
    use crate::solver::{SolveResult, Solver};
    if incumbent.is_empty() {
        return None;
    }
    if let Some(limit) = deadline {
        if std::time::Instant::now() >= limit {
            return None;
        }
    }
    if let Some(flag) = &stop {
        if flag.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
    }
    let cap = incumbent.len() + SELECT_NOMINAL_EXTRA_PLIES;
    let remaining_ms = deadline.map(|d| {
        d.saturating_duration_since(std::time::Instant::now())
            .as_millis() as u64
    });
    let node_limit = selection_node_limit(remaining_ms);
    let mut solver = Solver::new(node_limit);
    solver.set_exclude_mudaai(true);
    solver.set_cancellation(stop, deadline);
    let result = solver.solve(board, cap);
    if std::env::var_os("RT_SELECT_NOMINAL").is_some() {
        let (kind, nodes) = match &result {
            SolveResult::Mate { nodes, .. } => ("mate", *nodes),
            SolveResult::NoMateWithinDepth { nodes } => ("nomate_within", *nodes),
            SolveResult::Unknown { nodes } => ("unknown", *nodes),
        };
        eprintln!(
            "select_nominal_pv: verdict={kind} nodes={nodes} node_limit={node_limit} cap={cap}"
        );
    }
    match result {
        SolveResult::Mate { pv, .. } if pv != incumbent && verify_line_modulo(board, &pv) => {
            Some(pv)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mate_modulo_dominance_cache_and_drop_collapse_are_sound() {
        // 5a white king boxed in by its own lances (4a/6a) and pawns (4b/6b);
        // 5e black rook backed by 5i black lance checks along file 5.
        // Every interposition on 5b..5d is captured along file 5 while keeping check
        // and remains mate modulo mudaai regardless of defender/attacker hands.
        let full_hand = Board::from_sfen("3lkl3/3p1p3/9/9/4R4/9/9/9/4L4 w rb2g2s2nl3p 1").unwrap();
        let sub_hand = Board::from_sfen("3lkl3/3p1p3/9/9/4R4/9/9/9/4L4 w p 1").unwrap();
        let empty_hand = Board::from_sfen("3lkl3/3p1p3/9/9/4R4/9/9/9/4L4 w - 1").unwrap();
        let diff_atk_hand =
            Board::from_sfen("3lkl3/3p1p3/9/9/4R4/9/9/9/4L4 w P2G2S2Nrb2g2s2nl3p 1").unwrap();

        assert!(is_mate_modulo(&full_hand));
        assert!(is_mate_modulo(&sub_hand));
        assert!(is_mate_modulo(&empty_hand));
        assert!(is_mate_modulo(&diff_atk_hand));

        // Add a white gold on 4c guarding 5c: with an empty defender hand it is
        // still strict mate (mate_modulo = true), whereas any drop on 5c is defended
        // (capturing on 5c lets the gold recapture the rook), so mate_modulo = false.
        let with_guard_empty = Board::from_sfen("3lkl3/3p1p3/3g5/9/4R4/9/9/9/4L4 w - 1").unwrap();
        let with_guard_pawn = Board::from_sfen("3lkl3/3p1p3/3g5/9/4R4/9/9/9/4L4 w p 1").unwrap();
        let with_guard_many = Board::from_sfen("3lkl3/3p1p3/3g5/9/4R4/9/9/9/4L4 w gsp 1").unwrap();

        assert!(is_mate_modulo(&with_guard_empty));
        assert!(!is_mate_modulo(&with_guard_pawn));
        assert!(!is_mate_modulo(&with_guard_many));
        assert!(is_mate_modulo(&with_guard_empty));
    }
}
