//! Single-position df-pn runner for the benchmark driver (`bench/run_matrix.py`).
//! One process solves one position, so every invocation is a cold start for
//! process-level caches; with `RT_BENCH_REPEAT=1` the same solver solves the
//! position a second time and the second line is labelled `phase=warm` (the
//! proof-pieces cache survives across `solve()` calls on one solver; everything
//! else is reset by `solve()`).
//!
//! Configuration comes from the environment:
//!   RT_BENCH_SFEN          position (required)
//!   RT_BENCH_DEADLINE_MS   per-solve solver deadline (default 60000)
//!   RT_BENCH_PROOF_ONLY    1 = ProofOnly mode (no refinement/filter)
//!   RT_BENCH_REPEAT        1 = solve twice, second line phase=warm
//!   RT_BENCH_DOMINANCE     0 = disable dominance pruning (default 1)
//!   RT_BENCH_VISIT_BUDGET  visit budget per solve (default 100000000)
//!   RT_EST_DEPTH / RT_EST_BUDGET / RT_EST_LAZY   estimation knobs
//!   RT_DFPN_PROFILE        1 = profile split on stderr (driver parses
//!                          the estimate call count and estimate time)
use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
fn peak_rss_kb() -> u64 {
    #[repr(C)]
    struct Rusage {
        _utime: [i64; 2],
        _stime: [i64; 2],
        ru_maxrss: isize,
        _rest: [isize; 13],
    }
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }
    let mut usage = std::mem::MaybeUninit::<Rusage>::zeroed();
    let rc = unsafe { getrusage(0, usage.as_mut_ptr()) };
    if rc == 0 {
        let usage = unsafe { usage.assume_init() };
        // On macOS, ru_maxrss is reported in bytes.
        (usage.ru_maxrss.max(0) as u64) / 1024
    } else {
        0
    }
}

#[cfg(not(target_os = "macos"))]
fn peak_rss_kb() -> u64 {
    // Linux VmHWM (peak resident set size of this process in KiB).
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

fn fmt_ms(us: u64) -> String {
    format!("{:.2}", us as f64 / 1000.0)
}

fn main() {
    let sfen = std::env::var("RT_BENCH_SFEN").expect("RT_BENCH_SFEN is required");
    let deadline_ms: u64 = std::env::var("RT_BENCH_DEADLINE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60_000);
    let proof_only = std::env::var("RT_BENCH_PROOF_ONLY")
        .map(|v| v == "1")
        .unwrap_or(false);
    let repeat = std::env::var("RT_BENCH_REPEAT")
        .map(|v| v == "1")
        .unwrap_or(false);
    let dominance = std::env::var("RT_BENCH_DOMINANCE")
        .map(|v| v != "0")
        .unwrap_or(true);
    let visit_budget: u64 = std::env::var("RT_BENCH_VISIT_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000_000);

    let board = Board::from_sfen(&sfen).expect("invalid SFEN");
    let mut solver = DfpnSolver::new(visit_budget);
    solver.set_proof_only(proof_only);
    solver.set_use_dominance(dominance);

    let phases: &[&str] = if repeat { &["cold", "warm"] } else { &["cold"] };
    for phase in phases {
        solver.set_cancellation(
            None,
            Some(Instant::now() + Duration::from_millis(deadline_ms)),
        );
        let hits_before = solver.proof_pieces_hits();
        let t0 = Instant::now();
        let result = solver.solve(&board);
        let total_ms = t0.elapsed().as_millis();
        let proof_ms = solver.last_proof_ms();
        let timings = solver.last_timings().clone();
        let proven_bound = solver
            .last_proven_upper_bound()
            .map(|b| b as i64)
            .unwrap_or(-1);
        let (verdict, pvlen, pv_minimal) = match &result {
            DfpnResult::Mate { pv, pv_minimal, .. } => {
                ("mate", pv.len() as i64, usize::from(*pv_minimal))
            }
            DfpnResult::NoMate { .. } => ("nomate", -1, 0),
            DfpnResult::Unknown { .. } => ("unknown", -1, 0),
        };
        let (visits, nodes) = match &result {
            DfpnResult::Mate { visits, nodes, .. }
            | DfpnResult::NoMate { visits, nodes }
            | DfpnResult::Unknown { visits, nodes } => (*visits, *nodes),
        };
        println!(
            "BENCH1\tphase={phase}\tverdict={verdict}\tpvlen={pvlen}\tproven_bound={proven_bound}\tpv_minimal={pv_minimal}\tproof_ms={proof_ms}\ttotal_ms={total_ms}\tpost_ms={}\troot_pp_ms={}\tharvest_extract_ms={}\tharvest_verify_ms={}\troot_rebuild_ms={}\troot_verify_ms={}\tpv_extract_ms={}\trefine_andor_ms={}\tmudaai_filter_ms={}\tpp_harvested={}\tpp_root_rebuilt={}\test_nodes={}\tmax_depth={}\tvisits={visits}\tnodes={nodes}\tdom_hits={}\tpp_hits={}\tpeak_rss_kb={}",
            total_ms.saturating_sub(proof_ms),
            fmt_ms(timings.root_pp_lookup_us),
            fmt_ms(timings.pp_harvest_extract_us),
            fmt_ms(timings.pp_harvest_verify_us),
            fmt_ms(timings.pp_root_rebuild_us),
            fmt_ms(timings.pp_root_verify_us),
            fmt_ms(timings.pv_extract_us),
            fmt_ms(timings.refine_andor_us),
            fmt_ms(timings.mudaai_filter_us),
            timings.pp_harvested,
            usize::from(timings.pp_root_rebuilt),
            solver.est_nodes(),
            solver.max_depth(),
            solver.dominance_hits(),
            solver.proof_pieces_hits() - hits_before,
            peak_rss_kb(),
        );
        use std::io::Write;
        std::io::stdout().flush().unwrap();
    }
}
