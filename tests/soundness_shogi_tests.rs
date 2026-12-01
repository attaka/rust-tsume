//! Shogi-layer soundness invariants (Layer C) for the production
//! solvers, without modifying them (research/soundness-counterexamples).
//!
//! H4: a depth bound must never fabricate a mate beyond the bound,
//!     and a depth-bounded "no mate" is `NoMateWithinDepth`, never
//!     an unbounded refutation.
//! H5: raising the visit budget must never flip a definite verdict.
//! H6: reusing one `DfpnSolver` instance (other positions in
//!     between, same position twice) must match fresh instances,
//!     across solve modes and dominance on/off.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::solver::{SolveResult, Solver};

const MATE1: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
const MATE1_WHITE: &str = "1r7/9/9/9/9/9/p8/9/K8 w g 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const LONE_GOLD: &str = "9/9/9/9/4k4/9/9/9/9 b G 1";
const LONE_ROOK: &str = "9/9/9/9/4k4/9/9/9/4R4 b - 1";

fn kind(r: &DfpnResult) -> &'static str {
    match r {
        DfpnResult::Mate { .. } => "mate",
        DfpnResult::NoMate { .. } => "nomate",
        DfpnResult::Unknown { .. } => "unknown",
    }
}

fn proof_only(budget: u64) -> DfpnSolver {
    let mut s = DfpnSolver::new(budget);
    s.set_solve_mode(SolveMode::ProofOnly);
    s
}

// ---------------------------------------------------------------------------
// H4: depth limits (AND/OR Solver)
// ---------------------------------------------------------------------------

#[test]
fn depth_bound_never_fabricates_mate() {
    // z076 strict mate is 9 plies (nominal 3 modulo mudaai). With
    // the mudaai-allowing search, any bound below 9 must not
    // produce a strict mate claim longer than the bound, and the
    // bounded no-mate outcome must be the within-depth variant.
    let board = Board::from_sfen(Z076).unwrap();
    for bound in [1usize, 3, 5, 7] {
        let mut solver = Solver::new(2_000_000);
        solver.set_exclude_mudaai(false);
        // Review P2: the strict distance is known to be exactly 9,
        // so ANY mate claim below bound 9 is a fabrication and
        // must fail the test — not merely a claim longer than
        // the bound.
        match solver.solve(&board, bound) {
            SolveResult::Mate { plies, .. } => {
                panic!("fabricated mate in {plies} under bound {bound} (strict distance is 9)");
            }
            SolveResult::NoMateWithinDepth { .. } | SolveResult::Unknown { .. } => {}
        }
    }
    // Sanity: at the true bound the mate is found.
    let mut solver = Solver::new(2_000_000);
    solver.set_exclude_mudaai(false);
    match solver.solve(&board, 9) {
        SolveResult::Mate { plies, .. } => assert_eq!(plies, 9),
        other => panic!("expected mate in 9 at bound 9, got {other:?}"),
    }
}

#[test]
fn depth_bound_on_mate_in_one() {
    let board = Board::from_sfen(MATE1).unwrap();
    let mut solver = Solver::new(100_000);
    if let SolveResult::Mate { .. } = solver.solve(&board, 0) {
        panic!("mate claimed at bound 0");
    }
    let mut solver = Solver::new(100_000);
    match solver.solve(&board, 1) {
        SolveResult::Mate { plies, .. } => assert_eq!(plies, 1),
        other => panic!("expected mate in 1, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// H5: budget monotonicity (DfpnSolver, ProofOnly)
// ---------------------------------------------------------------------------

#[test]
fn budget_monotonicity_no_definite_flip() {
    for sfen in [MATE1, MATE1_WHITE, Z076, LONE_GOLD, LONE_ROOK] {
        let board = Board::from_sfen(sfen).unwrap();
        let mut definite: Option<&'static str> = None;
        for budget in [1u64, 10, 100, 1_000, 20_000, 200_000] {
            let mut solver = proof_only(budget);
            let r = solver.solve(&board);
            let k = kind(&r);
            if k != "unknown" {
                match definite {
                    None => definite = Some(k),
                    Some(prev) => assert_eq!(
                        prev, k,
                        "verdict flipped {prev} -> {k} on {sfen} at budget {budget}"
                    ),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// H6: instance reuse (DfpnSolver)
// ---------------------------------------------------------------------------

#[test]
fn solver_reuse_matches_fresh_instances() {
    let positions: Vec<Board> = [MATE1, Z076, LONE_GOLD, LONE_ROOK]
        .iter()
        .map(|s| Board::from_sfen(s).unwrap())
        .collect();
    for mode in [SolveMode::ProofOnly, SolveMode::ProofDagOnly] {
        for dominance in [true, false] {
            // Fresh-instance baseline.
            let baseline: Vec<&'static str> = positions
                .iter()
                .map(|b| {
                    let mut s = DfpnSolver::new(200_000);
                    s.set_solve_mode(mode);
                    s.set_use_dominance(dominance);
                    kind(&s.solve(b))
                })
                .collect();
            // One reused instance, positions in order, then repeated
            // in reverse order (cache/state pollution probe).
            let mut reused = DfpnSolver::new(200_000);
            reused.set_solve_mode(mode);
            reused.set_use_dominance(dominance);
            for (i, b) in positions.iter().enumerate() {
                assert_eq!(
                    kind(&reused.solve(b)),
                    baseline[i],
                    "reuse mismatch (mode {mode:?}, dominance {dominance}) at position {i}"
                );
            }
            for (i, b) in positions.iter().enumerate().rev() {
                assert_eq!(
                    kind(&reused.solve(b)),
                    baseline[i],
                    "second-pass reuse mismatch (mode {mode:?}, dominance {dominance}) at position {i}"
                );
            }
        }
    }
}

#[test]
fn mate_pv_lengths_stable_across_reuse() {
    // For mate positions, the strict PV length from a reused
    // instance must equal the fresh-instance length (ProofOnly
    // returns the raw df-pn PV; refinement is off).
    for sfen in [MATE1, Z076] {
        let board = Board::from_sfen(sfen).unwrap();
        let fresh_len = match proof_only(500_000).solve(&board) {
            DfpnResult::Mate { pv, .. } => pv.len(),
            other => panic!("expected mate on {sfen}, got {other:?}"),
        };
        let mut reused = proof_only(500_000);
        let _ = reused.solve(&Board::from_sfen(LONE_GOLD).unwrap());
        let _ = reused.solve(&Board::from_sfen(LONE_ROOK).unwrap());
        match reused.solve(&board) {
            DfpnResult::Mate { pv, .. } => assert_eq!(pv.len(), fresh_len),
            other => panic!("reused solver lost the mate on {sfen}: {other:?}"),
        }
    }
}

#[test]
fn cancellation_yields_unknown_never_nomate() {
    // Budget/cancel boundary (Issue #7): a solver whose stop flag
    // is already set must report Unknown for every corpus position,
    // including ones that are genuinely mate or genuinely no-mate.
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    for sfen in [MATE1, Z076, LONE_GOLD, LONE_ROOK] {
        let board = Board::from_sfen(sfen).unwrap();
        let stop = Arc::new(AtomicBool::new(true));
        let mut solver = proof_only(1_000_000);
        solver.set_cancellation(Some(stop.clone()), None);
        let r = solver.solve(&board);
        assert_eq!(kind(&r), "unknown", "cancelled solve on {sfen} gave {r:?}");
        stop.store(false, Ordering::SeqCst);
    }
}
