//! Single-problem isolated-process benchmark runner for formal multi-engine
//! evaluation (`sh-rust`, `sh-native`, `rt-native`) across three tiers:
//! - `proof_only`: pure search without independent certification or minimization
//! - `proof_dag_only`: search + complete ProofDag extraction + independent certification
//! - `full`: search + ProofDag certification + Phase S shortest-mate certification
//!
//! Usage (via environment variables):
//!   RT_ENGINE=sh-rust|sh-native|rt-native
//!   RT_SOLVE_MODE=proof_only|proof_dag_only|full
//!   RT_SFEN="..."
//!   RT_TT_MB=64
//!   RT_TIMEOUT_MS=15000
//!   RT_VISIT_BUDGET=100000000
//!   RT_SEARCH_LEVEL=0

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::engine::{solve_with_engine, EngineConfig, EngineKind, EngineVerdict};
use rust_tsume::shortest::{
    minimize_strict_mate_with_bounds, MinimizationPolicy, SharedBounds, ShortestOutcome,
};
use std::env;
use std::time::{Duration, Instant};

#[cfg(unix)]
fn peak_rss_kb() -> u64 {
    #[repr(C)]
    struct Timeval {
        tv_sec: i64,
        tv_usec: i64,
    }
    #[repr(C)]
    struct Rusage {
        ru_utime: Timeval,
        ru_stime: Timeval,
        ru_maxrss: i64,
        ru_ixrss: i64,
        ru_idrss: i64,
        ru_isrss: i64,
        ru_minflt: i64,
        ru_majflt: i64,
        ru_nswap: i64,
        ru_inblock: i64,
        ru_oublock: i64,
        ru_msgsnd: i64,
        ru_msgrcv: i64,
        ru_nsignals: i64,
        ru_nvcsw: i64,
        ru_nivcsw: i64,
    }
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }
    let mut ru = std::mem::MaybeUninit::<Rusage>::zeroed();
    let rc = unsafe { getrusage(0, ru.as_mut_ptr()) };
    if rc != 0 {
        return 0;
    }
    let ru = unsafe { ru.assume_init() };
    let raw = ru.ru_maxrss.max(0) as u64;
    if cfg!(target_os = "macos") {
        raw / 1024
    } else {
        raw
    }
}

#[cfg(not(unix))]
fn peak_rss_kb() -> u64 {
    0
}

fn verdict_str(v: EngineVerdict) -> &'static str {
    match v {
        EngineVerdict::Mate => "mate",
        EngineVerdict::NoMate => "nomate",
        EngineVerdict::Unknown => "unknown",
    }
}

fn main() {
    let engine_name = env::var("RT_ENGINE").unwrap_or_else(|_| "sh-rust".to_string());
    let mode_name = env::var("RT_SOLVE_MODE").unwrap_or_else(|_| "proof_dag_only".to_string());
    let sfen = env::var("RT_SFEN").expect("RT_SFEN is required");
    let tt_mb: usize = env::var("RT_TT_MB")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(64);
    let timeout_ms: u64 = env::var("RT_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(15_000);
    let visit_budget: u64 = env::var("RT_VISIT_BUDGET")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100_000_000);
    let search_level: u8 = env::var("RT_SEARCH_LEVEL")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let board = Board::from_sfen(&sfen).expect("valid SFEN");
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);

    let (
        verdict,
        raw_verdict,
        verified,
        pv_minimal,
        pv,
        proven_bound,
        nodes,
        tt_entries,
        search_us,
        elapsed_us,
        has_exact_dag,
    ) = match engine_name.as_str() {
        "rt-native" => {
            let mut solver = DfpnSolver::new(visit_budget);
            solver.set_use_tt_engine(true);
            solver.set_tt_mb(tt_mb.max(1));
            let sm = match mode_name.as_str() {
                "proof_only" => SolveMode::ProofOnly,
                "proof_dag_only" => SolveMode::ProofDagOnly,
                _ => SolveMode::Full,
            };
            solver.set_solve_mode(sm);
            solver.set_cancellation(None, Some(deadline));
            let t0 = Instant::now();
            let res = solver.solve(&board);
            let elapsed_us = t0.elapsed().as_micros() as u64;
            let search_us = solver.last_timings().proof_search_us;
            let has_dag = solver.last_proof_dag().is_some();
            let bound = solver.last_proven_upper_bound();
            match res {
                DfpnResult::Mate {
                    pv,
                    visits,
                    nodes,
                    pv_minimal,
                } => (
                    "mate",
                    "mate",
                    true,
                    pv_minimal,
                    pv,
                    bound,
                    visits,
                    nodes as u64,
                    search_us,
                    elapsed_us,
                    has_dag,
                ),
                DfpnResult::NoMate { visits, nodes } => (
                    "nomate",
                    "nomate",
                    true,
                    false,
                    Vec::new(),
                    None,
                    visits,
                    nodes as u64,
                    search_us,
                    elapsed_us,
                    false,
                ),
                DfpnResult::Unknown { visits, nodes } => (
                    "unknown",
                    "unknown",
                    false,
                    false,
                    Vec::new(),
                    None,
                    visits,
                    nodes as u64,
                    search_us,
                    elapsed_us,
                    false,
                ),
            }
        }
        "sh-rust" | "sh-native" | "hybrid" | "cooperative" => {
            let kind = match engine_name.as_str() {
                "sh-native" => EngineKind::ShNative,
                "hybrid" => EngineKind::Hybrid,
                "cooperative" => EngineKind::Cooperative,
                _ => EngineKind::ShRust,
            };
            let verify_independently = mode_name != "proof_only";
            let cfg = EngineConfig {
                kind,
                tt_mb,
                visit_budget,
                timeout_ms: Some(timeout_ms),
                search_level,
                proof_only: mode_name == "proof_only",
                verify_independently,
                stop: None,
            };
            let t0 = Instant::now();
            let res = solve_with_engine(&board, &cfg);
            let mut pv_minimal = false;
            let mut pv = res.pv;
            let mut bound = res.proven_bound;
            let has_dag = res.proof_dag.is_some();
            if mode_name == "full" && res.verdict == EngineVerdict::Mate && res.verified && has_dag
            {
                rust_tsume::sh_rust::clear_reusable_sh_tt();
                if let Some(ub) = bound {
                    let mut bounds = SharedBounds::new(board.turn, true);
                    let mut min_ctl = Control::new(None, Some(deadline), Some(visit_budget));
                    match minimize_strict_mate_with_bounds(
                        &board,
                        board.turn,
                        ub,
                        res.proof_dag.as_ref(),
                        &mut bounds,
                        MinimizationPolicy::ProofDagGuided,
                        &mut min_ctl,
                    ) {
                        ShortestOutcome::ExactMinimal {
                            strict_plies,
                            pv: min_pv,
                            ..
                        } => {
                            pv_minimal = true;
                            bound = Some(strict_plies);
                            // Apply mudaai filtering for nominal presentation if verified
                            let mut m_ctl = Control::new(None, Some(deadline), Some(200_000));
                            match rust_tsume::mudaai::filter_and_truncate_pv_controlled(
                                &board, &min_pv, &mut m_ctl,
                            ) {
                                Ok((filtered, removed, cut))
                                    if (removed > 0 || cut > 0)
                                        && !filtered.is_empty()
                                        && rust_tsume::solver::verify_pv_excl(
                                            &board, &filtered,
                                        ) =>
                                {
                                    pv = filtered;
                                }
                                _ => pv = min_pv,
                            }
                        }
                        ShortestOutcome::Incomplete {
                            best_plies,
                            best_pv,
                            ..
                        } => {
                            if best_plies < ub {
                                bound = Some(best_plies);
                                if let Some(bpv) = best_pv {
                                    pv = bpv;
                                }
                            }
                        }
                    }
                }
            }
            let elapsed_us = t0.elapsed().as_micros() as u64;
            (
                verdict_str(res.verdict),
                verdict_str(res.raw_verdict),
                res.verified,
                pv_minimal,
                pv,
                bound,
                res.nodes,
                res.tt_entries,
                res.search_us,
                elapsed_us,
                has_dag,
            )
        }
        other => panic!("unknown RT_ENGINE={other}"),
    };

    let pv_usi = pv.iter().map(|m| m.to_usi()).collect::<Vec<_>>().join(" ");
    let bound_str = proven_bound
        .map(|b| b.to_string())
        .unwrap_or_else(|| "-1".to_string());
    let rss = peak_rss_kb();
    println!(
        "ENGINE1\tengine={engine_name}\tmode={mode_name}\tverdict={verdict}\traw_verdict={raw_verdict}\tverified={}\tpv_minimal={}\tpvlen={}\tproven_bound={bound_str}\tnodes={nodes}\ttt_entries={tt_entries}\tsearch_us={search_us}\telapsed_us={elapsed_us}\tpeak_rss_kb={rss}\thas_exact_dag={}\tpv={pv_usi}",
        u8::from(verified),
        u8::from(pv_minimal),
        pv.len(),
        u8::from(has_exact_dag),
    );
}
