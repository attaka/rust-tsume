//! Issue #23 continuation: Solver-side mudaai mechanism comparison.
//!
//! Methods:
//!   excl  -- Solver with mudaai exclusion (semantics v2, in-search judgement)
//!   allow -- Solver with mudaai allowing (strict search), then the PV is
//!            shortened post-hoc with `mudaai::filter_pv` and the shortened
//!            line is independently checked with `verify_line_modulo`.
//!
//! Env:
//!   MV2_SFEN        position (required)
//!   MV2_METHOD      excl | allow
//!   MV2_NODE_LIMIT  Solver node limit (default 50_000_000)
//!   MV2_MAX_PLIES   iterative-deepening cap (default 199)
//!   MV2_DEADLINE_MS wall deadline for the search (default 240_000)
//!
//! Output: one MV2 line with verdict, nominal plies (primary metric),
//! strict plies (auxiliary), nodes, search wall ms, filter ms, peak RSS.

use rust_tsume::board::Board;
use rust_tsume::mudaai::{filter_pv, verify_line_modulo};
use rust_tsume::solver::{verify_pv, SolveResult, Solver};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn peak_rss_kb() -> u64 {
    if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
        for line in s.lines() {
            if let Some(rest) = line.strip_prefix("VmHWM:") {
                return rest
                    .trim()
                    .trim_end_matches(" kB")
                    .trim()
                    .parse()
                    .unwrap_or(0);
            }
        }
    }
    0
}

fn env_u64(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let sfen = std::env::var("MV2_SFEN").expect("MV2_SFEN is required");
    let method = std::env::var("MV2_METHOD").unwrap_or_else(|_| "excl".into());
    let node_limit = env_u64("MV2_NODE_LIMIT", 50_000_000);
    let max_plies = env_u64("MV2_MAX_PLIES", 199) as usize;
    let deadline_ms = env_u64("MV2_DEADLINE_MS", 240_000);

    let board = Board::from_sfen(&sfen).expect("invalid SFEN");
    let mut solver = Solver::new(node_limit);
    solver.set_exclude_mudaai(method == "excl");
    let stop = Arc::new(AtomicBool::new(false));
    solver.set_cancellation(
        Some(stop),
        Some(Instant::now() + Duration::from_millis(deadline_ms)),
    );

    let t0 = Instant::now();
    let result = solver.solve(&board, max_plies);
    let search_ms = t0.elapsed().as_millis();

    let (verdict, plies, nodes) = match &result {
        SolveResult::Mate { plies, nodes, .. } => ("mate", *plies as i64, *nodes),
        SolveResult::NoMateWithinDepth { nodes } => ("nomate_within", -1, *nodes),
        SolveResult::Unknown { nodes } => ("unknown", -1, *nodes),
    };

    let mut nominal: i64 = -1;
    let mut strict: i64 = -1;
    let mut filter_ms: u128 = 0;
    let mut filtered_verified = -1i64;
    let mut removed_pairs = -1i64;
    if let SolveResult::Mate { pv, .. } = &result {
        if method == "excl" {
            nominal = pv.len() as i64;
        } else {
            strict = pv.len() as i64;
            let tf = Instant::now();
            let (filtered, removed) = filter_pv(&board, pv);
            filter_ms = tf.elapsed().as_millis();
            removed_pairs = removed as i64;
            filtered_verified = usize::from(verify_line_modulo(&board, &filtered)) as i64;
            nominal = filtered.len() as i64;
            // The strict PV itself must verify strictly (solve() already
            // checks, but record it explicitly for the harness output).
            assert!(verify_pv(&board, pv), "strict PV failed verify_pv");
        }
    }

    println!(
        "MV2\tmethod={method}\tverdict={verdict}\tplies={plies}\tnominal={nominal}\tstrict={strict}\tremoved_pairs={removed_pairs}\tfiltered_verified={filtered_verified}\tnodes={nodes}\tsearch_ms={search_ms}\tfilter_ms={filter_ms}\tpeak_rss_kb={}",
        peak_rss_kb()
    );
}
