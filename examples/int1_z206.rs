//! INT-1 (integration research): stage-separated z206 reproduction
//! on latest main (Phase S). One process = one stage = cold start.
//! Stages (INT1_STAGE):
//!   discover  ProofOnly mate discovery.
//!   dag       ProofDagOnly + covering verification (upper bound
//!             and longest line from the verified DAG).
//!   full      SolveMode::Full (Phase S ProofDagGuided shortest).
//!   verify41 / verify43 / verify47 / verify49
//!             SharedBounds::record_verified_disproof at that
//!             bound (isolated BoundedDfpn, rep_deps must be
//!             empty). true = "no mate within k plies" proven.
//!   nominal   Composed 43-ply line (from tests/mudaai_tests.rs):
//!             strict verification, modulo verification, filter_pv,
//!             and sakui verification with an explicit budget.
//! Output: one INT1 line, tab-separated key=value, incl. VmHWM.

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::mudaai::{filter_pv, verify_line_modulo};
use rust_tsume::piece::Color;
use rust_tsume::proof::verify_proof_dag_covering;
use rust_tsume::sakui::verify_sakui_with_budget;
use rust_tsume::shortest::{MateLen, SharedBounds};
use rust_tsume::solver::verify_pv;
use std::time::{Duration, Instant};

const SFEN: &str =
    "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1";
/// Strict 49-ply line (KHO raw PV in tests/mudaai_tests.rs).
const STRICT49: &str = "7g8g 7f8h+ 9i8h 6e7g+ 8h7g 5d6f 5b4c+ 3a4c 5a4b 3c4b 9h9b+ 9a9b N*5d 4b5b N*4d 5b5c G*5b 5c5d 5f6e 5d6e 6g6f 6e5d 6f6e 5d6e 6i6h 5h6h 5g6f 6e5d P*5e 4c5e 6f5e 5d4c 5e5d 4c5d N*6f 5d4c N*5e 4c3c 4d3b+ 2a3b 5e4c+ 3b4c 6f5d P*6f 7g6f P*5e 6f5e P*4d 5e4d";

fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("VmHWM:")
                    .map(|r| r.trim().trim_end_matches(" kB").trim().parse().unwrap_or(0))
            })
        })
        .unwrap_or(0)
}

fn usi(pv: &[rust_tsume::board::Move]) -> String {
    pv.iter().map(|m| m.to_usi()).collect::<Vec<_>>().join(" ")
}

fn main() {
    let stage = std::env::var("INT1_STAGE").unwrap_or_else(|_| "discover".into());
    let deadline_ms: u64 = std::env::var("INT1_DEADLINE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600_000);
    let board = Board::from_sfen(SFEN).unwrap();
    let t0 = Instant::now();
    match stage.as_str() {
        "discover" | "dag" | "full" => {
            let mode = match stage.as_str() {
                "discover" => SolveMode::ProofOnly,
                "dag" => SolveMode::ProofDagOnly,
                _ => SolveMode::Full,
            };
            let mut solver = DfpnSolver::new(100_000_000);
            solver.set_solve_mode(mode);
            solver.set_cancellation(
                None,
                Some(Instant::now() + Duration::from_millis(deadline_ms)),
            );
            let result = solver.solve(&board);
            let total_ms = t0.elapsed().as_millis();
            let t = solver.last_timings().clone();
            let (verdict, pv) = match &result {
                DfpnResult::Mate { pv, .. } => ("mate", pv.clone()),
                DfpnResult::NoMate { .. } => ("nomate", Vec::new()),
                DfpnResult::Unknown { .. } => ("unknown", Vec::new()),
            };
            let (visits, nodes) = match &result {
                DfpnResult::Mate { visits, nodes, .. }
                | DfpnResult::NoMate { visits, nodes }
                | DfpnResult::Unknown { visits, nodes } => (*visits, *nodes),
            };
            let ss = solver.last_shortest_stats().cloned().unwrap_or_default();
            // Covering verification of the retained root DAG:
            // upper bound = longest defence line in the proof.
            let (cov_ub, cov_pvlen) = match solver.last_proof_dag() {
                Some(dag) => {
                    let mut ctl = Control::new(None, None, None);
                    match verify_proof_dag_covering(&board, dag, Color::Black, &mut ctl) {
                        Ok(Some(v)) => (v.upper_bound as i64, v.pv.len() as i64),
                        _ => (-1, -1),
                    }
                }
                None => (-1, -1),
            };
            let (filtered_len, removed) = if pv.is_empty() {
                (-1, 0)
            } else {
                let (f, r) = filter_pv(&board, &pv);
                (f.len() as i64, r)
            };
            println!(
                "INT1\tstage={stage}\tverdict={verdict}\ttotal_ms={total_ms}\tpvlen={}\tpv_strict_ok={}\tpv_modulo_ok={}\tfiltered_len={filtered_len}\tremoved_pairs={removed}\tproven_bound={}\tvisits={visits}\tnodes={nodes}\test_nodes={}\tproof_ms={}\trefine_ms={:.1}\tmudaai_ms={:.1}\troot_dag_nodes={}\tcov_ub={cov_ub}\tcov_pvlen={cov_pvlen}\tss_iters={}\tss_bounded_visits={}\tss_bounded_nodes={}\tss_proof_hits={}\tss_disproof_hits={}\tss_ghi_aborts={}\tss_ghi_repairs={}\tss_proof_entries={}\tss_disproof_entries={}\tpeak_rss_kb={}\tpv={}",
                pv.len(),
                !pv.is_empty() && verify_pv(&board, &pv),
                !pv.is_empty() && verify_line_modulo(&board, &pv),
                solver.last_proven_upper_bound().map(|b| b as i64).unwrap_or(-1),
                solver.est_nodes(),
                solver.last_proof_ms(),
                t.refine_andor_us as f64 / 1000.0,
                t.mudaai_filter_us as f64 / 1000.0,
                solver.last_proof_dag().map(|d| d.len()).unwrap_or(0),
                ss.iterations,
                ss.bounded_visits,
                ss.bounded_nodes,
                ss.proof_reuse_hits,
                ss.disproof_reuse_hits,
                ss.ghi_aborts,
                ss.ghi_repairs,
                ss.proof_entries,
                ss.disproof_entries,
                peak_rss_kb(),
                usi(&pv),
            );
        }
        "verify41" | "verify43" | "verify47" | "verify49" => {
            let k: usize = stage.trim_start_matches("verify").parse().unwrap();
            let mut bounds = SharedBounds::new(Color::Black, true);
            let mut ctl = Control::new(
                None,
                Some(Instant::now() + Duration::from_millis(deadline_ms)),
                None,
            );
            let r = bounds.record_verified_disproof(
                &board,
                MateLen::from_plies(k),
                &mut ctl,
            );
            let total_ms = t0.elapsed().as_millis();
            let (disproven, _) = bounds.final_range(&board, Color::Black);
            println!(
                "INT1\tstage={stage}\tresult={:?}\ttotal_ms={total_ms}\tdisproven_len={:?}\tctl_nodes={}\tpeak_rss_kb={}",
                r.map_err(|e| format!("{e:?}")),
                disproven.plies().map(|p| p as i64).unwrap_or(-1),
                ctl.nodes_used(),
                peak_rss_kb(),
            );
        }
        "nominal" => {
            let pv: Vec<_> = STRICT49
                .split_whitespace()
                .map(|u| rust_tsume::board::Move::from_usi(u).unwrap())
                .collect();
            let strict_ok = verify_pv(&board, &pv);
            let modulo_ok = verify_line_modulo(&board, &pv);
            let (filtered, removed) = filter_pv(&board, &pv);
            let budget: u64 = std::env::var("INT1_SAKUI_BUDGET")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(2_000_000);
            let rep = verify_sakui_with_budget(&board, &filtered, budget);
            let total_ms = t0.elapsed().as_millis();
            println!(
                "INT1\tstage=nominal\ttotal_ms={total_ms}\tstrict49_len={}\tstrict_ok={strict_ok}\tmodulo_ok={modulo_ok}\tfiltered_len={}\tremoved_pairs={removed}\tsakui_line_valid={}\tsakui_holds={}\tsakui_defences={}\tsakui_attackers={}\tfiltered={}",
                pv.len(),
                filtered.len(),
                rep.line_valid,
                rep.holds,
                rep.defences.len(),
                rep.attackers.len(),
                usi(&filtered),
            );
        }
        "lines" => {
            // Cheap independent verification (line replay only):
            // strict legality/mate of the 49-ply line, modulo
            // verification, filtering, and SFEN snapshots at the
            // structurally important prefixes.
            let pv: Vec<_> = STRICT49
                .split_whitespace()
                .map(|u| rust_tsume::board::Move::from_usi(u).unwrap())
                .collect();
            let strict_ok = verify_pv(&board, &pv);
            let modulo_ok = verify_line_modulo(&board, &pv);
            let (filtered, removed) = filter_pv(&board, &pv);
            let mut cur = board.clone();
            let mut sfens = Vec::new();
            for (i, mv) in pv.iter().enumerate() {
                cur = cur.apply(*mv);
                if [0usize, 27, 42, 43].contains(&(i + 1)) {
                    sfens.push(format!("after{}={}", i + 1, cur.to_sfen()));
                }
            }
            println!(
                "INT1\tstage=lines\tstrict49_ok={strict_ok}\tmodulo_ok={modulo_ok}\tfiltered_len={}\tremoved_pairs={removed}\tfiltered_modulo_ok={}\troot={}\t{}\tpeak_rss_kb={}",
                filtered.len(),
                verify_line_modulo(&board, &filtered),
                board.to_sfen(),
                sfens.join("\t"),
                peak_rss_kb(),
            );
        }
        other => panic!("unknown stage {other}"),
    }
}
