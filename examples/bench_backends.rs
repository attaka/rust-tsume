//! Unified in-process benchmark comparing `rt-native` (ProofOnly/Full),
//! `sh-native` (feature `sh-native`, vendored shtsume v1.2.7e C FFI),
//! `sh-rust` (faithful Rust port), and `hybrid` on a TSV corpus.
//!
//! Usage:
//!   cargo run --release --features sh-native --example bench_backends -- bench/foundation/corpus.tsv [tt_mb] [timeout_ms]

use rust_tsume::board::Board;
use rust_tsume::engine::{solve_with_engine, EngineConfig, EngineKind, EngineVerdict};
use std::env;
use std::fs;

fn verdict_str(v: EngineVerdict) -> &'static str {
    match v {
        EngineVerdict::Mate => "mate",
        EngineVerdict::NoMate => "nomate",
        EngineVerdict::Unknown => "unknown",
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let tsv = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("bench/foundation/corpus.tsv");
    let tt_mb: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(64);
    let timeout_ms: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(10_000);

    let text = fs::read_to_string(tsv).expect("failed to read corpus TSV");
    let mut rows = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        if idx == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() >= 3 {
            rows.push((
                cols[0].to_string(),
                cols[1].to_string(),
                cols[2].to_string(),
            ));
        }
    }

    println!(
        "{:<18} | {:<38} | {:<38} | {:<36}",
        "name",
        "sh-native (ver/ply/n/srch/tot ms)",
        "sh-rust (ver/ply/n/srch/tot ms)",
        "rt-native-PO (ver/ply/v/srch/tot)"
    );
    println!("{}", "-".repeat(140));

    let mut sh_nat_ms = 0u64;
    let mut sh_rust_ms = 0u64;
    let mut rt_po_ms = 0u64;
    let mut sh_nat_srch_ms = 0u64;
    let mut sh_rust_srch_ms = 0u64;
    let mut rt_po_srch_ms = 0u64;
    let mut sh_nat_mate = 0usize;
    let mut sh_rust_mate = 0usize;
    let mut rt_po_mate = 0usize;

    for (name, _cat, sfen) in &rows {
        let Ok(board) = Board::from_sfen(sfen) else {
            continue;
        };

        let sh_nat_cfg = EngineConfig {
            kind: EngineKind::ShNative,
            tt_mb,
            timeout_ms: Some(timeout_ms),
            verify_independently: true,
            ..EngineConfig::default()
        };
        let sh_rust_cfg = EngineConfig {
            kind: EngineKind::ShRust,
            tt_mb,
            visit_budget: 20_000_000,
            timeout_ms: Some(timeout_ms),
            verify_independently: true,
            ..EngineConfig::default()
        };
        let rt_po_cfg = EngineConfig {
            kind: EngineKind::RtNative,
            tt_mb,
            visit_budget: 100_000_000,
            timeout_ms: Some(timeout_ms),
            proof_only: true,
            verify_independently: true,
            ..EngineConfig::default()
        };

        let r_sn = solve_with_engine(&board, &sh_nat_cfg);
        let r_sr = solve_with_engine(&board, &sh_rust_cfg);
        let r_rt = solve_with_engine(&board, &rt_po_cfg);

        sh_nat_ms += r_sn.elapsed_us / 1000;
        sh_rust_ms += r_sr.elapsed_us / 1000;
        rt_po_ms += r_rt.elapsed_us / 1000;
        sh_nat_srch_ms += r_sn.search_us / 1000;
        sh_rust_srch_ms += r_sr.search_us / 1000;
        rt_po_srch_ms += r_rt.search_us / 1000;
        if r_sn.verdict == EngineVerdict::Mate {
            sh_nat_mate += 1;
        }
        if r_sr.verdict == EngineVerdict::Mate {
            sh_rust_mate += 1;
        }
        if r_rt.verdict == EngineVerdict::Mate {
            rt_po_mate += 1;
        }

        println!(
            "{:<18} | {:<7} {:>2}p {:>7}n {:>6.1}/{:>6.1}ms | {:<7} {:>2}p {:>7}n {:>6.1}/{:>6.1}ms | {:<7} {:>2}p {:>7}v {:>6.1}/{:>6.1}ms",
            name,
            verdict_str(r_sn.verdict),
            r_sn.pv.len(),
            r_sn.nodes,
            r_sn.search_us as f64 / 1000.0,
            r_sn.elapsed_us as f64 / 1000.0,
            verdict_str(r_sr.verdict),
            r_sr.pv.len(),
            r_sr.nodes,
            r_sr.search_us as f64 / 1000.0,
            r_sr.elapsed_us as f64 / 1000.0,
            verdict_str(r_rt.verdict),
            r_rt.pv.len(),
            r_rt.nodes,
            r_rt.search_us as f64 / 1000.0,
            r_rt.elapsed_us as f64 / 1000.0,
        );
    }

    println!("{}", "-".repeat(140));
    println!(
        "SUMMARY (verified mates | search_ms / total_ms): sh-native={sh_nat_mate} ({sh_nat_srch_ms}/{sh_nat_ms}ms), sh-rust={sh_rust_mate} ({sh_rust_srch_ms}/{sh_rust_ms}ms), rt-native-PO={rt_po_mate} ({rt_po_srch_ms}/{rt_po_ms}ms)"
    );
}
