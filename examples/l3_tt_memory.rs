//! L3 TT-memory measurement runner (Issue #26; follow-up to L2 P6).
//!
//! Measures the TT engine (`TtSolver`) directly — `DfpnSolver`'s TT
//! path is a thin wrapper around it, so the search counters are the
//! same ones the L1/L2 runs reported.
//!
//! Modes (env `L3_MODE`):
//!   single — one cold solve of `L3_SFEN` (or a named position via
//!            `L3_NAME`).
//!   seq    — a multi-solve session: one `TtSolver` is reused over
//!            the comma-separated `L3_SEQ` of named positions, with
//!            the `L3_BOUNDARY` operation applied at each solve
//!            boundary (clear | retain_gen | retain_nogen |
//!            retain_decided). This is the only mode in which
//!            cross-solve retention and the generation victim signal
//!            can be measured at all: plain `solve` clears the table.
//!
//! Configuration (env):
//!   L3_TT_MB        nominal TT size in MiB (default 64)
//!   L3_VISIT_BUDGET per-solve visit budget (default 100000000)
//!   L3_OKA_BUDGET   visit budget for `oka` steps (default 5000000)
//!   RT_TT_WAYS      TT associativity, power of two (default 8)
//!   RT_TT_POLICY    victim policy variant (default 0 = current)
//!
//! No deadline is used: the visit budget is the deterministic stop.

use rust_tsume::board::Board;
use rust_tsume::tt_dfpn::{TtBoundary, TtSearchStats, TtSolver, TtVerdict};
use std::time::Instant;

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

fn env_u64(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn named_sfen(name: &str) -> Option<&'static str> {
    // SFENs from bench/problems_phase_t.tsv (same set as L1/L2).
    Some(match name {
        "z010" => "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        "z027" => "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        "z147" => "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
        "muso" => "3+P5/5s1k1/5p3/7b1/3L1B3/3L5/3L5/3R5/9 b G2Pr3g3s4nl14p 1",
        "z206" => "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1",
        "oka" => "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1",
        _ => return None,
    })
}

fn print_stats(tag: &str, name: &str, stats: &TtSearchStats, wall_ms: u128) {
    let verdict = match stats.verdict {
        TtVerdict::Mate => "mate",
        TtVerdict::NoMate => "nomate",
        TtVerdict::Unknown => "unknown",
    };
    let dom_hits = stats.dom_proof_hits + stats.dom_disproof_hits;
    println!(
        "L3S\t{tag}\tname={name}\tverdict={verdict}\tvisits={}\twall_ms={wall_ms}\tentries_start={}\tentries_end={}\tmax_depth={}\tdom_hits={dom_hits}\tlookups={}\thits={}\tmisses={}\tmiss_after_eviction={}\tstores={}\tstore_new={}\tstore_replace_same_key={}\tevictions={}\trederive_episodes={}\trederive_visits={}\trederive_max={}\trederive_b0={}\trederive_b10={}\trederive_b100={}\trederive_b1000={}\trederive_bbig={}\trederive_episodes_all={}\trederive_visits_gross={}\ttt_policy={}\tpeak_rss_kb={}",
        stats.visits,
        stats.tt_entries_start,
        stats.tt_entries,
        stats.max_depth,
        stats.tt_lookups,
        stats.tt_hits,
        stats.tt_misses,
        stats.tt_miss_after_eviction,
        stats.tt_stores,
        stats.tt_store_new,
        stats.tt_store_replace_same_key,
        stats.tt_evictions,
        stats.tt_rederive_episodes,
        stats.tt_rederive_visits,
        stats.tt_rederive_max,
        stats.tt_rederive_b0,
        stats.tt_rederive_b10,
        stats.tt_rederive_b100,
        stats.tt_rederive_b1000,
        stats.tt_rederive_bbig,
        stats.tt_rederive_episodes_all,
        stats.tt_rederive_visits_gross,
        stats.tt_policy,
        peak_rss_kb(),
    );
}

fn main() {
    let mode = std::env::var("L3_MODE").unwrap_or_else(|_| "single".to_string());
    let tt_mb = env_u64("L3_TT_MB", 64) as usize;
    let visit_budget = env_u64("L3_VISIT_BUDGET", 100_000_000);
    let oka_budget = env_u64("L3_OKA_BUDGET", 5_000_000);

    let mut solver = TtSolver::new(tt_mb);
    solver.set_l1(true);
    let (ways, clusters, entry_bytes, capacity) = solver.tt_geometry();
    println!(
        "L3G\ttt_mb_nominal={tt_mb}\tways={ways}\tclusters={clusters}\tentry_bytes={entry_bytes}\tcapacity_entries={capacity}\ttable_bytes={}",
        entry_bytes * capacity,
    );

    match mode.as_str() {
        "single" => {
            let (name, sfen) = if let Ok(name) = std::env::var("L3_NAME") {
                let sfen = named_sfen(&name).expect("unknown L3_NAME");
                (name, sfen.to_string())
            } else {
                ("custom".to_string(), std::env::var("L3_SFEN").expect("L3_SFEN or L3_NAME required"))
            };
            let board = Board::from_sfen(&sfen).expect("invalid SFEN");
            solver.configure(true, true, visit_budget, None, None);
            let t0 = Instant::now();
            let stats = solver.solve(&board);
            print_stats("single", &name, &stats, t0.elapsed().as_millis());
        }
        "seq" => {
            let boundary = match std::env::var("L3_BOUNDARY").ok().as_deref() {
                Some("retain_gen") => TtBoundary::RetainGen,
                Some("retain_nogen") => TtBoundary::RetainNoGen,
                Some("retain_decided") => TtBoundary::RetainDecided,
                _ => TtBoundary::Clear,
            };
            let seq = std::env::var("L3_SEQ").expect("L3_SEQ is required in seq mode");
            let mut total_visits: u64 = 0;
            let mut total_wall: u128 = 0;
            for (i, name) in seq.split(',').enumerate() {
                let name = name.trim();
                let sfen = named_sfen(name).expect("unknown position in L3_SEQ");
                let board = Board::from_sfen(sfen).expect("invalid SFEN");
                let budget = if name == "oka" { oka_budget } else { visit_budget };
                solver.configure(true, true, budget, None, None);
                let t0 = Instant::now();
                let stats = solver.solve_with_boundary(&board, boundary);
                let wall = t0.elapsed().as_millis();
                total_visits += stats.visits;
                total_wall += wall;
                print_stats(&format!("seq{i}"), name, &stats, wall);
            }
            println!(
                "L3T\ttotal_visits={total_visits}\ttotal_wall_ms={total_wall}\tpeak_rss_kb={}",
                peak_rss_kb(),
            );
        }
        other => panic!("unknown L3_MODE: {other}"),
    }
}
