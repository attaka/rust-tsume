//! Pilot harness: df-pn only, per work from stdin TSV (id, nominal, sfen).
//! Prints: id, nominal, status, visits, arena_nodes, ms, strict_pv_len,
//! filtered_len, filtered_has_inter(0/1/-), filtered_verified(0/1/-)
use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::mudaai::{filter_pv, is_interposition, verify_line_modulo};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let deadline_ms: u64 = args.get(1).map(|s| s.parse().unwrap()).unwrap_or(60_000);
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
        let (id, nominal, sfen) = (parts[0], parts[1], parts[2]);
        let board = Board::from_sfen(sfen).unwrap();
        let start = Instant::now();
        let mut solver = DfpnSolver::new(100_000_000);
        solver.set_cancellation(None, Some(start + Duration::from_millis(deadline_ms)));
        let result = solver.solve(&board);
        let ms = start.elapsed().as_millis();
        match result {
            DfpnResult::Mate {
                pv,
                visits,
                nodes,
                pv_minimal,
            } => {
                // pv here is already nominal-refined or filtered by solve();
                // report it directly, plus a fresh filter check on it.
                let mut cur = board.clone();
                let mut has_inter = false;
                for (i, mv) in pv.iter().enumerate() {
                    if i % 2 == 1 && is_interposition(&cur, *mv) {
                        has_inter = true;
                    }
                    cur = cur.apply(*mv);
                }
                let verified = verify_line_modulo(&board, &pv);
                let _ = filter_pv(&board, &pv);
                writeln!(out, "{id}\t{nominal}\tmate\t{visits}\t{nodes}\t{ms}\tpvlen={}\tminimal={}\thas_inter={}\tverified={}",
                    pv.len(), pv_minimal, has_inter as u8, verified as u8).unwrap();
            }
            DfpnResult::NoMate { visits, nodes } => {
                writeln!(
                    out,
                    "{id}\t{nominal}\tnomate\t{visits}\t{nodes}\t{ms}\t-\t-\t-\t-"
                )
                .unwrap();
            }
            DfpnResult::Unknown { visits, nodes } => {
                writeln!(
                    out,
                    "{id}\t{nominal}\tunknown\t{visits}\t{nodes}\t{ms}\t-\t-\t-\t-"
                )
                .unwrap();
            }
        }
        out.flush().unwrap();
    }
}
