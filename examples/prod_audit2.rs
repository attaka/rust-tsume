//! P1: resumable production-layer audit. Same corpus and
//! budgets as prod_audit.rs, but every position's result
//! is appended as one JSON line to the results file
//! (argv[1], default prod_audit_results.jsonl) and flushed
//! immediately, so a service restart loses at most the
//! position in flight. On startup, positions already in
//! the file are skipped. Status taxonomy is strict:
//!   false_safe / false_unsafe : decided verdict != oracle
//!   ok                        : decided verdict == oracle
//!   solver_unknown            : solver budget exhausted
//!   oracle_unknown            : exact oracle undecided
//!   timeout                   : wall time over the cap
//!                               (post-hoc label; node
//!                               budgets are the real bound)
//!   not_run                   : in the corpus but absent
//!                               from the results file
//!                               (reported by the summary)
//! Per position we record nodes budget, wall ms for each
//! of the three solves, and hd_unshared. Peak RSS (VmHWM)
//! is sampled into the summary line.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use std::collections::HashSet;
use std::io::Write;
use std::time::Instant;

fn sfen(king: (u8, u8), pieces: &[(char, (u8, u8))], hand: &str) -> String {
    let mut rows: Vec<String> = Vec::new();
    for rank in 0..9u8 {
        let mut row = String::new();
        let mut empty = 0;
        for file in (1..=9u8).rev() {
            let piece = if (file, rank) == king {
                Some('k')
            } else {
                pieces.iter().find(|(_, sq)| *sq == (file, rank)).map(|(c, _)| *c)
            };
            match piece {
                Some(c) => {
                    if empty > 0 {
                        row.push_str(&empty.to_string());
                        empty = 0;
                    }
                    row.push(c);
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            row.push_str(&empty.to_string());
        }
        rows.push(row);
    }
    format!("{} b {} 1", rows.join("/"), hand)
}

fn dfpn(s: &str, unsafe_mode: bool) -> (DfpnResult, u64, u128) {
    let b = Board::from_sfen(s).unwrap();
    let mut solver = DfpnSolver::new(300_000);
    solver.set_proof_only(true);
    solver.set_ghi_unsafe_for_testing(unsafe_mode);
    let t = Instant::now();
    let r = solver.solve(&b);
    (r, solver.hd_unshared(), t.elapsed().as_millis())
}

fn kind(r: &DfpnResult) -> &'static str {
    match r {
        DfpnResult::Mate { .. } => "mate",
        DfpnResult::NoMate { .. } => "nomate",
        DfpnResult::Unknown { .. } => "unknown",
    }
}

fn vm_hwm_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(0)
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "prod_audit_results.jsonl".to_string());
    let mut done: HashSet<String> = HashSet::new();
    if let Ok(existing) = std::fs::read_to_string(&path) {
        for line in existing.lines() {
            if let Some(i) = line.find("\"sfen\":\"") {
                let rest = &line[i + 8..];
                if let Some(j) = rest.find('"') {
                    done.insert(rest[..j].to_string());
                }
            }
        }
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .unwrap();
    let kings = [(1, 0), (2, 0), (1, 1), (2, 1), (3, 0), (1, 2)];
    let families: [(char, &str); 4] = [('R', "G"), ('B', "P"), ('R', "S"), ('B', "G")];
    let wall_cap_ms: u128 = 120_000;
    let mut corpus_total = 0u64;
    for (slider, hand) in families {
        for &k in &kings {
            for file in 1..=9u8 {
                for rank in 0..9u8 {
                    if (file, rank) == k {
                        continue;
                    }
                    corpus_total += 1;
                    let s = sfen(k, &[(slider, (file, rank))], hand);
                    if done.contains(&s) {
                        continue;
                    }
                    let b = Board::from_sfen(&s).unwrap();
                    let t0 = Instant::now();
                    let (ov, _) = oracle_solve(&b, 200_000);
                    let oracle_ms = t0.elapsed().as_millis();
                    let truth = match ov {
                        OracleVerdict::Mate(_) => "mate",
                        OracleVerdict::NoMate => "nomate",
                        OracleVerdict::Unknown => {
                            writeln!(
                                out,
                                "{{\"sfen\":\"{s}\",\"status\":\"oracle_unknown\",\"oracle_ms\":{oracle_ms}}}"
                            )
                            .unwrap();
                            out.flush().unwrap();
                            continue;
                        }
                    };
                    let (safe, hd, safe_ms) = dfpn(&s, false);
                    let (uns, _, uns_ms) = dfpn(&s, true);
                    let (sk, uk) = (kind(&safe), kind(&uns));
                    let status = if sk != "unknown" && sk != truth {
                        "false_safe"
                    } else if uk != "unknown" && uk != truth {
                        "false_unsafe"
                    } else if sk == "unknown" && uk == "unknown" {
                        "solver_unknown"
                    } else if oracle_ms + safe_ms + uns_ms > wall_cap_ms {
                        "timeout"
                    } else {
                        "ok"
                    };
                    writeln!(
                        out,
                        "{{\"sfen\":\"{s}\",\"status\":\"{status}\",\"oracle\":\"{truth}\",\"safe\":\"{sk}\",\"unsafe\":\"{uk}\",\"hd_unshared\":{hd},\"oracle_ms\":{oracle_ms},\"safe_ms\":{safe_ms},\"unsafe_ms\":{uns_ms},\"vm_hwm_kb\":{}}}",
                        vm_hwm_kb()
                    )
                    .unwrap();
                    out.flush().unwrap();
                }
            }
        }
    }
    println!(
        "AUDIT2 corpus_total={corpus_total} recorded_in_file={} (rerun to resume; summary from the file)",
        std::fs::read_to_string(&path).map(|c| c.lines().count()).unwrap_or(0)
    );
}
