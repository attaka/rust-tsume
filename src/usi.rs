//! USI protocol support: makes rust-tsume usable as a tsume engine in
//! USI GUIs (Shogidokoro / ShogiGUI etc.).
//!
//! Commands handled: `usi`, `isready`, `setoption`, `usinewgame`,
//! `position startpos|sfen ... [moves ...]`, `go mate <ms>|infinite`,
//! `go depth <plies>`, `go nodes <n>`, plain `go`, `stop`, `quit`,
//! `gameover` (ignored), plus debug extras `d` / `sfen`.
//!
//! `go mate` semantics (Shogidokoro convention): the argument is a
//! time limit in milliseconds, or `infinite`. The reply is exactly one
//! of:
//!   `checkmate <move> <move> ...`  -- forced mate with futile interpositions excluded: the PV
//!                                      contains no futile interpositions
//!                                      and ends in mate modulo mudaai
//!                                      (verified by replay)
//!   `checkmate nomate`              -- no mate exists (df-pn proof)
//!   `checkmate timeout`             -- not solved within the budget /
//!                                      stopped / no valid position loaded;
//!                                      NOT a no-mate claim
//!
//! When no valid position is loaded (initially, after `usinewgame`,
//! or after an invalid `position` command), `go mate` emits
//! `info string go error: no valid position` followed by
//! `checkmate timeout` (never returning a stale solution or
//! `checkmate nomate`), and plain `go` emits
//! `info string go error: no valid position` followed by
//! `bestmove resign`.
//!
//! Search runs on a worker thread so `stop` / `quit` are read while
//! searching. Cancellation is cooperative (stop flag + deadline) and
//! only ever produces `timeout`, never a false verdict.
//!
//! Plain `go` (no `mate`) replies with `bestmove <move>` when a mate
//! is found and `bestmove resign` otherwise, so game GUIs do not hang.

use crate::board::{Board, Move};
use crate::dfpn::{DfpnResult, DfpnSolver};
use crate::movegen::legal_moves;
use crate::solver::{verify_pv_excl, SolveResult, Solver};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const STARTPOS_SFEN: &str = "lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1";
pub const ENGINE_NAME: &str = concat!("rust-tsume ", env!("CARGO_PKG_VERSION"));
pub const ENGINE_AUTHOR: &str = "Muse (for Kotaro Ataka)";

#[derive(Debug, Clone, PartialEq)]
pub struct UsiOptions {
    pub hash_mb: u64,
    pub use_dfpn: bool,
    pub node_limit: u64,
    pub max_plies: usize,
    pub arena_cap: usize,
}

impl Default for UsiOptions {
    fn default() -> Self {
        UsiOptions {
            // `USI_Hash` is the TT size in MiB. The default comes from
            // `RT_TT_MB` when set, otherwise `DfpnSolver`'s default.
            hash_mb: std::env::var("RT_TT_MB")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(crate::dfpn::DEFAULT_TT_MB as u64)
                .max(1),
            use_dfpn: true,
            node_limit: 10_000_000,
            max_plies: 31,
            arena_cap: 3_000_000,
        }
    }
}

/// Build the df-pn solver for a USI search. `USI_Hash` is applied here:
/// it used to be accepted by `setoption` but never reached the engine.
fn make_dfpn(budget: u64, options: &UsiOptions) -> DfpnSolver {
    let mut dfpn = DfpnSolver::new(budget);
    dfpn.set_arena_cap(options.arena_cap);
    dfpn.set_tt_mb(options.hash_mb as usize);
    dfpn
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GoParams {
    pub mate: bool,
    pub mate_ms: Option<u64>,
    pub infinite: bool,
    pub depth: Option<usize>,
    pub nodes: Option<u64>,
    /// Fallback time budget from btime/wtime/byoyomi, if present.
    pub time_ms: Option<u64>,
}

pub fn parse_go(tokens: &[&str]) -> GoParams {
    let mut go = GoParams::default();
    let mut i = 1; // skip "go"
    while i < tokens.len() {
        match tokens[i] {
            "mate" => {
                go.mate = true;
                if i + 1 < tokens.len() {
                    if tokens[i + 1] == "infinite" {
                        go.infinite = true;
                        i += 2;
                    } else if let Ok(v) = tokens[i + 1].parse::<u64>() {
                        go.mate_ms = Some(v);
                        i += 2;
                    } else {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            "infinite" => {
                go.infinite = true;
                i += 1;
            }
            "depth" => {
                if i + 1 < tokens.len() {
                    go.depth = tokens[i + 1].parse::<usize>().ok();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "nodes" => {
                if i + 1 < tokens.len() {
                    go.nodes = tokens[i + 1].parse::<u64>().ok();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "byoyomi" => {
                if i + 1 < tokens.len() {
                    if let Ok(v) = tokens[i + 1].parse::<u64>() {
                        if v > 0 {
                            go.time_ms = Some(v);
                        }
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "btime" | "wtime" | "binc" | "winc" | "ponder" => {
                // Consume a following numeric value if present, but do
                // not derive a mate budget from game clocks (byoyomi
                // above is the only clock we honour).
                if i + 1 < tokens.len() && tokens[i + 1].parse::<u64>().is_ok() {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    go
}

impl GoParams {
    fn deadline(&self) -> Option<Instant> {
        if self.infinite {
            return None;
        }
        if let Some(ms) = self.mate_ms {
            return Some(Instant::now() + Duration::from_millis(ms));
        }
        if self.mate {
            return None; // `go mate` with no number: no deadline
        }
        self.time_ms
            .map(|ms| Instant::now() + Duration::from_millis(ms))
    }
}

/// Parse a USI `position` command into a board.
pub fn parse_position(tokens: &[&str]) -> Result<Board, String> {
    if tokens.len() < 2 {
        return Err("position needs startpos or sfen".to_string());
    }
    let (mut board, mut idx) = match tokens[1] {
        "startpos" => (Board::from_sfen(STARTPOS_SFEN)?, 2),
        "sfen" => {
            let mut j = 2;
            let mut parts: Vec<&str> = Vec::new();
            while j < tokens.len() && tokens[j] != "moves" {
                parts.push(tokens[j]);
                j += 1;
            }
            if parts.len() < 3 {
                return Err("sfen needs at least board, turn and hands".to_string());
            }
            (Board::from_sfen(&parts.join(" "))?, j)
        }
        other => return Err(format!("unknown position kind {other}")),
    };
    if idx < tokens.len() {
        if tokens[idx] != "moves" {
            return Err(format!("expected `moves`, got {}", tokens[idx]));
        }
        idx += 1;
        while idx < tokens.len() {
            let mv =
                Move::from_usi(tokens[idx]).ok_or_else(|| format!("bad move {}", tokens[idx]))?;
            // Validate against the fully legal move list before
            // `Board::apply`, whose unwraps assume a generated move.
            // This rejects empty origins, opponent pieces, drops not
            // in hand or of undroppable kinds, illegal movement, and
            // impossible promotions -- promoting the king (`5i5h+`)
            // used to reach `promoted().unwrap()` and panic.
            // (Review P1-7, 2026-12-01.)
            if !legal_moves(&board).contains(&mv) {
                return Err(format!("illegal move {}", tokens[idx]));
            }
            board = board.apply(mv);
            idx += 1;
        }
    }
    Ok(board)
}

/// Apply one `setoption name <name> value <value>` command.
pub fn apply_setoption(options: &mut UsiOptions, tokens: &[&str]) -> Result<(), String> {
    // tokens: setoption name <name...> [value <value...>]
    let name_idx = tokens.iter().position(|t| *t == "name").ok_or("no name")?;
    let value_idx = tokens.iter().position(|t| *t == "value");
    let name_end = value_idx.unwrap_or(tokens.len());
    if name_idx + 1 >= name_end {
        return Err("empty option name".to_string());
    }
    let name: String = tokens[name_idx + 1..name_end]
        .join("")
        .to_ascii_lowercase()
        .replace('_', "");
    let value: String = match value_idx {
        Some(v) if v + 1 < tokens.len() => tokens[v + 1..].join(" "),
        _ => String::new(),
    };
    let parse_bool = |v: &str| -> Result<bool, String> {
        match v {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            other => Err(format!("bad bool {other}")),
        }
    };
    match name.as_str() {
        "usihash" => {
            let v = value
                .parse::<u64>()
                .map_err(|_| "bad USI_Hash".to_string())?;
            if !(1..=4096).contains(&v) {
                return Err(format!("USI_Hash out of range (1..=4096): {v}"));
            }
            options.hash_mb = v;
        }
        "usiponder" => {
            let _ = parse_bool(&value)?; // accepted, no pondering in a mate engine
        }
        "usedfpn" => {
            options.use_dfpn = parse_bool(&value)?;
        }
        "nodelimit" => {
            let v = value
                .parse::<u64>()
                .map_err(|_| "bad NodeLimit".to_string())?;
            if !(1..=1_000_000_000).contains(&v) {
                return Err(format!("NodeLimit out of range (1..=1000000000): {v}"));
            }
            options.node_limit = v;
        }
        "maxplies" => {
            let v = value
                .parse::<usize>()
                .map_err(|_| "bad MaxPlies".to_string())?;
            if !(1..=999).contains(&v) {
                return Err(format!("MaxPlies out of range (1..=999): {v}"));
            }
            options.max_plies = v;
        }
        "arenacap" => {
            let v = value
                .parse::<usize>()
                .map_err(|_| "bad ArenaCap".to_string())?;
            if !(1_000..=100_000_000).contains(&v) {
                return Err(format!("ArenaCap out of range (1000..=100000000): {v}"));
            }
            options.arena_cap = v;
        }
        other => return Err(format!("unknown option {other}")),
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub enum UsiMateResult {
    Mate(Vec<Move>),
    Nomate,
    Timeout,
}

pub fn format_mate_result(result: &UsiMateResult) -> String {
    match result {
        UsiMateResult::Mate(pv) => {
            let moves: Vec<String> = pv.iter().map(|m| m.to_usi()).collect();
            format!("checkmate {}", moves.join(" "))
        }
        UsiMateResult::Nomate => "checkmate nomate".to_string(),
        UsiMateResult::Timeout => "checkmate timeout".to_string(),
    }
}

pub fn format_bestmove_result(result: &UsiMateResult) -> String {
    match result {
        UsiMateResult::Mate(pv) if !pv.is_empty() => format!("bestmove {}", pv[0].to_usi()),
        _ => "bestmove resign".to_string(),
    }
}

/// Solve one position under USI `go` parameters.
/// Final confirmation step (2026-12-01, at the user's direction):
/// the search itself runs in mudaai-allowing mode; futile
/// interpositions are removed only here, by filtering
/// interposition+capture pairs out of the found line and verifying
/// the shortened line modulo mudaai. Pairs that cannot be removed
/// (meaningful interpositions -- 中合 -- and movement-dependent
/// ones) stay in the line. A tail of futile interpositions after
/// the last real defence is instead truncated at the earliest
/// mate-modulo prefix (`truncate_pv`), which never splices moves
/// and therefore also covers movement-dependent tails.
fn finalize_pv(board: &Board, pv: &[Move]) -> Vec<Move> {
    let (filtered, removed, cut) = crate::mudaai::filter_and_truncate_pv(board, pv);
    if (removed > 0 || cut > 0) && crate::mudaai::verify_line_modulo(board, &filtered) {
        filtered
    } else {
        pv.to_vec()
    }
}

pub fn solve_mate(
    board: &Board,
    options: &UsiOptions,
    go: &GoParams,
    stop: Option<Arc<AtomicBool>>,
) -> UsiMateResult {
    let deadline = go.deadline();
    let budget = go.nodes.unwrap_or(options.node_limit);

    // `go depth N`: exhaustive search to exactly that depth.
    if let Some(depth) = go.depth {
        let mut solver = Solver::new(budget);
        solver.set_exclude_mudaai(false);
        solver.set_cancellation(stop, deadline);
        return match solver.solve(board, depth) {
            SolveResult::Mate { pv, .. } => {
                let pv = finalize_pv(board, &pv);
                if verify_pv_excl(board, &pv) {
                    UsiMateResult::Mate(pv)
                } else {
                    UsiMateResult::Timeout
                }
            }
            // No mate *within the depth limit* is not a no-mate
            // proof: a longer mate may exist. Only df-pn's unbounded
            // proof may answer `nomate`. (Review P0-3, 2026-12-01.)
            SolveResult::NoMateWithinDepth { .. } => UsiMateResult::Timeout,
            _ => UsiMateResult::Timeout,
        };
    }

    if !options.use_dfpn {
        let mut solver = Solver::new(budget);
        solver.set_exclude_mudaai(false);
        solver.set_cancellation(stop, deadline);
        return match solver.solve(board, options.max_plies) {
            SolveResult::Mate { pv, .. } => {
                let pv = finalize_pv(board, &pv);
                if verify_pv_excl(board, &pv) {
                    UsiMateResult::Mate(pv)
                } else {
                    UsiMateResult::Timeout
                }
            }
            // Same as the `go depth` path: MaxPlies is a search cap,
            // not a no-mate proof. (Review P0-3, 2026-12-01.)
            SolveResult::NoMateWithinDepth { .. } => UsiMateResult::Timeout,
            _ => UsiMateResult::Timeout,
        };
    }

    // Phase 1: mudaai-allowing AND/OR with a quick node budget; the
    // found line is cleaned at the final confirmation step
    // (finalize_pv). A Mate here is final; anything else falls
    // through to df-pn for a proof or a deeper search. Note the
    // depth cap applies to the *allowing* length: a work whose
    // futile-interposition chains inflate that length beyond
    // MaxPlies is left to df-pn (phase 2), which has no depth cap.
    let mut remaining = budget;
    {
        let quick_budget = remaining.min(300_000);
        let mut solver = Solver::new(quick_budget);
        solver.set_exclude_mudaai(false);
        solver.set_cancellation(stop.clone(), deadline);
        let quick = solver.solve(board, options.max_plies);
        if let SolveResult::Mate { pv, .. } = &quick {
            let pv = finalize_pv(board, pv);
            if verify_pv_excl(board, &pv) {
                return UsiMateResult::Mate(pv);
            }
        }
        let used = match &quick {
            SolveResult::Mate { nodes, .. }
            | SolveResult::NoMateWithinDepth { nodes }
            | SolveResult::Unknown { nodes } => *nodes,
        };
        remaining = remaining.saturating_sub(used);
        let cancelled = stop
            .as_ref()
            .map(|s| s.load(Ordering::Relaxed))
            .unwrap_or(false)
            || deadline.map(|d| Instant::now() >= d).unwrap_or(false);
        if cancelled || remaining == 0 {
            return UsiMateResult::Timeout;
        }
    }

    // Phase 2: df-pn (unbounded proof; Nomate here is a real proof).
    let mut dfpn = make_dfpn(remaining, options);
    dfpn.set_cancellation(stop.clone(), deadline);
    let dfpn_result = dfpn.solve(board);
    let used = match &dfpn_result {
        DfpnResult::Mate { visits, .. }
        | DfpnResult::NoMate { visits, .. }
        | DfpnResult::Unknown { visits, .. } => *visits,
    };
    remaining = remaining.saturating_sub(used);
    match dfpn_result {
        DfpnResult::Mate { pv, .. } if verify_pv_excl(board, &pv) => {
            return UsiMateResult::Mate(pv);
        }
        DfpnResult::NoMate { .. } => return UsiMateResult::Nomate,
        _ => {}
    }

    // Phase 3: df-pn ran out of arena/visits. Fall back to the
    // mudaai-exclusion AND/OR search with the remaining global budget.
    // Unless we were cancelled.
    let cancelled = stop
        .as_ref()
        .map(|s| s.load(Ordering::Relaxed))
        .unwrap_or(false)
        || deadline.map(|d| Instant::now() >= d).unwrap_or(false);
    if cancelled || remaining == 0 {
        return UsiMateResult::Timeout;
    }
    let mut solver = Solver::new(remaining);
    solver.set_cancellation(stop, deadline);
    match solver.solve(board, options.max_plies) {
        SolveResult::Mate { pv, .. } if verify_pv_excl(board, &pv) => UsiMateResult::Mate(pv),
        _ => UsiMateResult::Timeout,
    }
}

#[derive(Clone)]
struct Output {
    inner: Arc<Mutex<std::io::Stdout>>,
}

impl Output {
    fn emit(&self, line: &str) {
        let mut out = self.inner.lock().unwrap();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

struct SearchingGuard(Arc<AtomicBool>);

impl Drop for SearchingGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn run_worker_with_guard<F>(guard: SearchingGuard, work: F) -> UsiMateResult
where
    F: FnOnce() -> UsiMateResult + std::panic::UnwindSafe,
{
    let _guard = guard;
    match std::panic::catch_unwind(work) {
        Ok(result) => result,
        Err(_) => UsiMateResult::Timeout,
    }
}

/// Run the USI loop on stdin/stdout until `quit` or EOF.
pub fn run() {
    let output = Output {
        inner: Arc::new(Mutex::new(std::io::stdout())),
    };
    let mut board: Option<Board> = None;
    let mut options = UsiOptions::default();
    let mut stop_flag: Option<Arc<AtomicBool>> = None;
    let searching = Arc::new(AtomicBool::new(false));
    let mut handle: Option<std::thread::JoinHandle<()>> = None;

    let stop_and_join = |stop_flag: &mut Option<Arc<AtomicBool>>,
                         handle: &mut Option<std::thread::JoinHandle<()>>| {
        if let Some(s) = stop_flag.as_ref() {
            s.store(true, Ordering::Relaxed);
        }
        if let Some(h) = handle.take() {
            let _ = h.join();
        }
    };

    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        match tokens[0] {
            "usi" => {
                output.emit(&format!("id name {ENGINE_NAME}"));
                output.emit(&format!("id author {ENGINE_AUTHOR}"));
                let hash_mb = options.hash_mb;
                output.emit(&format!(
                    "option name USI_Hash type spin default {hash_mb} min 1 max 4096"
                ));
                output.emit("option name USI_Ponder type check default false");
                output.emit("option name UseDFPN type check default true");
                output
                    .emit("option name NodeLimit type spin default 10000000 min 1 max 1000000000");
                output.emit("option name MaxPlies type spin default 31 min 1 max 999");
                output
                    .emit("option name ArenaCap type spin default 3000000 min 1000 max 100000000");
                output.emit("usiok");
            }
            "isready" => {
                if !searching.load(Ordering::Acquire) {
                    if let Some(h) = handle.take() {
                        let _ = h.join();
                    }
                }
                output.emit("readyok");
            }
            "setoption" => {
                if let Err(e) = apply_setoption(&mut options, &tokens) {
                    output.emit(&format!("info string setoption error: {e}"));
                }
            }
            "usinewgame" => {
                stop_and_join(&mut stop_flag, &mut handle);
                board = None;
            }
            "position" => {
                stop_and_join(&mut stop_flag, &mut handle);
                match parse_position(&tokens) {
                    Ok(b) => {
                        board = Some(b);
                    }
                    Err(e) => {
                        board = None;
                        output.emit(&format!("info string position error: {e}"));
                    }
                }
            }
            "go" => {
                if searching.load(Ordering::Acquire) {
                    output.emit("info string already searching");
                    continue;
                }
                if let Some(h) = handle.take() {
                    let _ = h.join();
                }
                let go = parse_go(&tokens);
                let Some(snapshot_board) = board.clone() else {
                    output.emit("info string go error: no valid position");
                    if go.mate {
                        output.emit(&format_mate_result(&UsiMateResult::Timeout));
                    } else {
                        output.emit(&format_bestmove_result(&UsiMateResult::Timeout));
                    }
                    continue;
                };
                let snapshot_options = options.clone();
                let stop = Arc::new(AtomicBool::new(false));
                stop_flag = Some(stop.clone());
                searching.store(true, Ordering::Release);
                let guard = SearchingGuard(searching.clone());
                let output2 = output.clone();
                let is_mate = go.mate;
                handle = Some(std::thread::spawn(move || {
                    let result = run_worker_with_guard(
                        guard,
                        std::panic::AssertUnwindSafe(move || {
                            solve_mate(&snapshot_board, &snapshot_options, &go, Some(stop))
                        }),
                    );
                    if is_mate {
                        output2.emit(&format_mate_result(&result));
                    } else {
                        if matches!(result, UsiMateResult::Timeout) {
                            output2.emit("info string timeout");
                        }
                        output2.emit(&format_bestmove_result(&result));
                    }
                }));
            }
            "stop" => {
                stop_and_join(&mut stop_flag, &mut handle);
            }
            "quit" => {
                stop_and_join(&mut stop_flag, &mut handle);
                break;
            }
            "gameover" => {
                // Notification from the GUI; nothing to do.
            }
            "d" | "sfen" => match &board {
                Some(b) => output.emit(&format!("info string {}", b.to_sfen())),
                None => output.emit("info string no valid position"),
            },
            other => {
                output.emit(&format!("info string unknown command: {other}"));
            }
        }
    }
    stop_and_join(&mut stop_flag, &mut handle);
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn usi_hash_reaches_the_tt_engine() {
        let options = UsiOptions {
            hash_mb: 32,
            ..UsiOptions::default()
        };
        let solver = make_dfpn(1_000, &options);
        assert_eq!(solver.tt_mb(), 32);
    }

    #[test]
    fn default_hash_matches_default_tt_size() {
        if std::env::var_os("RT_TT_MB").is_none() {
            assert_eq!(
                UsiOptions::default().hash_mb,
                crate::dfpn::DEFAULT_TT_MB as u64
            );
        }
    }

    #[test]
    fn setoption_rejects_out_of_range_values() {
        let mut opts = UsiOptions::default();
        let orig_hash = opts.hash_mb;
        assert!(
            apply_setoption(&mut opts, &["setoption", "name", "USI_Hash", "value", "0"]).is_err()
        );
        assert_eq!(opts.hash_mb, orig_hash);
        assert!(apply_setoption(
            &mut opts,
            &["setoption", "name", "USI_Hash", "value", "4097"]
        )
        .is_err());
        assert!(
            apply_setoption(&mut opts, &["setoption", "name", "NodeLimit", "value", "0"]).is_err()
        );
        assert!(apply_setoption(
            &mut opts,
            &["setoption", "name", "MaxPlies", "value", "1000"]
        )
        .is_err());
        assert!(apply_setoption(
            &mut opts,
            &["setoption", "name", "ArenaCap", "value", "999"]
        )
        .is_err());
        assert!(
            apply_setoption(&mut opts, &["setoption", "name", "USI_Hash", "value", "1"]).is_ok()
        );
        assert!(apply_setoption(
            &mut opts,
            &["setoption", "name", "USI_Hash", "value", "4096"]
        )
        .is_ok());
        assert!(apply_setoption(
            &mut opts,
            &["setoption", "name", "USI_Hash", "value", "128"]
        )
        .is_ok());
        assert_eq!(opts.hash_mb, 128);
    }

    #[test]
    fn worker_panic_resets_searching_flag_and_returns_timeout() {
        let searching = Arc::new(AtomicBool::new(true));
        let guard = SearchingGuard(searching.clone());
        let res = run_worker_with_guard(guard, || {
            panic!("simulated search panic");
        });
        assert_eq!(res, UsiMateResult::Timeout);
        assert!(!searching.load(Ordering::Acquire));
    }
}
