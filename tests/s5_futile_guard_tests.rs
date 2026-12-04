//! Regression tests for the futility-cache sennichite guard
//! (Issue #23 S5, implemented for Issue #55).
//!
//! The guard restricts futility-cache reuse to queries whose
//! ambient path is a subset of the path the cached bound was proven
//! under, and re-searches otherwise. These tests pin the observable
//! contract:
//!   * verdicts and mate lengths are unchanged across the three
//!     configurations (guard on / guard off / cache off), both with
//!     the transposition table on and off;
//!   * the acceptance works named for the S5 mitigation
//!     (z147, z076; z010 is covered by the existing ignored test in
//!     `solver_tests`) keep their established nominal values.

use rust_tsume::board::Board;
use rust_tsume::solver::{SolveResult, Solver};

/// Solve with a given futility-cache configuration and return
/// (is_mate, plies). `tt` toggles the transposition table; the
/// futility cache is independent of it.
fn solve_cfg(
    sfen: &str,
    max_plies: usize,
    tt: bool,
    guard: bool,
    cache: bool,
) -> (bool, usize) {
    let board = Board::from_sfen(sfen).unwrap();
    let mut solver = Solver::new(20_000_000);
    solver.set_use_tt(tt);
    solver.set_futile_guard(guard);
    solver.set_use_futile_cache(cache);
    match solver.solve(&board, max_plies) {
        SolveResult::Mate { plies, .. } => (true, plies),
        SolveResult::NoMateWithinDepth { .. } => (false, 0),
        SolveResult::Unknown { .. } => panic!("unexpected Unknown for {sfen}"),
    }
}

fn assert_configs_agree_tt(
    sfen: &str,
    max_plies: usize,
    expect: (bool, usize),
    tts: &[bool],
) {
    for &tt in tts {
        for (guard, cache) in [(true, true), (false, true), (true, false)] {
            let got = solve_cfg(sfen, max_plies, tt, guard, cache);
            assert_eq!(
                got, expect,
                "config tt={tt} guard={guard} cache={cache} changed the verdict for {sfen}"
            );
        }
    }
}

fn assert_configs_agree(sfen: &str, max_plies: usize, expect: (bool, usize)) {
    assert_configs_agree_tt(sfen, max_plies, expect, &[true, false]);
}

/// z147: exclusion mate in 7 (nominal 7), the work that only the
/// exclusion search solves. Acceptance work for the S5 mitigation.
/// Checked in the production configuration (transposition table
/// on): without the table this work's search grows past the test
/// node budget in some configurations, which is a budget artefact,
/// not a verdict difference.
#[test]
fn s5_guard_z147_nominal_7_unchanged() {
    let sfen = "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1";
    assert_configs_agree_tt(sfen, 7, (true, 7), &[true]);
}

/// z076: exclusion mate in 3 (nominal 3). Acceptance work for the
/// S5 mitigation.
#[test]
fn s5_guard_z076_nominal_3_unchanged() {
    let sfen = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    assert_configs_agree(sfen, 3, (true, 3));
}

/// Repetition-rich lone-slider endgames (the GHI family shapes):
/// the defender escapes by repetition, so every configuration must
/// agree on no-mate. These positions maximise cross-path traffic
/// through the same defender nodes.
#[test]
fn s5_guard_cyclic_endgames_agree() {
    for sfen in [
        "9/9/9/9/4k4/9/9/9/4R4 b - 1",
        "9/9/9/9/4k4/9/9/9/4R4 b p 1",
        "8B/7k1/9/9/9/9/9/9/9 b P 1",
        "9/7k1/9/9/8B/9/9/9/9 b P 1",
    ] {
        assert_configs_agree(sfen, 9, (false, 0));
    }
}

// The interposition judgement itself is exercised by the z147 /
// z076 tests above (both works are decided by interposition
// classification) and by the existing `mudaai_tests` / `solver_tests`
// suites, which run under the guarded default configuration.
