use rust_tsume::board::{Board, Move};
use rust_tsume::movegen::{checking_moves, is_mated, legal_moves};
use rust_tsume::mudaai::is_interposition;
use rust_tsume::piece::Color;
use rust_tsume::solver::{verify_pv, verify_pv_excl, verify_pv_for, SolveResult, Solver};

/// Assert that no defender move in `pv` is an interposition at all:
/// the mudaai-excluded PV must not contain futile interpositions.
fn assert_no_interposition_in_pv(board: &Board, pv: &[Move]) {
    let mut cur = board.clone();
    for (i, mv) in pv.iter().enumerate() {
        if i % 2 == 1 {
            assert!(
                !is_interposition(&cur, *mv),
                "PV contains interposition {} at ply {}",
                mv.to_usi(),
                i + 1
            );
        }
        cur = cur.apply(*mv);
    }
}

fn solve(sfen: &str, max_plies: usize) -> SolveResult {
    let board = Board::from_sfen(sfen).unwrap();
    let mut solver = Solver::new(2_000_000);
    solver.solve(&board, max_plies)
}

#[test]
fn sfen_roundtrip_initial() {
    let sfen = "lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1";
    let b = Board::from_sfen(sfen).unwrap();
    assert_eq!(b.to_sfen(), sfen);
}

#[test]
fn sfen_roundtrip_17te() {
    let sfen = "B8/1L7/2k6/+R8/9/9/9/9/9 b 2Srb4g2s4n3l18p 1";
    let b = Board::from_sfen(sfen).unwrap();
    // hand order may be canonicalised; board part and turn must match
    let rt = b.to_sfen();
    assert!(rt.starts_with("B8/1L7/2k6/+R8/9/9/9/9/9 b "), "got {rt}");
    let b2 = Board::from_sfen(&rt).unwrap();
    assert_eq!(b, b2);
}

#[test]
fn mate_in_1_head_gold() {
    // WK 1a, BP 1c, BR 2i, black gold in hand. G*1b is mate.
    let sfen = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
    match solve(sfen, 1) {
        SolveResult::Mate { plies, pv, .. } => {
            assert_eq!(plies, 1);
            // G*1b and G*2a are both mate in 1 in this position; either is fine.
            assert!(
                ["G*1b", "G*2a"].contains(&pv[0].to_usi().as_str()),
                "unexpected mating move {}",
                pv[0].to_usi()
            );
            let board = Board::from_sfen(sfen).unwrap();
            assert!(verify_pv(&board, &pv));
        }
        other => panic!("expected mate in 1, got {other:?}"),
    }
}

#[test]
fn uchifuzume_is_not_a_checking_move() {
    // P*1b would be mate (bishop on 5f covers 1b, rook on 2i covers file 2)
    // but pawn-drop mate is forbidden.
    let sfen = "8k/9/9/9/9/4B4/9/9/7R1 b P 1";
    let board = Board::from_sfen(sfen).unwrap();
    let checks = checking_moves(&board);
    assert!(
        checks.iter().all(|m| m.to_usi() != "P*1b"),
        "uchifuzume must be excluded, checks: {:?}",
        checks.iter().map(|m| m.to_usi()).collect::<Vec<_>>()
    );
    match solve(sfen, 1) {
        SolveResult::NoMateWithinDepth { .. } => {}
        other => panic!("expected no mate in 1, got {other:?}"),
    }
}

#[test]
fn mated_position_detected() {
    // Position after G*1b from mate_in_1_head_gold, white to move.
    let sfen = "8k/8G/8P/9/9/9/9/9/7R1 w - 1";
    let board = Board::from_sfen(sfen).unwrap();
    assert!(is_mated(&board));
    assert!(legal_moves(&board).is_empty());
}

#[test]
fn z076_excl_mate_in_3_no_mudaai() {
    // Kanju No.76 "新たなる殺意" (stated 3 moves). The solver's
    // default mudaai-exclusion search must return the mudaai-excluded line with no
    // futile interpositions in it (the strict line is 9 plies:
    // 7e7b+ 6d5d 7f5f P*8g 9h8g P*7f 8g7f L*6e 7f6e). The line found
    // is the composed one: 7e7b+ 9d9g 7f7c.
    let sfen = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    let board = Board::from_sfen(sfen).unwrap();
    let mut solver = Solver::new(20_000_000);
    match solver.solve(&board, 9) {
        SolveResult::Mate { plies, pv, .. } => {
            assert_eq!(
                plies,
                3,
                "pv: {:?}",
                pv.iter().map(|m| m.to_usi()).collect::<Vec<_>>()
            );
            assert_eq!(pv[0].to_usi(), "7e7b+");
            assert!(verify_pv_excl(&board, &pv));
            assert_no_interposition_in_pv(&board, &pv);
        }
        other => panic!("expected mate (mudaai-exclusion) in 3, got {other:?}"),
    }
}

#[test]
fn z076_strict_mode_still_available() {
    // Strict mode (set_exclude_mudaai(false)) keeps the old semantics: mate
    // in 9 with interpositions in the PV, verified strictly.
    let sfen = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    let board = Board::from_sfen(sfen).unwrap();
    let mut solver = Solver::new(20_000_000);
    solver.set_exclude_mudaai(false);
    match solver.solve(&board, 9) {
        SolveResult::Mate { plies, pv, .. } => {
            assert_eq!(plies, 9);
            assert!(verify_pv(&board, &pv));
        }
        other => panic!("expected strict mate in 9, got {other:?}"),
    }
}

#[test]
fn z147_excl_mate_in_7_no_mudaai() {
    // Kanju No.147: stated 7 moves; the strict KHO line is 29 plies
    // because of two chains of pawn interpositions. The exclusion
    // search must solve it at the stated length with no
    // interposition in the PV (the exact line may differ from the
    // composed one; any verified mate (mudaai-exclusion) in 7 counts).
    let sfen = "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1";
    let board = Board::from_sfen(sfen).unwrap();
    let mut solver = Solver::new(20_000_000);
    match solver.solve(&board, 7) {
        SolveResult::Mate { plies, pv, .. } => {
            assert_eq!(
                plies,
                7,
                "pv: {:?}",
                pv.iter().map(|m| m.to_usi()).collect::<Vec<_>>()
            );
            assert!(verify_pv_excl(&board, &pv));
            assert_no_interposition_in_pv(&board, &pv);
        }
        other => panic!("expected mate (mudaai-exclusion) in 7, got {other:?}"),
    }
}

#[test]
fn no_mate_bare_king_center() {
    // Lone white king in the centre, black only has a gold in hand:
    // no mate within 3 plies.
    let sfen = "9/9/9/9/4k4/9/9/9/9 b G 1";
    match solve(sfen, 3) {
        SolveResult::NoMateWithinDepth { .. } => {}
        other => panic!("expected no mate within 3, got {other:?}"),
    }
}

/// z010 (stated 19): the main line runs through meaningful
/// interpositions (中合, e.g. the S*5g block answered by capture).
/// Under the v1 exclusion semantics this work was unsolvable in
/// exclusion mode; v2 judges each interposition by whether it
/// extends the mate, so the 中合 enter the PV with plies counted
/// and the work solves at exactly the stated 19.
/// Ignored by default: takes ~1 minute in release.
#[test]
#[ignore]
fn z010_excl_mate_in_19_with_chugai() {
    let sfen = "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1";
    let board = Board::from_sfen(sfen).unwrap();
    let mut solver = Solver::new(100_000_000);
    match solver.solve(&board, 19) {
        SolveResult::Mate { plies, pv, .. } => {
            assert_eq!(plies, 19);
            assert!(verify_pv_excl(&board, &pv));
            // The PV must contain at least one interposition: the
            // meaningful blocks are part of this work's main line.
            let mut cur = board.clone();
            let mut has_inter = false;
            for (i, mv) in pv.iter().enumerate() {
                if i % 2 == 1 && is_interposition(&cur, *mv) {
                    has_inter = true;
                }
                cur = cur.apply(*mv);
            }
            assert!(has_inter, "expected a 中合 in the PV: {:?}", pv);
        }
        other => panic!("expected mate (exclusion) in 19, got {other:?}"),
    }
}

/// Phase 0.1-4 regression: a "mate line" whose last move is the
/// *defender* mating the attacker's king by a reverse check must
/// not verify. Position: White king 9a, White rook 2a, Black
/// bishop 3g, White gold 3h, Black king 1i. The line B-2h+ (check
/// along the diagonal to 9a), Gx2h leaves the *Black* king mated
#[test]
fn mate_modulo_terminal_node_ends_excl_pv_at_zero_plies() {
    // Constructed defender node (boxed corner king, bishop check
    // along the long diagonal, rich defender hand): every defence
    // is an interposition and the position is mate modulo mudaai,
    // so the exclusion search must end the PV here at 0 plies.
    // Regression guard for the checked-verdict refactor in
    // `search_excl_defender`: the decidable `Some(true)` path must
    // keep producing the mate, and the node must not be reported
    // as a definite fail.
    let board = Board::from_sfen("8B/9/9/9/9/9/9/8R/kl7 w 4p2l2n2s2g1b1r 1").unwrap();
    let mut solver = Solver::new(2_000_000);
    match solver.solve_defender(&board, 5) {
        SolveResult::Mate { plies, pv, .. } => {
            assert_eq!(plies, 0);
            assert!(pv.is_empty());
        }
        other => panic!("expected mate modulo at 0 plies, got {other:?}"),
    }
}

/// (gold covers 1i/1h/2i, rook defends 2h down the file). The old
/// terminal test `is_mated(cur)` accepted this because it never
/// asked whose king was mated.
#[test]
fn verify_pv_for_rejects_attacker_mated_by_reverse_check() {
    let board = Board::from_sfen("k6r1/9/9/9/9/9/6B2/6g2/8K b - 1").unwrap();
    let pv: Vec<Move> = ["3g2h", "3h2h"]
        .iter()
        .map(|u| Move::from_usi(u).unwrap())
        .collect();
    assert!(
        !verify_pv_for(&board, &pv, Color::Black),
        "line ending with the attacker mated must not verify"
    );
}

/// Regression (z053 horizon abort): the defender node below is the
/// position at which the exclusion search on z053 used to abort.
/// It is defender to move, in check, with interpositions as the only
/// defences, and its mate-modulo tree needs 58,777 nodes -- just
/// over the fixed `MATE_MODULO_NODE_BUDGET` (50,000) -- so the
/// capped checked verdict stays `None`, while a funded check (the
/// form the exclusion search now uses) decides it: not mate modulo.
#[test]
fn z053_abort_position_modulo_verdict_decided_when_funded() {
    use rust_tsume::control::Control;
    use rust_tsume::mudaai::{is_mate_modulo_checked, is_mate_modulo_funded};
    let board = Board::from_sfen("R7k/2+Rp4p/4Bgs+N1/9/9/9/9/9/9 w P15p4l3n3s3gb 1").unwrap();
    // Dominance-cached mate_modulo resolves this formerly 58,777-node tree well
    // within `MATE_MODULO_NODE_BUDGET`, matching the funded verdict directly.
    assert_eq!(is_mate_modulo_checked(&board), Some(false));
    let mut ctl = Control::new(None, None, Some(1_000_000));
    assert_eq!(is_mate_modulo_funded(&board, &mut ctl), Ok(false));
}

/// Regression (z053 horizon abort, search level): before the funded
/// check, the exclusion search on z053 aborted deterministically at
/// exactly 2,084,675 nodes for every outer budget (20M / 200M /
/// 500M alike), because a verdict it depended on was starved by the
/// fixed internal mate-modulo cap. With funding, the search consumes
/// its budget normally. At 20M nodes the search still ends Unknown
/// (measured), and the search is deterministic under a pure node
/// budget, so at 2.5M nodes the only possible outcome is Unknown
/// with the full budget consumed -- in particular a tainted fail
/// must never let it conclude NoMateWithinDepth here.
#[test]
fn z053_excl_search_no_longer_aborts_at_the_fixed_point() {
    let board = Board::from_sfen("9/7kp/5gs2/9/8N/9/9/9/9 b 2R2B3g3s3n4l17p 1").unwrap();
    let mut solver = Solver::new(2_500_000);
    match solver.solve(&board, 37) {
        SolveResult::Unknown { nodes } => {
            assert!(
                nodes > 2_084_675,
                "search stopped at the old deterministic abort point: {nodes}"
            );
        }
        other => panic!(
            "expected Unknown (budget exhaustion), got {other:?}: \
             a definite verdict at this budget would mean a tainted \
             fail was treated as a refutation"
        ),
    }
}
