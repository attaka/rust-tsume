//! Nominal oracle tests (Issue #55 Phase 2, 「公称オラクル」).
//!
//! Acceptance criteria (from the registered spec, adapted to what is
//! reachable in-tree; see `docs/research/opencode/` for the z177/z123
//! N/A note — their SFENs are not distributable):
//!
//! 1. Known values on in-tree positions: `mate1_black` (1/1),
//!    `small_3` (nominal 1 / strict 3), the boxed-king chain
//!    positions (0/2 and 0/4 — mate modulo mudaai), and the
//!    NoMate positions shared with the strict oracle.
//! 2. Independent differential: a naive path-based recursive
//!    evaluator implemented inside this file (no graph, no memo,
//!    per-policy R=∅ fold predicate re-derived from scratch)
//!    must agree with the oracle's least fixed point.
//! 3. Unforced-condition S4 direction: the operational exclusion
//!    search (`Solver`, mudaai-exclusion mode) never certifies a
//!    nominal length below the ideal oracle value.
//! 4. `V = 0 ⟺ is_mate_modulo` (H2) across every enumerated
//!    defender node under the chain-compatible fold readings — and
//!    the recorded falsification of `MatedOnly` on chain positions.
//! 5. Every witness line passes the production independent line
//!    verifier `mudaai::verify_line_modulo_for`, and its ply count
//!    equals nominal + 2 × folded pairs.
//! 6. The strict side matches `oracle::oracle_solve` wherever the
//!    latter applies (attacker-to-move roots).

use rust_tsume::board::{Board, Move};
use rust_tsume::mudaai::{is_mate_modulo_checked, verify_line_modulo_for};
use rust_tsume::nominal_oracle::{
    nominal_solve, EmptyRealFold, NominalOracle, NominalPolicy, NominalVerdict, PairDelta,
};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::piece::Color;
use rust_tsume::solver::SolveResult;
use rust_tsume::solver::Solver;
use std::collections::HashSet;

const MATE1_BLACK: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
const SMALL_3: &str = "3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b p 1";
const SMALL_3_G: &str = "3bkb3/7B1/4P4/2N3N2/9/9/9/9/9 b Gp 1";
const CHAIN_1: &str = "K7R/9/9/9/9/9/9/9/6GSk w p 1";
const CHAIN_2: &str = "K7R/9/9/9/9/9/9/9/6GSk w 2p 1";
const UCHIFUZUME_NOMATE: &str = "7lk/7p1/8P/9/9/9/9/9/9 b P 1";
const LONE_GOLD_NOMATE: &str = "9/9/9/9/4k4/9/9/9/9 b G 1";
const ROOK_CYCLE_NOMATE: &str = "9/9/9/9/4k4/9/9/9/4R4 b - 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

/// Attacker of a tsume root: the side to move, unless the mover is
/// itself in check (mid-line defender-to-move root).
fn attacker_of(board: &Board) -> Color {
    if rust_tsume::movegen::in_check(board, board.turn) {
        board.turn.opp()
    } else {
        board.turn
    }
}

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap_or_else(|| panic!("bad USI {t}")))
        .collect()
}

const CAP: usize = 20_000;
/// Small cap for runs that are *expected* to cap out (the MatedOnly
/// reading on multi-pair chains deepens past its settled value, and
/// z076 is out of enumeration scope): the verdicts being asserted
/// (UpperBoundMate with the settled value / Unknown) stabilise long
/// before this many positions, keeping the debug suite fast.
const CAPPED_RUN_CAP: usize = 3_000;

#[test]
fn known_values_on_small_positions() {
    // (sfen, nominal, strict, synthetic-parse, skip_mated_only)
    // `skip_mated_only`: the strictest §4 terminal reading refuses
    // to fold chains whose collapsed continuation is not yet mated,
    // so it diverges on multi-pair chains (measured and recorded in
    // `mated_only_reading_is_falsified_by_chain_positions`).
    let cases: &[(&str, u32, u32, bool, bool)] = &[
        (MATE1_BLACK, 1, 1, false, false),
        // small_3: strict 3 with one collapsible pair at the
        // all-interposition defender node; the nominal line is the
        // first check alone, ending mate modulo mudaai.
        (SMALL_3, 1, 3, true, false),
        // The gold in hand mates in one outright.
        (SMALL_3_G, 1, 1, true, false),
        // Boxed-king chains: nominal 0 (mate modulo), strict = 2 x
        // pairs.
        (CHAIN_1, 0, 2, false, false),
        (CHAIN_2, 0, 4, false, true),
    ];
    for &(sfen, nominal, strict, synthetic, skip_mated_only) in cases {
        let board = if synthetic {
            Board::from_sfen_unchecked(sfen).unwrap()
        } else {
            Board::from_sfen(sfen).unwrap()
        };
        for policy in NominalPolicy::all() {
            if skip_mated_only && policy.empty_real_fold == EmptyRealFold::MatedOnly {
                continue;
            }
            let report = nominal_solve(&board, CAP, policy);
            assert_eq!(
                report.verdict,
                NominalVerdict::ExactMate { nominal, strict },
                "sfen={sfen} policy={policy:?} report.verdict={:?}",
                report.verdict
            );
        }
    }
}

#[test]
fn nomate_positions_match_the_strict_oracle_semantics() {
    let cases = [UCHIFUZUME_NOMATE, LONE_GOLD_NOMATE, ROOK_CYCLE_NOMATE];
    for sfen in cases {
        let board = Board::from_sfen(sfen).unwrap();
        // Anchor: the trusted strict oracle also refutes these.
        let (ov, _) = oracle_solve(&board, 200_000);
        assert_eq!(ov, OracleVerdict::NoMate, "sfen={sfen}");
        for policy in NominalPolicy::all() {
            let report = nominal_solve(&board, CAP, policy);
            assert_eq!(
                report.verdict,
                NominalVerdict::NoMate,
                "sfen={sfen} policy={policy:?}"
            );
        }
    }
}

#[test]
fn strict_side_matches_oracle_solve_on_attacker_roots() {
    let cases: &[(&str, u32, bool)] = &[
        (MATE1_BLACK, 1, false),
        (SMALL_3, 3, true),
        (SMALL_3_G, 1, true),
    ];
    for &(sfen, strict, synthetic) in cases {
        let board = if synthetic {
            Board::from_sfen_unchecked(sfen).unwrap()
        } else {
            Board::from_sfen(sfen).unwrap()
        };
        let (ov, _) = oracle_solve(&board, 200_000);
        assert_eq!(ov, OracleVerdict::Mate(strict), "sfen={sfen}");
        for policy in NominalPolicy::all() {
            let report = nominal_solve(&board, CAP, policy);
            match report.verdict {
                NominalVerdict::ExactMate { strict: s, .. } => assert_eq!(s, strict),
                other => panic!("sfen={sfen} policy={policy:?}: {other:?}"),
            }
        }
    }
}

#[test]
fn mated_only_reading_is_falsified_by_chain_positions() {
    // On a two-pair chain the first pair's collapsed continuation is
    // not *immediately* mated (one pawn remains), so the strictest
    // §4 terminal reading (`MatedOnly`) refuses to fold it: the
    // nominal value rises to 2 and the value-0 correspondence with
    // `is_mate_modulo` breaks. The permissive and v2 chain readings
    // fold the whole chain and stay at 0. This is the measured
    // policy discrimination recorded for Issue #55: `MatedOnly` is
    // not the reading that matches the operational semantics.
    let board = Board::from_sfen(CHAIN_2).unwrap();
    assert_eq!(is_mate_modulo_checked(&board), Some(true));

    for policy in NominalPolicy::all() {
        let cap = if policy.empty_real_fold == EmptyRealFold::MatedOnly {
            CAPPED_RUN_CAP
        } else {
            CAP
        };
        let report = nominal_solve(&board, cap, policy);
        match policy.empty_real_fold {
            EmptyRealFold::Permissive | EmptyRealFold::ChainTerminal => {
                assert_eq!(
                    report.verdict,
                    NominalVerdict::ExactMate {
                        nominal: 0,
                        strict: 4
                    },
                    "policy={policy:?}"
                );
            }
            EmptyRealFold::MatedOnly => {
                // The first pair does not fold; the oracle can only
                // certify the (inflated) upper bound 2 and never an
                // exact 0. Either way it must not claim exact 0/4.
                // (Built with the small cap: the bound settles at
                // depth 5 / 232 positions; the run then deepens until
                // the cap, which only ends it sooner.)
                match report.verdict {
                    NominalVerdict::ExactMate {
                        nominal: 0,
                        strict: 4,
                    } => {
                        panic!("MatedOnly unexpectedly folded the chain (policy={policy:?})")
                    }
                    NominalVerdict::UpperBoundMate { nominal, .. } => {
                        assert_eq!(nominal, 2, "policy={policy:?}");
                    }
                    other => panic!("policy={policy:?}: unexpected {other:?}"),
                }
            }
        }
    }
}

#[test]
fn value_zero_set_matches_is_mate_modulo() {
    // H2, direction 1 (the sound direction on a partially expanded
    // graph): every defender node carrying a *certified* value 0 has
    // a complete fold-to-mate derivation, so the production predicate
    // `is_mate_modulo` must accept it — checked over every
    // enumerated defender node, not just the root. (The converse
    // needs complete values, which the chain graphs' roaming
    // promotions put beyond the cap; the root-level agreement and
    // the MatedOnly falsification cover what is reachable.)
    for sfen in [CHAIN_1, CHAIN_2] {
        let board = Board::from_sfen(sfen).unwrap();
        for empty_real_fold in [EmptyRealFold::Permissive, EmptyRealFold::ChainTerminal] {
            let policy = NominalPolicy {
                yardstick: rust_tsume::nominal_oracle::L0Yardstick::Max,
                delta: PairDelta::PlusTwo,
                empty_real_fold,
            };
            let oracle = NominalOracle::build(&board, CAP, policy);
            let mut zeros = 0usize;
            let mut checked = 0usize;
            for (node, value) in oracle.defender_nodes() {
                checked += 1;
                if value == Some(0) {
                    zeros += 1;
                    assert_eq!(
                        is_mate_modulo_checked(node),
                        Some(true),
                        "V=0 but mate_modulo rejected at {sfen}/{empty_real_fold:?}"
                    );
                }
            }
            assert!(checked > 0, "no defender nodes enumerated at {sfen}");
            assert!(zeros > 0, "no value-0 defender nodes at {sfen}");
            // Root-level agreement in both directions under the
            // exact (floor-certified) value.
            let root_mm = is_mate_modulo_checked(&board);
            assert_eq!(root_mm, Some(true), "root mate_modulo at {sfen}");
            assert_eq!(
                oracle.value_at(&board),
                Some(Some(0)),
                "root value at {sfen}"
            );
        }
    }
}

#[test]
fn witness_lines_pass_the_production_verifier() {
    // (sfen, synthetic, skip_mated_only)
    let cases: &[(&str, bool, bool)] = &[
        (MATE1_BLACK, false, false),
        (SMALL_3, true, false),
        (SMALL_3_G, true, false),
        (CHAIN_1, false, false),
        (CHAIN_2, false, true),
    ];
    for &(sfen, synthetic, skip_mated_only) in cases {
        let board = if synthetic {
            Board::from_sfen_unchecked(sfen).unwrap()
        } else {
            Board::from_sfen(sfen).unwrap()
        };
        let attacker = attacker_of(&board);
        for policy in NominalPolicy::all() {
            if skip_mated_only && policy.empty_real_fold == EmptyRealFold::MatedOnly {
                continue;
            }
            let report = nominal_solve(&board, CAP, policy);
            let NominalVerdict::ExactMate { nominal, .. } = report.verdict else {
                panic!(
                    "sfen={sfen} policy={policy:?}: expected ExactMate, got {:?}",
                    report.verdict
                )
            };
            let line = usi_line(&report.witness.join(" "));
            // The production independent verifier must accept the
            // witness, and its ply count must equal the nominal
            // value plus two per folded pair.
            assert!(
                verify_line_modulo_for(&board, &line, attacker),
                "witness rejected by verify_line_modulo_for: sfen={sfen} policy={policy:?} line={:?}",
                report.witness
            );
            assert_eq!(
                line.len(),
                nominal as usize + 2 * report.witness_folded_pairs,
                "witness ply accounting: sfen={sfen} policy={policy:?}"
            );
        }
    }
}

#[test]
fn s4_operational_exclusion_search_never_undercuts_the_ideal() {
    // The operational nominal values (Solver in mudaai-exclusion
    // mode, the default) must not be smaller than the ideal oracle
    // value on positions where both complete (unforced condition S4
    // of Issue #23, one direction). On the small corpus they agree
    // exactly.
    let cases: &[(&str, u32, bool)] = &[
        (MATE1_BLACK, 1, false),
        (SMALL_3, 1, true),
        (SMALL_3_G, 1, true),
    ];
    for &(sfen, ideal, synthetic) in cases {
        let ideal = ideal as usize;
        let board = if synthetic {
            Board::from_sfen_unchecked(sfen).unwrap()
        } else {
            Board::from_sfen(sfen).unwrap()
        };
        let mut solver = Solver::new(2_000_000);
        assert!(solver.exclude_mudaai(), "exclusion mode is the default");
        let result = solver.solve(&board, 20);
        match result {
            SolveResult::Mate { plies, .. } => {
                assert!(
                    plies >= ideal,
                    "operational {plies} < ideal {ideal} at {sfen}"
                );
                // On this corpus they agree exactly; a strict
                // inequality would be an S4-relevant observation to
                // record, not necessarily a defect, but none occurs.
                assert_eq!(plies, ideal, "operational != ideal at {sfen}");
            }
            other => panic!("sfen={sfen}: operational search did not mate: {other:?}"),
        }
    }
}

#[test]
fn naive_recursive_evaluator_agrees_on_chain_and_mate_positions() {
    // An independent, naive, path-based re-derivation of the
    // augmented-game value: no graph, no memoisation, repetition
    // handled by an explicit path set, and the R=∅ fold predicate
    // (the only fold kind exercised by these positions) re-implemented
    // from the policy description. It must agree with the oracle's
    // least fixed point on every policy that reaches an exact value.
    use rust_tsume::movegen::{captures_on, checking_moves, evasion_moves, in_check, is_mated};

    const NONE: Option<u32> = None;

    fn fold(policy: EmptyRealFold, board: &Board, cap_to: u8) -> bool {
        // Board is the attacker-to-move position after the
        // interposition; look for a checking capture at the dropped
        // square whose continuation folds.
        match policy {
            EmptyRealFold::Permissive => true,
            EmptyRealFold::MatedOnly => checking_moves(board)
                .iter()
                .any(|c| c.from.is_some() && c.to == cap_to && is_mated(&board.apply(*c))),
            EmptyRealFold::ChainTerminal => checking_moves(board)
                .iter()
                .any(|c| c.from.is_some() && c.to == cap_to && chain_term(&board.apply(*c))),
        }
    }

    fn chain_term(board: &Board) -> bool {
        // Defender to move: mated, or every defence is an
        // interposition with a folding capture.
        if is_mated(board) {
            return true;
        }
        if !in_check(board, board.turn) {
            return false;
        }
        let (real, inters) = evasion_moves(board);
        if !real.is_empty() {
            return false;
        }
        inters.iter().all(|a| {
            let next = board.apply(*a);
            let caps = captures_on(&next, a.to);
            caps.iter().any(|c| chain_term(&next.apply(*c)))
        })
    }

    fn v_def(policy: EmptyRealFold, board: &Board, path: &mut HashSet<(u64, u64)>) -> Option<u32> {
        if is_mated(board) {
            return Some(0);
        }
        if !in_check(board, board.turn) {
            return NONE;
        }
        if !path.insert(board.position_key()) {
            return NONE; // repetition = attacker failure
        }
        let (real, inters) = evasion_moves(board);
        let mut best: Option<u32> = NONE;
        for mv in real.iter().copied() {
            let next = board.apply(mv);
            let v = v_att(policy, &next, path);
            match v.map(|v| v + 1) {
                NONE => {
                    path.remove(&board.position_key());
                    return NONE; // a real defence escapes
                }
                Some(v) => best = Some(best.map_or(v, |b: u32| b.max(v))),
            }
        }
        for a in inters.iter().copied() {
            let next = board.apply(a);
            // B(P, a): the attacker's best response. Short-circuit
            // at 0 (the value floor): without it the evaluator would
            // also price catastrophically bad responses (measured on
            // the chain positions: a silver's back-diagonal check
            // that unbinds the king) and walk into the chase
            // explosion the graph oracle avoids by never expanding
            // them.
            let mut bopt: Option<u32> = NONE;
            'responses: for m in checking_moves(&next) {
                let next2 = next.apply(m);
                let cost = if m.from.is_some() && m.to == a.to && fold(policy, &next, a.to) {
                    0
                } else {
                    2
                };
                if let Some(v) = v_def(policy, &next2, path).map(|v| cost + v) {
                    bopt = Some(bopt.map_or(v, |b: u32| b.min(v)));
                    if bopt == Some(0) {
                        break 'responses;
                    }
                }
            }
            match bopt {
                NONE => {
                    path.remove(&board.position_key());
                    return NONE; // the interposition escapes
                }
                Some(v) => best = Some(best.map_or(v, |b: u32| b.max(v))),
            }
        }
        path.remove(&board.position_key());
        best
    }

    fn v_att(policy: EmptyRealFold, board: &Board, path: &mut HashSet<(u64, u64)>) -> Option<u32> {
        let mut best: Option<u32> = NONE;
        'checks: for m in checking_moves(board) {
            let next = board.apply(m);
            if let Some(v) = v_def(policy, &next, path).map(|v| v + 1) {
                best = Some(best.map_or(v, |b: u32| b.min(v)));
                if best == Some(1) {
                    break 'checks; // the attacker floor: 1 + 0
                }
            }
        }
        best
    }

    // Cases restricted to boxed-defender positions: the naive
    // evaluator has no memoisation, so any position with an open
    // king chase explodes combinatorially (measured: MATE1_BLACK's
    // chase tree exceeded 60 s in debug). The chains have no chase.
    let cases: &[(&str, bool)] = &[(CHAIN_1, false), (CHAIN_2, false)];
    for &(sfen, synthetic) in cases {
        let board = if synthetic {
            Board::from_sfen_unchecked(sfen).unwrap()
        } else {
            Board::from_sfen(sfen).unwrap()
        };
        for empty_real_fold in [
            EmptyRealFold::Permissive,
            EmptyRealFold::ChainTerminal,
            EmptyRealFold::MatedOnly,
        ] {
            let policy = NominalPolicy {
                yardstick: rust_tsume::nominal_oracle::L0Yardstick::Max,
                delta: PairDelta::PlusTwo,
                empty_real_fold,
            };
            let report = nominal_solve(&board, CAPPED_RUN_CAP, policy);
            let expected = match report.verdict {
                // The naive evaluator explores the whole reachable
                // game (no depth cap), so it reproduces the ideal
                // value wherever the oracle certified one; on
                // MatedOnly chain_2 the oracle only ever yields an
                // upper bound, so compare against that bound.
                NominalVerdict::ExactMate { nominal, .. } => Some(nominal),
                NominalVerdict::UpperBoundMate { nominal, .. } => Some(nominal),
                other => panic!("sfen={sfen}: {other:?}"),
            };
            let naive = if rust_tsume::movegen::in_check(&board, board.turn) {
                let mut path = HashSet::new();
                v_def(empty_real_fold, &board, &mut path)
            } else {
                let mut path = HashSet::new();
                v_att(empty_real_fold, &board, &mut path)
            };
            assert_eq!(
                naive, expected,
                "naive {naive:?} != oracle {expected:?} at {sfen} / {empty_real_fold:?}"
            );
        }
    }
}

#[test]
fn z076_is_recorded_as_out_of_enumeration_scope() {
    // z076 (nominal 3 / strict 9, certified operationally by the
    // exclusion search and Phase S) has a mid-size open-hand game
    // graph: exhaustive enumeration hits the position cap before the
    // nominal root value can be certified. The oracle must report
    // 適用外 (Unknown), never a guess. This is the measured scope
    // boundary recorded for Issue #55: graph-exact nominal
    // certification of z076 is infeasible by enumeration; the
    // operational exclusion search remains the practical certifier
    // for problems of this size.
    let board = Board::from_sfen(Z076).unwrap();
    let report = nominal_solve(&board, CAPPED_RUN_CAP, NominalPolicy::OPERATIONAL_ANALOG);
    assert_eq!(
        report.verdict,
        NominalVerdict::Unknown {
            positions: report.positions
        },
        "z076 must be Unknown within the cap, got {:?}",
        report.verdict
    );
}
