//! Phase SH-3: Unified search backend interface allowing `rt-native`,
//! `sh-native` (feature `sh-native`), `sh-rust`, and `hybrid` engines to be
//! benchmarked and independently verified through one common contract without
//! altering `rust-tsume`'s default solver.

use crate::board::{Board, Move};
use crate::dfpn::{DfpnResult, DfpnSolver, SolveMode};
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
    pub elapsed_us: u64,
    pub verified: bool,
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
                    elapsed_us: 0,
                    verified: false,
                }
            }
        }
        EngineKind::ShRust => crate::sh_rust::solve_sh_rust(board, cfg),
        EngineKind::Hybrid => {
            // Hybrid: fast SH candidate search with strict independent verification,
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
            if cand.verdict == EngineVerdict::Mate && cand.verified {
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
            elapsed_us,
            verified: true,
        },
        DfpnResult::NoMate { visits, nodes } => EngineResult {
            verdict: EngineVerdict::NoMate,
            raw_verdict: EngineVerdict::NoMate,
            pv: Vec::new(),
            nodes: visits,
            tt_entries: nodes as u64,
            elapsed_us,
            verified: true,
        },
        DfpnResult::Unknown { visits, nodes } => EngineResult {
            verdict: EngineVerdict::Unknown,
            raw_verdict: EngineVerdict::Unknown,
            pv: Vec::new(),
            nodes: visits,
            tt_entries: nodes as u64,
            elapsed_us,
            verified: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATE1: &str = "8k/9/7G1/9/9/9/9/9/K7R b - 1";
    const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

    #[test]
    fn sh_rust_solves_and_verifies_mate1_and_z076() {
        for sfen in [MATE1, Z076] {
            let board = Board::from_sfen(sfen).unwrap();
            let cfg = EngineConfig {
                kind: EngineKind::ShRust,
                tt_mb: 16,
                visit_budget: 2_000_000,
                timeout_ms: Some(5_000),
                verify_independently: true,
                ..EngineConfig::default()
            };
            let res = solve_with_engine(&board, &cfg);
            assert_eq!(res.verdict, EngineVerdict::Mate, "failed on {sfen}");
            assert!(res.verified, "PV must be independently verified");
            assert!(!res.pv.is_empty());
        }
    }

    #[cfg(feature = "sh-native")]
    #[test]
    fn sh_native_solves_and_verifies_z076_and_downgrades_uncertified_nomate() {
        let board = Board::from_sfen(Z076).unwrap();
        let cfg = EngineConfig {
            kind: EngineKind::ShNative,
            tt_mb: 16,
            timeout_ms: Some(5_000),
            verify_independently: true,
            ..EngineConfig::default()
        };
        let res = solve_with_engine(&board, &cfg);
        assert_eq!(res.verdict, EngineVerdict::Mate);
        assert!(res.verified);
        assert_eq!(res.pv.len(), 3);

        // NoMate from sh-native must be downgraded to Unknown under verify_independently=true
        let nomate = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b P 1").unwrap();
        let res2 = solve_with_engine(&nomate, &cfg);
        assert_eq!(res2.raw_verdict, EngineVerdict::NoMate);
        assert_eq!(res2.verdict, EngineVerdict::Unknown);
        assert!(!res2.verified);
    }
}
