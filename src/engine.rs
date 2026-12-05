//! Phase SH-3: Unified search backend interface allowing `rt-native`,
//! `sh-native` (feature `sh-native`), `sh-rust`, and `hybrid` engines to be
//! benchmarked and independently verified through one common contract without
//! altering `rust-tsume`'s default solver.

use crate::board::{Board, Move};
use crate::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use crate::proof::ProofDag;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    /// Existing `rust-tsume` verified TT df-pn+ engine (ProofOnly or Full).
    RtNative,
    /// Vendored `shtsume` v1.2.7e C engine via FFI (requires feature `sh-native`).
    ShNative,
    /// Faithful safe-Rust port of `shtsume`'s search architecture (`src/sh_rust.rs`).
    ShRust,
    /// Hybrid: `sh-native` / `sh-rust` candidate search gated by `rust-tsume` verification.
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineVerdict {
    Mate,
    NoMate,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub kind: EngineKind,
    pub tt_mb: usize,
    pub visit_budget: u64,
    pub timeout_ms: Option<u64>,
    pub search_level: u8,
    pub proof_only: bool,
    pub verify_independently: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            kind: EngineKind::RtNative,
            tt_mb: 64,
            visit_budget: 100_000_000,
            timeout_ms: Some(15_000),
            search_level: 0,
            proof_only: false,
            verify_independently: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EngineResult {
    pub verdict: EngineVerdict,
    pub raw_verdict: EngineVerdict,
    pub pv: Vec<Move>,
    pub nodes: u64,
    pub tt_entries: u64,
    pub search_us: u64,
    pub elapsed_us: u64,
    pub verified: bool,
    /// Independently strictly verified `ProofDag` (Phase SH-4).
    /// Always `Some` for `EngineVerdict::Mate` when `verify_independently == true`
    /// on `ShRust`, `ShNative`, `Hybrid`, and non-`proof_only` `RtNative`.
    pub proof_dag: Option<Arc<ProofDag>>,
    /// Proven forced-mate plies upper bound from `verify_proof_dag_covering`.
    pub proven_bound: Option<usize>,
}

pub fn solve_with_engine(board: &Board, cfg: &EngineConfig) -> EngineResult {
    match cfg.kind {
        EngineKind::RtNative => solve_rt_native(board, cfg),
        EngineKind::ShNative => {
            #[cfg(feature = "sh-native")]
            {
                crate::sh_native::solve_sh_native(board, cfg)
            }
            #[cfg(not(feature = "sh-native"))]
            {
                EngineResult {
                    verdict: EngineVerdict::Unknown,
                    raw_verdict: EngineVerdict::Unknown,
                    pv: Vec::new(),
                    nodes: 0,
                    tt_entries: 0,
                    search_us: 0,
                    elapsed_us: 0,
                    verified: false,
                    proof_dag: None,
                    proven_bound: None,
                }
            }
        }
        EngineKind::ShRust => crate::sh_rust::solve_sh_rust(board, cfg),
        EngineKind::Hybrid => {
            // Hybrid: fast SH candidate search with strict independent ProofDag certification,
            // falling back to RtNative if uncertified or Unknown.
            #[cfg(feature = "sh-native")]
            let cand = {
                let mut sh_cfg = cfg.clone();
                sh_cfg.kind = EngineKind::ShNative;
                sh_cfg.verify_independently = true;
                crate::sh_native::solve_sh_native(board, &sh_cfg)
            };
            #[cfg(not(feature = "sh-native"))]
            let cand = {
                let mut sh_cfg = cfg.clone();
                sh_cfg.kind = EngineKind::ShRust;
                sh_cfg.verify_independently = true;
                crate::sh_rust::solve_sh_rust(board, &sh_cfg)
            };
            if cand.verdict == EngineVerdict::Mate && cand.verified && cand.proof_dag.is_some() {
                cand
            } else {
                solve_rt_native(board, cfg)
            }
        }
    }
}

fn solve_rt_native(board: &Board, cfg: &EngineConfig) -> EngineResult {
    let mut solver = DfpnSolver::new(cfg.visit_budget);
    solver.set_use_tt_engine(true);
    solver.set_tt_mb(cfg.tt_mb.max(1));
    solver.set_solve_mode(if cfg.proof_only {
        SolveMode::ProofOnly
    } else {
        SolveMode::Full
    });
    let deadline = cfg
        .timeout_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));
    solver.set_cancellation(None, deadline);

    let t0 = Instant::now();
    let res = solver.solve(board);
    let elapsed_us = t0.elapsed().as_micros() as u64;

    match res {
        DfpnResult::Mate {
            pv, visits, nodes, ..
        } => EngineResult {
            verdict: EngineVerdict::Mate,
            raw_verdict: EngineVerdict::Mate,
            pv,
            nodes: visits,
            tt_entries: nodes as u64,
            search_us: solver.last_timings().proof_search_us,
            elapsed_us,
            verified: true,
            proof_dag: solver.last_proof_dag().cloned(),
            proven_bound: solver.last_proven_upper_bound(),
        },
        DfpnResult::NoMate { visits, nodes } => EngineResult {
            verdict: EngineVerdict::NoMate,
            raw_verdict: EngineVerdict::NoMate,
            pv: Vec::new(),
            nodes: visits,
            tt_entries: nodes as u64,
            search_us: solver.last_timings().proof_search_us,
            elapsed_us,
            verified: true,
            proof_dag: None,
            proven_bound: None,
        },
        DfpnResult::Unknown { visits, nodes } => EngineResult {
            verdict: EngineVerdict::Unknown,
            raw_verdict: EngineVerdict::Unknown,
            pv: Vec::new(),
            nodes: visits,
            tt_entries: nodes as u64,
            search_us: solver.last_timings().proof_search_us,
            elapsed_us,
            verified: false,
            proof_dag: None,
            proven_bound: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Control;
    use crate::proof::check_proof_dag_for_controlled;

    const MATE1: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
    const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    const Z147: &str = "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1";

    #[test]
    fn sh_rust_solves_and_certifies_proof_dag_on_mate1_z076_z147() {
        for sfen in [MATE1, Z076, Z147] {
            let board = Board::from_sfen(sfen).unwrap();
            let cfg = EngineConfig {
                kind: EngineKind::ShRust,
                tt_mb: 32,
                visit_budget: 2_000_000,
                timeout_ms: Some(10_000),
                verify_independently: true,
                ..EngineConfig::default()
            };
            let res = solve_with_engine(&board, &cfg);
            assert_eq!(res.verdict, EngineVerdict::Mate, "failed on {sfen}");
            assert!(res.verified, "must be independently verified");
            assert!(!res.pv.is_empty());
            let dag = res
                .proof_dag
                .as_ref()
                .expect("ProofDag must be present for verified Mate");
            assert!(res.proven_bound.is_some());
            assert_eq!(
                check_proof_dag_for_controlled(&board, dag, board.turn, &mut Control::unlimited()),
                Ok(true),
                "ProofDag must pass independent strict check on {sfen}"
            );
        }
    }

    #[cfg(feature = "sh-native")]
    #[test]
    fn sh_native_solves_and_certifies_proof_dag_and_downgrades_uncertified_nomate() {
        let cfg = EngineConfig {
            kind: EngineKind::ShNative,
            tt_mb: 32,
            timeout_ms: Some(10_000),
            verify_independently: true,
            ..EngineConfig::default()
        };
        for sfen in [MATE1, Z076, Z147] {
            let board = Board::from_sfen(sfen).unwrap();
            let res = solve_with_engine(&board, &cfg);
            assert_eq!(res.verdict, EngineVerdict::Mate, "failed on {sfen}");
            assert!(res.verified, "must be independently verified");
            assert!(!res.pv.is_empty());
            let dag = res
                .proof_dag
                .as_ref()
                .expect("ProofDag must be present for verified sh-native Mate");
            assert!(res.proven_bound.is_some());
            assert_eq!(
                check_proof_dag_for_controlled(&board, dag, board.turn, &mut Control::unlimited()),
                Ok(true),
                "sh-native ProofDag must pass independent strict check on {sfen}"
            );
        }

        // NoMate from sh-native must be downgraded to Unknown under verify_independently=true
        let nomate = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b P 1").unwrap();
        let res2 = solve_with_engine(&nomate, &cfg);
        assert_eq!(res2.raw_verdict, EngineVerdict::NoMate);
        assert_eq!(res2.verdict, EngineVerdict::Unknown);
        assert!(!res2.verified);
        assert!(res2.proof_dag.is_none());
    }

    #[test]
    fn strict_hand_envelope_rejects_tampered_z147_dag() {
        let board = Board::from_sfen(Z147).unwrap();
        let cfg = EngineConfig {
            kind: EngineKind::ShRust,
            tt_mb: 32,
            visit_budget: 2_000_000,
            timeout_ms: Some(10_000),
            verify_independently: true,
            ..EngineConfig::default()
        };
        let res = solve_with_engine(&board, &cfg);
        assert_eq!(res.verdict, EngineVerdict::Mate);
        let orig = res.proof_dag.expect("Z147 ProofDag");
        assert_eq!(
            check_proof_dag_for_controlled(&board, &orig, board.turn, &mut Control::unlimited()),
            Ok(true)
        );
        // Tamper with a Defend node by dropping one legal evasion reply.
        let mut tampered = (*orig).clone();
        let mut mutated = false;
        for node in &mut tampered.nodes {
            if let crate::proof::ProofDagNode::Defend { replies } = node {
                if replies.len() > 1 {
                    replies.pop();
                    mutated = true;
                    break;
                }
            }
        }
        assert!(mutated, "must find a Defend node with >1 replies");
        assert_eq!(
            check_proof_dag_for_controlled(
                &board,
                &tampered,
                board.turn,
                &mut Control::unlimited()
            ),
            Ok(false),
            "tampered ProofDag with missing evasion must be rejected"
        );
    }

    #[test]
    fn muso_030_reproduces_true_29p_minimal_bound() {
        let board =
            Board::from_sfen("3+P5/5s1k1/5p3/7b1/3L1B3/3L5/3L5/3R5/9 b G2Pr3g3s4nl14p 1").unwrap();
        let sr = solve_with_engine(
            &board,
            &EngineConfig {
                kind: EngineKind::ShRust,
                tt_mb: 32,
                visit_budget: 2_000_000,
                timeout_ms: Some(5_000),
                verify_independently: true,
                ..EngineConfig::default()
            },
        );
        assert_eq!(sr.verdict, EngineVerdict::Mate);
        assert!(sr.verified);
        assert_eq!(sr.proven_bound, Some(29));
        assert_eq!(sr.pv.len(), 29);

        // Independently distinguish the 29-ply proof upper bound from true
        // minimality by certifying that NO forced mate exists within 27 plies.
        let mut bounds = crate::shortest::SharedBounds::new(board.turn, true);
        let mut ctl = Control::new(None, None, Some(2_000_000));
        match crate::shortest::minimize_strict_mate_with_bounds(
            &board,
            board.turn,
            29,
            sr.proof_dag.as_ref(),
            &mut bounds,
            crate::shortest::MinimizationPolicy::ProofDagGuided,
            &mut ctl,
        ) {
            crate::shortest::ShortestOutcome::ExactMinimal {
                strict_plies,
                pv,
                proof_dag,
                ..
            } => {
                assert_eq!(
                    strict_plies, 29,
                    "muso_030 must be independently certified ExactMinimal at 29 plies (no mate <= 27 plies)"
                );
                assert_eq!(pv.len(), 29);
                assert_eq!(
                    check_proof_dag_for_controlled(
                        &board,
                        &proof_dag,
                        board.turn,
                        &mut Control::unlimited()
                    ),
                    Ok(true)
                );
            }
            other => panic!("expected ExactMinimal 29p certification on muso_030, got {other:?}"),
        }
    }
}
