//! Benchmark harness (not part of the engine): for each work given as
//! TSV on stdin (`id<TAB>nominal<TAB>sfen`), run the nominal Solver
//! with a per-work deadline and node limit, and print one TSV line:
//! id, nominal, status(mate/nomate_within/unknown/error), pv_len,
//! nodes, millis, pv_has_interposition(0/1/-), pv_verified_nominal(0/1/-), pv
//!
//! Environment switches for the futility-cache ablation (Issue #23
//! S5 measurements): `RT_FUTILE_GUARD=0` disables the sennichite
//! guard (pre-guard behaviour), `RT_FUTILE_CACHE=0` disables the
//! futility cache itself. Both default to on.
use rust_tsume::board::Board;
use rust_tsume::mudaai::is_interposition;
use rust_tsume::solver::{verify_pv_excl, SolveResult, Solver};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let deadline_ms: u64 = args.get(1).map(|s| s.parse().unwrap()).unwrap_or(30_000);
    let node_limit: u64 = args
        .get(2)
        .map(|s| s.parse().unwrap())
        .unwrap_or(20_000_000);
    let strict = args.get(3).map(|s| s == "strict").unwrap_or(false);
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line.unwrap();
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let (id, nominal_s, sfen) = (parts[0], parts[1], parts[2]);
        let nominal: usize = nominal_s.parse().unwrap_or(0);
        let board = match Board::from_sfen(sfen) {
            Ok(b) => b,
            Err(e) => {
                writeln!(out, "{id}\t{nominal}\terror:{e}\t-\t-\t0\t-\t-\t").unwrap();
                out.flush().unwrap();
                continue;
            }
        };
        let start = Instant::now();
        let mut solver = Solver::new(node_limit);
        if strict {
            solver.set_exclude_mudaai(false);
        }
        if std::env::var("RT_FUTILE_GUARD").is_ok_and(|v| v == "0") {
            solver.set_futile_guard(false);
        }
        if std::env::var("RT_FUTILE_CACHE").is_ok_and(|v| v == "0") {
            solver.set_use_futile_cache(false);
        }
        solver.set_cancellation(None, Some(start + Duration::from_millis(deadline_ms)));
        let result = solver.solve(&board, nominal);
        let ms = start.elapsed().as_millis();
        match result {
            SolveResult::Mate { pv, nodes, .. } => {
                let verified = verify_pv_excl(&board, &pv);
                // Any interposition in the PV at a defender ply?
                let mut cur = board.clone();
                let mut has_inter = false;
                for (i, mv) in pv.iter().enumerate() {
                    if i % 2 == 1 && is_interposition(&cur, *mv) {
                        has_inter = true;
                    }
                    cur = cur.apply(*mv);
                }
                let pv_str: Vec<String> = pv.iter().map(|m| m.to_usi()).collect();
                writeln!(
                    out,
                    "{id}\t{nominal}\tmate\t{}\t{}\t{}\t{}\t{}\t{}",
                    pv.len(),
                    nodes,
                    ms,
                    has_inter as u8,
                    verified as u8,
                    pv_str.join(" ")
                )
                .unwrap();
            }
            SolveResult::NoMateWithinDepth { nodes } => {
                writeln!(
                    out,
                    "{id}\t{nominal}\tnomate_within\t-\t{}\t{}\t-\t-\t",
                    nodes, ms
                )
                .unwrap();
            }
            SolveResult::Unknown { nodes } => {
                writeln!(
                    out,
                    "{id}\t{nominal}\tunknown\t-\t{}\t{}\t-\t-\t",
                    nodes, ms
                )
                .unwrap();
            }
        }
        out.flush().unwrap();
    }
}
