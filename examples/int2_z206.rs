//! INT-2 (integration research): z206 complete-solve continuation.
//! Independent verification routes that do NOT go through Phase S
//! (except stage `full`, which is the Phase S reproduction itself).
//! One process = one stage = cold start.
//! Stages (INT2_STAGE):
//!   full        SolveMode::Full (Phase S ProofDagGuided) reproduction
//!               of the 49-ply ExactMinimal record. Prints pv_minimal.
//!   dag49       build_proof_dag_for_with_control(max_plies=49)
//!               (exhaustive AND/OR DAG builder, independent of
//!               BoundedDfpn) + verify_proof_dag_covering.
//!   proof49     build_proof_for_with_control(max_plies=49) (tree
//!               builder) + check_proof_for_controlled +
//!               proof_plies_controlled.
//!   solver47    Legacy Solver, strict counting
//!               (set_exclude_mudaai(false)), depth 47.
//!               NoMateWithinDepth = no strict mate within 47 plies.
//!   solver49    Legacy Solver, strict counting, depth 49.
//!   nominal43   Legacy Solver, nominal (modulo) counting, depth 43.
//!   nominal41   Legacy Solver, nominal counting, depth 41.
//!               NoMateWithinDepth = no modulo mate within 41 plies.
//! Output: one INT2 line, tab-separated key=value, incl. VmHWM.

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::mudaai::{filter_pv, verify_line_modulo};
use rust_tsume::piece::Color;
use rust_tsume::proof::{
    build_proof_dag_for_with_control, build_proof_for_with_control, check_proof_dag_for,
    check_proof_for_controlled, proof_plies_controlled, verify_proof_dag_covering, ProofDag,
    ProofDagNode, ProofId,
};
use rust_tsume::solver::{verify_pv, verify_pv_excl, SolveResult, Solver};
use std::time::{Duration, Instant};

const SFEN: &str =
    "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1";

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

fn deadline_ms() -> u64 {
    std::env::var("INT2_DEADLINE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600_000)
}

fn main() {
    let stage = std::env::var("INT2_STAGE").unwrap_or_else(|_| "full".into());
    let dl = deadline_ms();
    let board = Board::from_sfen(SFEN).unwrap();
    let t0 = Instant::now();
    match stage.as_str() {
        "full" => {
            let mut solver = DfpnSolver::new(100_000_000);
            solver.set_solve_mode(SolveMode::Full);
            solver.set_cancellation(None, Some(Instant::now() + Duration::from_millis(dl)));
            let result = solver.solve(&board);
            let total_ms = t0.elapsed().as_millis();
            let t = solver.last_timings().clone();
            let (verdict, pv, pv_minimal, visits, nodes) = match &result {
                DfpnResult::Mate {
                    pv,
                    pv_minimal,
                    visits,
                    nodes,
                } => ("mate", pv.clone(), *pv_minimal, *visits, *nodes),
                DfpnResult::NoMate { visits, nodes } => {
                    ("nomate", Vec::new(), false, *visits, *nodes)
                }
                DfpnResult::Unknown { visits, nodes } => {
                    ("unknown", Vec::new(), false, *visits, *nodes)
                }
            };
            let ss = solver.last_shortest_stats().cloned().unwrap_or_default();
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
                "INT2\tstage=full\tverdict={verdict}\tpv_minimal={pv_minimal}\ttotal_ms={total_ms}\tpvlen={}\tpv_strict_ok={}\tpv_modulo_ok={}\tfiltered_len={filtered_len}\tremoved_pairs={removed}\tproven_bound={}\tvisits={visits}\tnodes={nodes}\test_nodes={}\tproof_ms={}\trefine_ms={:.1}\troot_dag_nodes={}\tcov_ub={cov_ub}\tcov_pvlen={cov_pvlen}\tss_iters={}\tss_bounded_visits={}\tss_bounded_nodes={}\tss_proof_hits={}\tss_disproof_hits={}\tss_ghi_aborts={}\tss_ghi_repairs={}\tss_proof_entries={}\tss_disproof_entries={}\tpeak_rss_kb={}\tpv={}",
                pv.len(),
                !pv.is_empty() && verify_pv(&board, &pv),
                !pv.is_empty() && verify_line_modulo(&board, &pv),
                solver.last_proven_upper_bound().map(|b| b as i64).unwrap_or(-1),
                solver.est_nodes(),
                solver.last_proof_ms(),
                t.refine_andor_us as f64 / 1000.0,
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
        "dag49" => {
            let mut ctl = Control::new(
                None,
                Some(Instant::now() + Duration::from_millis(dl)),
                Some(2_000_000_000),
            );
            let out = build_proof_dag_for_with_control(&board, Color::Black, 49, &mut ctl);
            let total_ms = t0.elapsed().as_millis();
            let (dag_nodes, cov_ub, cov_pvlen) = match &out.dag {
                Some(dag) => {
                    let mut vctl = Control::new(None, None, None);
                    match verify_proof_dag_covering(&board, dag, Color::Black, &mut vctl) {
                        Ok(Some(v)) => (dag.len() as i64, v.upper_bound as i64, v.pv.len() as i64),
                        _ => (dag.len() as i64, -1, -1),
                    }
                }
                None => (0, -1, -1),
            };
            println!(
                "INT2\tstage=dag49\thas_dag={}\tdag_nodes={dag_nodes}\tcov_ub={cov_ub}\tcov_pvlen={cov_pvlen}\tnodes_used={}\tbuild_calls={}\tmemo_hits={}\tstop_reason={:?}\ttotal_ms={total_ms}\tpeak_rss_kb={}",
                out.dag.is_some(),
                out.nodes_used,
                out.stats.build_calls,
                out.stats.memo_hits,
                out.stop_reason,
                peak_rss_kb(),
            );
        }
        "proof49" => {
            let mut ctl = Control::new(
                None,
                Some(Instant::now() + Duration::from_millis(dl)),
                Some(2_000_000_000),
            );
            let out = build_proof_for_with_control(&board, Color::Black, 49, &mut ctl);
            let total_ms = t0.elapsed().as_millis();
            let (checked, plies) = match &out.proof {
                Some(p) => {
                    let mut cctl = Control::new(None, None, None);
                    let ok = check_proof_for_controlled(&board, p, Color::Black, &mut cctl)
                        .unwrap_or(false);
                    let mut pctl = Control::new(None, None, None);
                    let pl = proof_plies_controlled(p, &mut pctl)
                        .map(|n| n as i64)
                        .unwrap_or(-1);
                    (ok, pl)
                }
                None => (false, -1),
            };
            println!(
                "INT2\tstage=proof49\thas_proof={}\tchecked={checked}\tproof_plies={plies}\tnodes_used={}\tbuild_calls={}\tmemo_hits={}\tstop_reason={:?}\ttotal_ms={total_ms}\tpeak_rss_kb={}",
                out.proof.is_some(),
                out.nodes_used,
                out.stats.build_calls,
                out.stats.memo_hits,
                out.stop_reason,
                peak_rss_kb(),
            );
        }
        "solver47" | "solver49" | "nominal43" | "nominal41" => {
            let (strict, depth) = match stage.as_str() {
                "solver47" => (true, 47),
                "solver49" => (true, 49),
                "nominal43" => (false, 43),
                _ => (false, 41),
            };
            let node_limit: u64 = std::env::var("INT2_NODE_LIMIT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(2_000_000_000);
            let mut solver = Solver::new(node_limit);
            if strict {
                solver.set_exclude_mudaai(false);
            }
            solver.set_cancellation(None, Some(Instant::now() + Duration::from_millis(dl)));
            let result = solver.solve(&board, depth);
            let total_ms = t0.elapsed().as_millis();
            match result {
                SolveResult::Mate { plies, pv, nodes } => {
                    let strict_ok = verify_pv(&board, &pv);
                    let excl_ok = verify_pv_excl(&board, &pv);
                    let modulo_ok = verify_line_modulo(&board, &pv);
                    let (f, r) = filter_pv(&board, &pv);
                    println!(
                        "INT2\tstage={stage}\tverdict=mate\tplies={plies}\tpvlen={}\tnodes={nodes}\ttotal_ms={total_ms}\tpv_strict_ok={strict_ok}\tpv_excl_ok={excl_ok}\tpv_modulo_ok={modulo_ok}\tfiltered_len={}\tremoved_pairs={r}\tpeak_rss_kb={}\tpv={}",
                        pv.len(),
                        f.len(),
                        peak_rss_kb(),
                        usi(&pv),
                    );
                }
                SolveResult::NoMateWithinDepth { nodes } => {
                    println!(
                        "INT2\tstage={stage}\tverdict=nomate_within\tnodes={nodes}\ttotal_ms={total_ms}\tpeak_rss_kb={}",
                        peak_rss_kb(),
                    );
                }
                SolveResult::Unknown { nodes } => {
                    println!(
                        "INT2\tstage={stage}\tverdict=unknown\tnodes={nodes}\ttotal_ms={total_ms}\tpeak_rss_kb={}",
                        peak_rss_kb(),
                    );
                }
            }
        }
        "fullsave" => {
            // Phase S run whose purpose is certificate persistence:
            // on ExactMinimal, dump the retained minimal ProofDag to
            // a text file (format Z206DAG1) for search-free re-verification.
            let mut solver = DfpnSolver::new(100_000_000);
            solver.set_solve_mode(SolveMode::Full);
            solver.set_cancellation(None, Some(Instant::now() + Duration::from_millis(dl)));
            let result = solver.solve(&board);
            let total_ms = t0.elapsed().as_millis();
            let (verdict, pv_minimal, visits, nodes) = match &result {
                DfpnResult::Mate {
                    pv_minimal,
                    visits,
                    nodes,
                    ..
                } => ("mate", *pv_minimal, *visits, *nodes),
                DfpnResult::NoMate { visits, nodes } => ("nomate", false, *visits, *nodes),
                DfpnResult::Unknown { visits, nodes } => ("unknown", false, *visits, *nodes),
            };
            let path = std::env::var("INT2_DAG_PATH")
                .unwrap_or_else(|_| "z206_proof_dag_49.txt".into());
            let (dag_nodes, cov_ub, write) = match solver.last_proof_dag() {
                Some(dag) => {
                    let mut ctl = Control::new(None, None, None);
                    let ub = match verify_proof_dag_covering(&board, dag, Color::Black, &mut ctl) {
                        Ok(Some(v)) => v.upper_bound as i64,
                        _ => -1,
                    };
                    let mut s = format!("Z206DAG1 root={} nodes={}\n", dag.root.0, dag.len());
                    for (i, n) in dag.nodes.iter().enumerate() {
                        match n {
                            ProofDagNode::Mated => s.push_str(&format!("{i} M\n")),
                            ProofDagNode::Attack { mv, child } => {
                                s.push_str(&format!("{i} A {} {}\n", mv.to_usi(), child.0))
                            }
                            ProofDagNode::Defend { replies } => {
                                let mut line = format!("{i} D {}", replies.len());
                                for (mv, child) in replies {
                                    line.push_str(&format!(" {} {}", mv.to_usi(), child.0));
                                }
                                line.push('\n');
                                s.push_str(&line);
                            }
                        }
                    }
                    let w = std::fs::write(&path, &s)
                        .map(|_| format!("ok bytes={}", s.len()))
                        .unwrap_or_else(|e| format!("err:{e}"));
                    (dag.len() as i64, ub, w)
                }
                None => (0, -1, "nodag".to_string()),
            };
            println!(
                "INT2\tstage=fullsave\tverdict={verdict}\tpv_minimal={pv_minimal}\tproven_bound={}\tvisits={visits}\tnodes={nodes}\tdag_nodes={dag_nodes}\tcov_ub={cov_ub}\twrite={write}\tpath={path}\ttotal_ms={total_ms}\tpeak_rss_kb={}",
                solver.last_proven_upper_bound().map(|b| b as i64).unwrap_or(-1),
                peak_rss_kb(),
            );
        }
        "verifydag" => {
            // Search-free independent verification of a persisted
            // ProofDag (Z206DAG1 text format): rebuild the DAG and
            // run the independent checkers only.
            let path = std::env::var("INT2_DAG_PATH")
                .unwrap_or_else(|_| "z206_proof_dag_49.txt".into());
            let text = std::fs::read_to_string(&path).expect("dag file readable");
            let mut lines = text.lines();
            let header = lines.next().expect("header");
            let root: u32 = header
                .split_whitespace()
                .find_map(|kv| kv.strip_prefix("root="))
                .and_then(|v| v.parse().ok())
                .expect("root id");
            let mut nodes: Vec<ProofDagNode> = Vec::new();
            for line in lines {
                let mut it = line.split_whitespace();
                let _id: u32 = it.next().and_then(|v| v.parse().ok()).expect("node id");
                match it.next().expect("node kind") {
                    "M" => nodes.push(ProofDagNode::Mated),
                    "A" => {
                        let mv = rust_tsume::board::Move::from_usi(it.next().unwrap()).unwrap();
                        let child: u32 = it.next().unwrap().parse().unwrap();
                        nodes.push(ProofDagNode::Attack {
                            mv,
                            child: ProofId(child),
                        });
                    }
                    "D" => {
                        let count: usize = it.next().unwrap().parse().unwrap();
                        let mut replies = Vec::with_capacity(count);
                        for _ in 0..count {
                            let mv =
                                rust_tsume::board::Move::from_usi(it.next().unwrap()).unwrap();
                            let child: u32 = it.next().unwrap().parse().unwrap();
                            replies.push((mv, ProofId(child)));
                        }
                        nodes.push(ProofDagNode::Defend { replies });
                    }
                    other => panic!("bad node kind {other}"),
                }
            }
            let dag = ProofDag {
                nodes,
                root: ProofId(root),
            };
            let dag_nodes = dag.len();
            let check_ok = check_proof_dag_for(&board, &dag, Color::Black);
            let mut ctl = Control::new(None, None, None);
            let (cov_ub, cov_pvlen) =
                match verify_proof_dag_covering(&board, &dag, Color::Black, &mut ctl) {
                    Ok(Some(v)) => (v.upper_bound as i64, v.pv.len() as i64),
                    _ => (-1, -1),
                };
            let total_ms = t0.elapsed().as_millis();
            println!(
                "INT2\tstage=verifydag\tdag_nodes={dag_nodes}\tcheck_ok={check_ok}\tcov_ub={cov_ub}\tcov_pvlen={cov_pvlen}\ttotal_ms={total_ms}\tpeak_rss_kb={}",
                peak_rss_kb(),
            );
        }
        other => panic!("unknown stage {other}"),
    }
}
