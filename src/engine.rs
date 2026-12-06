//! Phase SH-3 / SH-7: Unified search backend interface allowing `rt-native`,
//! `sh-native` (feature `sh-native`), `sh-rust`, adaptive `hybrid`, and
//! concurrent `cooperative` engines to be benchmarked and independently
//! verified through one common contract without altering `rust-tsume`'s
//! default solver.

use crate::board::{Board, Move};
use crate::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use crate::proof::ProofDag;
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// Adaptive hybrid (Phase SH-7 P7): runs `sh-rust` first within a budgeted
    /// primary window (60% of `timeout_ms`) with strict independent certification,
    /// and seamlessly falls back to `rt-native` for the remaining deadline when
    /// `sh-rust` returns `Unknown` or uncertified.
    Hybrid,
    /// Cooperative portfolio search (Phase SH-7 P8): runs `sh-rust` and
    /// `rt-native` concurrently in scoped threads with a shared `AtomicBool`
    /// cancellation flag; the first independently certified `Mate`/`NoMate`
    /// cancels the peer immediately (guarantees `False = 0`).
    Cooperative,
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
    /// Optional cooperative cancellation flag polled by both `sh-rust` and `rt-native`.
    pub stop: Option<Arc<AtomicBool>>,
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
            stop: None,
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
    /// on `ShRust`, `ShNative`, `Hybrid`, `Cooperative`, and non-`proof_only` `RtNative`.
    pub proof_dag: Option<Arc<ProofDag>>,
    /// Proven forced-mate plies upper bound from `verify_proof_dag_covering`.
    pub proven_bound: Option<usize>,
}

fn is_accepted_definite(res: &EngineResult, verify_independently: bool) -> bool {
    match res.verdict {
        EngineVerdict::Mate => !verify_independently || (res.verified && res.proof_dag.is_some()),
        EngineVerdict::NoMate => !verify_independently || res.verified,
        EngineVerdict::Unknown => false,
    }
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
        EngineKind::Hybrid => solve_hybrid(board, cfg),
        EngineKind::Cooperative => solve_cooperative(board, cfg),
    }
}

fn solve_hybrid(board: &Board, cfg: &EngineConfig) -> EngineResult {
    let t0 = Instant::now();
    let total_deadline = cfg.timeout_ms.map(|ms| t0 + Duration::from_millis(ms));

    // Phase 1: fast `sh-rust` with 60% of the wall-clock timeout (min 50ms when set).
    let mut sh_cfg = cfg.clone();
    sh_cfg.kind = EngineKind::ShRust;
    sh_cfg.timeout_ms = cfg
        .timeout_ms
        .map(|ms| (ms.saturating_mul(60) / 100).max(50).min(ms));
    let cand = crate::sh_rust::solve_sh_rust(board, &sh_cfg);
    if is_accepted_definite(&cand, cfg.verify_independently) {
        return cand;
    }

    // Phase 2: hand off the remaining wall-clock budget to `rt-native` (release SH TT first).
    crate::sh_rust::clear_reusable_sh_tt();
    let rem_ms =
        total_deadline.map(|dl| dl.saturating_duration_since(Instant::now()).as_millis() as u64);
    if rem_ms.is_some_and(|ms| ms < 15) {
        return EngineResult {
            elapsed_us: t0.elapsed().as_micros() as u64,
            ..cand
        };
    }

    let mut rt_cfg = cfg.clone();
    rt_cfg.kind = EngineKind::RtNative;
    rt_cfg.timeout_ms = rem_ms;
    rt_cfg.visit_budget = cfg.visit_budget.saturating_sub(cand.nodes).max(100_000);
    let mut rt = solve_rt_native(board, &rt_cfg);
    rt.nodes = rt.nodes.saturating_add(cand.nodes);
    rt.search_us = rt.search_us.saturating_add(cand.search_us);
    rt.elapsed_us = t0.elapsed().as_micros() as u64;
    rt
}

struct CooperativeWatcherGuard<'scope> {
    done: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    internal_stop: Arc<AtomicBool>,
    handle: Option<std::thread::ScopedJoinHandle<'scope, ()>>,
}

impl Drop for CooperativeWatcherGuard<'_> {
    fn drop(&mut self) {
        self.internal_stop.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.done;
        let mut finished = lock.lock().unwrap_or_else(|e| e.into_inner());
        *finished = true;
        cvar.notify_one();
        drop(finished);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct PanicStopGuard(Arc<AtomicBool>);

impl Drop for PanicStopGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(true, Ordering::Relaxed);
        }
    }
}

fn run_cooperative_scoped<R1, R2, F1, F2>(
    ext_stop: Option<&Arc<AtomicBool>>,
    internal_stop: &Arc<AtomicBool>,
    work_a: F1,
    work_b: F2,
) -> (R1, R2)
where
    R1: Send,
    R2: Send,
    F1: FnOnce(Arc<AtomicBool>) -> R1 + Send,
    F2: FnOnce(Arc<AtomicBool>) -> R2 + Send,
{
    std::thread::scope(|s| {
        let _watcher = ext_stop.map(|ext| {
            let done = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let done_bg = Arc::clone(&done);
            let ext_bg = Arc::clone(ext);
            let int_bg = Arc::clone(internal_stop);
            let h_watch = s.spawn(move || {
                let (lock, cvar) = &*done_bg;
                let mut finished = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*finished {
                    if ext_bg.load(Ordering::Relaxed) {
                        int_bg.store(true, Ordering::Relaxed);
                        break;
                    }
                    let (guard, _) = cvar
                        .wait_timeout(finished, Duration::from_millis(1))
                        .unwrap_or_else(|e| e.into_inner());
                    finished = guard;
                }
            });
            CooperativeWatcherGuard {
                done,
                internal_stop: Arc::clone(internal_stop),
                handle: Some(h_watch),
            }
        });

        let stop_a = Arc::clone(internal_stop);
        let h_a = s.spawn(move || {
            let _panic_guard = PanicStopGuard(Arc::clone(&stop_a));
            work_a(stop_a)
        });
        let stop_b = Arc::clone(internal_stop);
        let h_b = s.spawn(move || {
            let _panic_guard = PanicStopGuard(Arc::clone(&stop_b));
            work_b(stop_b)
        });

        let res_a = h_a.join();
        if res_a.is_err() {
            internal_stop.store(true, Ordering::Relaxed);
        }
        let res_b = h_b.join();
        if res_b.is_err() {
            internal_stop.store(true, Ordering::Relaxed);
        }
        (
            res_a.expect("sh-rust cooperative worker panicked"),
            res_b.expect("rt-native cooperative worker panicked"),
        )
    })
}

fn solve_cooperative(board: &Board, cfg: &EngineConfig) -> EngineResult {
    let t0 = Instant::now();
    // Use a per-call internal stop flag so normal completion of one worker
    // never mutates the caller-supplied `cfg.stop` (which may be reused across
    // subsequent searches), while still forwarding external cancellation.
    let initial_stopped = cfg.stop.as_ref().is_some_and(|s| s.load(Ordering::Relaxed));
    let internal_stop = Arc::new(AtomicBool::new(initial_stopped));
    let half_tt = (cfg.tt_mb / 2).max(16);

    let mut sh_cfg = cfg.clone();
    sh_cfg.kind = EngineKind::ShRust;
    sh_cfg.tt_mb = half_tt;
    sh_cfg.stop = Some(Arc::clone(&internal_stop));

    let mut rt_cfg = cfg.clone();
    rt_cfg.kind = EngineKind::RtNative;
    rt_cfg.tt_mb = half_tt;
    rt_cfg.stop = Some(Arc::clone(&internal_stop));

    let verify_ind = cfg.verify_independently;
    let (sh_res, rt_res) = run_cooperative_scoped(
        cfg.stop.as_ref(),
        &internal_stop,
        move |stop_a| {
            let r = crate::sh_rust::solve_sh_rust(board, &sh_cfg);
            if is_accepted_definite(&r, verify_ind) {
                stop_a.store(true, Ordering::Relaxed);
            }
            r
        },
        move |stop_b| {
            let r = solve_rt_native(board, &rt_cfg);
            if is_accepted_definite(&r, verify_ind) {
                stop_b.store(true, Ordering::Relaxed);
            }
            r
        },
    );

    let total_elapsed = t0.elapsed().as_micros() as u64;
    let total_nodes = sh_res.nodes.saturating_add(rt_res.nodes);
    let sh_ok = is_accepted_definite(&sh_res, verify_ind);
    let rt_ok = is_accepted_definite(&rt_res, verify_ind);

    let mut winner = match (sh_ok, rt_ok) {
        (true, true) => {
            // Both independently certified: prefer smaller proven bound, then faster elapsed.
            let sh_key = (sh_res.proven_bound.unwrap_or(usize::MAX), sh_res.elapsed_us);
            let rt_key = (rt_res.proven_bound.unwrap_or(usize::MAX), rt_res.elapsed_us);
            if sh_key <= rt_key {
                sh_res
            } else {
                rt_res
            }
        }
        (true, false) => sh_res,
        (false, true) => rt_res,
        (false, false) => sh_res,
    };
    winner.nodes = total_nodes;
    winner.elapsed_us = total_elapsed;
    winner
}

fn solve_rt_native(board: &Board, cfg: &EngineConfig) -> EngineResult {
    let mut solver = DfpnSolver::new(cfg.visit_budget);
    solver.set_use_tt_engine(true);
    solver.set_tt_mb(cfg.tt_mb.max(1));
    solver.set_solve_mode(if cfg.proof_only {
        SolveMode::ProofOnly
    } else if cfg.verify_independently {
        SolveMode::ProofDagOnly
    } else {
        SolveMode::Full
    });
    let deadline = cfg
        .timeout_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));
    solver.set_cancellation(cfg.stop.clone(), deadline);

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
                timeout_ms: None,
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

    #[test]
    fn hybrid_and_cooperative_certify_mate_and_nomate() {
        const NOMATE2: &str = "6R+P1/8k/7sp/9/9/9/9/9/9 b r2b4g3s4n4l16p 1";
        for kind in [EngineKind::Hybrid, EngineKind::Cooperative] {
            for (sfen, expected) in [
                (Z147, EngineVerdict::Mate),
                (NOMATE2, EngineVerdict::NoMate),
            ] {
                let board = Board::from_sfen(sfen).unwrap();
                let cfg = EngineConfig {
                    kind,
                    tt_mb: 32,
                    visit_budget: 2_000_000,
                    timeout_ms: Some(10_000),
                    verify_independently: true,
                    ..EngineConfig::default()
                };
                let res = solve_with_engine(&board, &cfg);
                assert_eq!(res.verdict, expected, "{kind:?} failed on {sfen}");
                assert!(res.verified, "{kind:?} must be independently verified");
                if expected == EngineVerdict::Mate {
                    let dag = res.proof_dag.as_ref().expect("Mate must carry ProofDag");
                    assert_eq!(
                        check_proof_dag_for_controlled(
                            &board,
                            dag,
                            board.turn,
                            &mut Control::unlimited()
                        ),
                        Ok(true)
                    );
                }
            }
        }
    }

    #[test]
    fn cooperative_does_not_poison_shared_stop_flag_for_reuse() {
        let shared_stop = Arc::new(AtomicBool::new(false));
        let cfg = EngineConfig {
            kind: EngineKind::Cooperative,
            tt_mb: 32,
            visit_budget: 2_000_000,
            timeout_ms: None,
            stop: Some(Arc::clone(&shared_stop)),
            verify_independently: true,
            ..EngineConfig::default()
        };

        // First search completes normally and must NOT mutate `shared_stop` to `true`.
        let b1 = Board::from_sfen(Z076).unwrap();
        let r1 = solve_with_engine(&b1, &cfg);
        assert_eq!(r1.verdict, EngineVerdict::Mate);
        assert!(r1.verified);
        assert!(
            !shared_stop.load(Ordering::SeqCst),
            "Cooperative must not set caller-owned cfg.stop to true on normal completion"
        );

        // Reusing the exact same `shared_stop` flag for a second Cooperative search
        // must start and complete normally.
        let b2 = Board::from_sfen(Z147).unwrap();
        let r2 = solve_with_engine(&b2, &cfg);
        assert_eq!(r2.verdict, EngineVerdict::Mate);
        assert!(r2.verified);
        assert!(!shared_stop.load(Ordering::SeqCst));

        // Pre-set external stop flag must still be honored.
        shared_stop.store(true, Ordering::SeqCst);
        let r3 = solve_with_engine(&b2, &cfg);
        assert_eq!(r3.verdict, EngineVerdict::Unknown);
    }

    #[test]
    fn cooperative_watcher_exits_and_propagates_panic_without_hanging() {
        for panic_first in [true, false] {
            let ext_stop = Arc::new(AtomicBool::new(false));
            let internal_stop = Arc::new(AtomicBool::new(false));
            let t0 = Instant::now();
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_cooperative_scoped(
                    Some(&ext_stop),
                    &internal_stop,
                    move |stop_a| {
                        if panic_first {
                            panic!("injected cooperative worker A panic");
                        }
                        while !stop_a.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    },
                    move |stop_b| {
                        if !panic_first {
                            panic!("injected cooperative worker B panic");
                        }
                        while !stop_b.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    },
                )
            }));
            assert!(
                caught.is_err(),
                "worker panic must propagate to caller (panic_first={panic_first})"
            );
            assert!(
                t0.elapsed() < Duration::from_secs(2),
                "watcher and sibling worker must exit promptly without hanging"
            );
            assert!(
                !ext_stop.load(Ordering::SeqCst),
                "caller external stop flag must remain untouched on worker panic"
            );
        }
    }

    #[test]
    fn z063_and_z086_certify_exact_minimal_within_budget() {
        for (name, sfen, expected_strict) in [
            (
                "z063",
                "9/9/9/6+P2/1R5+bn/6P2/4g1B2/6k2/4PL1Ls b R2Gg3s3n2l15p 1",
                31usize,
            ),
            (
                "z086",
                "8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1",
                25usize,
            ),
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let sr = solve_with_engine(
                &board,
                &EngineConfig {
                    kind: EngineKind::ShRust,
                    tt_mb: 64,
                    visit_budget: 20_000_000,
                    timeout_ms: Some(10_000),
                    verify_independently: true,
                    ..EngineConfig::default()
                },
            );
            assert_eq!(sr.verdict, EngineVerdict::Mate, "{name}: must prove mate");
            assert!(sr.verified, "{name}: must pass independent ProofDag check");
            let ub = sr.proven_bound.expect("proven_bound");
            crate::sh_rust::clear_reusable_sh_tt();
            let mut bounds = crate::shortest::SharedBounds::new(board.turn, true);
            let mut ctl = Control::new(
                None,
                Some(Instant::now() + Duration::from_secs(10)),
                Some(20_000_000),
            );
            match crate::shortest::minimize_strict_mate_with_bounds(
                &board,
                board.turn,
                ub,
                sr.proof_dag.as_ref(),
                &mut bounds,
                crate::shortest::MinimizationPolicy::ProofDagGuided,
                &mut ctl,
            ) {
                crate::shortest::ShortestOutcome::ExactMinimal {
                    strict_plies,
                    proof_dag,
                    ..
                } => {
                    assert_eq!(
                        strict_plies, expected_strict,
                        "{name}: expected ExactMinimal {expected_strict}p"
                    );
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
                other => panic!("{name}: expected ExactMinimal, got {other:?}"),
            }
        }
    }
}
