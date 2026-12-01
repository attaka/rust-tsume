//! Stage-separated z206 benchmark harness (Muse workstream,
//! Issue #7 milestone 1). One process = one stage = cold start.
//!
//! Stages (RT_STAGE):
//!   discover    SolveMode::ProofOnly — mate discovery only.
//!   dag         SolveMode::ProofDagOnly — verified ProofDag
//!               acquisition (DAG build + independent verify).
//!   full        SolveMode::Full — strict shortest proof attempt
//!               (refinement + mudaai filter), reports pv_minimal
//!               and the proven upper bound.
//!   disproof41  Independent AND/OR `Solver` with max_plies = 41:
//!               the bounded disproof of every shorter length
//!               that shortest-ness requires (Phase S invariant).
//!               No internal cancellation; the caller's external
//!               timeout is the bound, and a kill is recorded as
//!               a timeout data point by the driver.
//!   strict43    Independent AND/OR `Solver` with max_plies = 43:
//!               cross-check that the strict distance is 43.
//!
//! Common env: RT_STAGE_SFEN (required), RT_STAGE_DEADLINE_MS
//! (default 300000; df-pn stages only), RT_STAGE_VISIT_BUDGET
//! (default 100000000).
//!
//! Output: one `Z206STAGE` line with tab-separated key=value
//! fields, including peak RSS (Linux VmHWM).

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::solver::{SolveResult, Solver};
use std::time::{Duration, Instant};

fn peak_rss_kb() -> u64 {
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
    let stage = std::env::var("RT_STAGE").unwrap_or_else(|_| "discover".into());
    let sfen = std::env::var("RT_STAGE_SFEN").expect("RT_STAGE_SFEN required");
    let deadline_ms: u64 = std::env::var("RT_STAGE_DEADLINE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300_000);
    let visit_budget: u64 = std::env::var("RT_STAGE_VISIT_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000_000);
    let board = Board::from_sfen(&sfen).expect("invalid SFEN");

    match stage.as_str() {
        "discover" | "dag" | "full" => {
            let mode = match stage.as_str() {
                "discover" => SolveMode::ProofOnly,
                "dag" => SolveMode::ProofDagOnly,
                _ => SolveMode::Full,
            };
            let mut solver = DfpnSolver::new(visit_budget);
            solver.set_solve_mode(mode);
            solver.set_cancellation(
                None,
                Some(Instant::now() + Duration::from_millis(deadline_ms)),
            );
            let t0 = Instant::now();
            let result = solver.solve(&board);
            let total_ms = t0.elapsed().as_millis();
            let t = solver.last_timings().clone();
            let (verdict, pvlen, pv_minimal, visits, nodes) = match &result {
                DfpnResult::Mate {
                    pv,
                    pv_minimal,
                    visits,
                    nodes,
                } => (
                    "mate",
                    pv.len() as i64,
                    usize::from(*pv_minimal),
                    *visits,
                    *nodes,
                ),
                DfpnResult::NoMate { visits, nodes } => ("nomate", -1, 0, *visits, *nodes),
                DfpnResult::Unknown { visits, nodes } => ("unknown", -1, 0, *visits, *nodes),
            };
            println!(
                "Z206STAGE\tstage={stage}\tverdict={verdict}\tpvlen={pvlen}\tpv_minimal={pv_minimal}\tproven_bound={}\tproof_ms={}\ttotal_ms={total_ms}\tvisits={visits}\tnodes={nodes}\test_nodes={}\tmax_depth={}\tproof_dag_nodes={}\tproof_dag_bytes={}\tharvest_verify_ms={:.2}\troot_verify_ms={:.2}\trefine_andor_ms={:.2}\tmudaai_filter_ms={:.2}\tpeak_rss_kb={}",
                solver
                    .last_proven_upper_bound()
                    .map(|b| b as i64)
                    .unwrap_or(-1),
                solver.last_proof_ms(),
                solver.est_nodes(),
                solver.max_depth(),
                t.proof_dag_nodes,
                t.proof_dag_bytes,
                t.pp_harvest_verify_us as f64 / 1000.0,
                t.pp_root_verify_us as f64 / 1000.0,
                t.refine_andor_us as f64 / 1000.0,
                t.mudaai_filter_us as f64 / 1000.0,
                peak_rss_kb(),
            );
        }
        "disproof41" | "strict43" => {
            let bound: usize = if stage == "disproof41" { 41 } else { 43 };
            let mut solver = Solver::new(u64::MAX);
            let t0 = Instant::now();
            let result = solver.solve(&board, bound);
            let total_ms = t0.elapsed().as_millis();
            let (verdict, pvlen) = match &result {
                SolveResult::Mate { pv, .. } => ("mate", pv.len() as i64),
                SolveResult::NoMateWithinDepth { .. } => ("nomate_within_depth", -1),
                SolveResult::Unknown { .. } => ("unknown", -1),
            };
            println!(
                "Z206STAGE\tstage={stage}\tbound={bound}\tverdict={verdict}\tpvlen={pvlen}\ttotal_ms={total_ms}\tpeak_rss_kb={}",
                peak_rss_kb()
            );
        }
        other => {
            eprintln!("unknown RT_STAGE: {other}");
            std::process::exit(2);
        }
    }
}
