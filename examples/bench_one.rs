//! Single-position df-pn runner for the Phase 1-1 measurement
//! driver (bench/run_matrix.py). One process solves one position,
//! so every invocation is a cold start for process-level caches;
//! with RT_BENCH_REPEAT=1 the same solver solves the position a
//! second time and the second line is labelled phase=warm (the
//! proof-pieces cache survives across solve() calls on one solver,
//! everything else is reset by solve()).
//!
//! Configuration comes from the environment so the driver records
//! exactly what it set:
//!   RT_BENCH_SFEN        position (required)
//!   RT_BENCH_DEADLINE_MS per-solve solver deadline (default 60000)
//!   RT_BENCH_PROOF_ONLY  1 = ProofOnly mode (no refinement/filter)
//!   RT_BENCH_REPEAT      1 = solve twice, second line phase=warm
//!   RT_EST_DEPTH / RT_EST_BUDGET / RT_EST_LAZY   estimation knobs
//!   RT_DFPN_PROFILE      1 = profile split on stderr (driver parses
//!                        the estimate call count and estimate time)
//!
//! Output: one tab-separated key=value line per solve, prefixed
//! BENCH1. proof_ms is the solver's own proof-phase clock
//! (DfpnSolver::last_proof_ms); total_ms is the wall clock of the
//! whole solve() call, so post_ms = total_ms - proof_ms covers
//! refinement, mudaai filtering and, on a proof-pieces root hit,
//! the refinement of the reused line. NOTE: visits=0 / proof_ms=0
//! on a warm hit does NOT mean zero cost -- verification of the
//! stored proof tree and line refinement still run, and their cost
//! shows up in total_ms / post_ms, not in proof_ms.
use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use std::time::{Duration, Instant};

fn peak_rss_kb() -> u64 {
    // Linux VmHWM (peak resident set size of this process).
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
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

fn main() {
    let sfen = std::env::var("RT_BENCH_SFEN").expect("RT_BENCH_SFEN is required");
    let deadline_ms: u64 = std::env::var("RT_BENCH_DEADLINE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60_000);
    let proof_only = std::env::var("RT_BENCH_PROOF_ONLY").map(|v| v == "1").unwrap_or(false);
    let repeat = std::env::var("RT_BENCH_REPEAT").map(|v| v == "1").unwrap_or(false);

    let board = Board::from_sfen(&sfen).expect("invalid SFEN");
    let mut solver = DfpnSolver::new(100_000_000);
    solver.set_proof_only(proof_only);

    let phases: &[&str] = if repeat { &["cold", "warm"] } else { &["cold"] };
    for phase in phases {
        solver.set_cancellation(None, Some(Instant::now() + Duration::from_millis(deadline_ms)));
        let hits_before = solver.proof_pieces_hits();
        let t0 = Instant::now();
        let result = solver.solve(&board);
        let total_ms = t0.elapsed().as_millis();
        let proof_ms = solver.last_proof_ms();
        let (verdict, pvlen) = match &result {
            DfpnResult::Mate { pv, .. } => ("mate", pv.len() as i64),
            DfpnResult::NoMate { .. } => ("nomate", -1),
            DfpnResult::Unknown { .. } => ("unknown", -1),
        };
        let (visits, nodes) = match &result {
            DfpnResult::Mate { visits, nodes, .. }
            | DfpnResult::NoMate { visits, nodes }
            | DfpnResult::Unknown { visits, nodes } => (*visits, *nodes),
        };
        println!(
            "BENCH1\tphase={phase}\tverdict={verdict}\tpvlen={pvlen}\tproof_ms={proof_ms}\ttotal_ms={total_ms}\tpost_ms={}\test_nodes={}\tmax_depth={}\tvisits={visits}\tnodes={nodes}\tpp_hits={}\tpeak_rss_kb={}",
            total_ms.saturating_sub(proof_ms),
            solver.est_nodes(),
            solver.max_depth(),
            solver.proof_pieces_hits() - hits_before,
            peak_rss_kb(),
        );
        use std::io::Write;
        std::io::stdout().flush().unwrap();
    }
}
