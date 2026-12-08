use rust_tsume::board::{Board, Move};
use rust_tsume::mudaai::{
    filter_pv, select_nominal_pv, selection_node_limit, verify_line_modulo,
    SELECT_NOMINAL_NODE_LIMIT, SELECT_NOMINAL_NODE_LIMIT_MAX,
};

fn parse_pv(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|u| Move::from_usi(u).unwrap_or_else(|| panic!("bad USI {u}")))
        .collect()
}

fn filter(sfen: &str, pv_str: &str) -> (Vec<String>, usize) {
    let board = Board::from_sfen(sfen).unwrap();
    let pv = parse_pv(pv_str);
    assert!(
        verify_line_modulo(&board, &pv),
        "input PV must verify before filtering"
    );
    let (filtered, removed) = filter_pv(&board, &pv);
    assert!(verify_line_modulo(&board, &filtered));
    (filtered.iter().map(|m| m.to_usi()).collect(), removed)
}

#[test]
fn z147_pawn_interposition_chains_removed() {
    // Kanju No.147: stated 7 moves, KHO raw PV is 29 plies because of two
    // chains of pawn interpositions against a rook check.
    let sfen = "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1";
    let pv = "3d6g 8d8e 7f1f 5e6g+ 2d2e P*3e 2e3e P*4e 3e4e P*5e 4e5e P*6e 5e6e P*7e 6e7e 8e8d 1f1d P*2d 1d2d P*3d 2d3d P*4d 3d4d P*5d 4d5d P*6d 5d6d P*7d 6d7d";
    let (filtered, removed) = filter(sfen, pv);
    assert_eq!(filtered.len(), 7, "filtered: {filtered:?}");
    assert_eq!(removed, 11);
}

#[test]
fn z206_terminal_interpositions_removed() {
    // Kanju No.206: stated 43 moves, KHO raw PV 49 plies (3 terminal pairs).
    let sfen = "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1";
    let pv = "7g8g 7f8h+ 9i8h 6e7g+ 8h7g 5d6f 5b4c+ 3a4c 5a4b 3c4b 9h9b+ 9a9b N*5d 4b5b N*4d 5b5c G*5b 5c5d 5f6e 5d6e 6g6f 6e5d 6f6e 5d6e 6i6h 5h6h 5g6f 6e5d P*5e 4c5e 6f5e 5d4c 5e5d 4c5d N*6f 5d4c N*5e 4c3c 4d3b+ 2a3b 5e4c+ 3b4c 6f5d P*6f 7g6f P*5e 6f5e P*4d 5e4d";
    let (filtered, removed) = filter(sfen, pv);
    assert_eq!(filtered.len(), 43, "filtered: {filtered:?}");
    assert_eq!(removed, 3);
}

#[test]
fn z076_allow_9_becomes_excl_3() {
    // Kanju No.76: our solver's mudaai-allowing PV is 9 plies; removing the three
    // futile interposition pairs leaves the mudaai-excluded 3-move line, whose
    // final position is mate modulo mudaai.
    let sfen = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    let pv = "7e7b+ 6d5d 7f5f P*8g 9h8g P*7f 8g7f L*6e 7f6e";
    let (filtered, removed) = filter(sfen, pv);
    assert_eq!(filtered, vec!["7e7b+", "6d5d", "7f5f"]);
    assert_eq!(removed, 3);
}

#[test]
fn z076_truncate_at_mate_modulo_prefix() {
    // Kanju No.76: the allowing PV plays out three futile
    // interposition pairs after the last real defence. The position
    // after ply 3 is already mate modulo mudaai, so tail truncation
    // ends the line there without deleting or splicing any move.
    use rust_tsume::mudaai::truncate_pv;
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let pv = parse_pv("7e7b+ 6d5d 7f5f P*8g 9h8g P*7f 8g7f L*6e 7f6e");
    assert!(verify_line_modulo(&board, &pv));
    let (truncated, cut) = truncate_pv(&board, &pv);
    assert_eq!(
        truncated.iter().map(|m| m.to_usi()).collect::<Vec<_>>(),
        vec!["7e7b+", "6d5d", "7f5f"]
    );
    assert_eq!(cut, 6);
    assert!(verify_line_modulo(&board, &truncated));
}

#[test]
fn z147_filter_and_truncate_reaches_stated_7() {
    // Kanju No.147: pair deletion alone reaches the stated 7; the
    // combined cleanup (truncate -> filter -> truncate) must reach
    // the same 7 and never cut below a verified modulo line.
    use rust_tsume::mudaai::filter_and_truncate_pv;
    let board = Board::from_sfen("9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1").unwrap();
    let pv = parse_pv("3d6g 8d8e 7f1f 5e6g+ 2d2e P*3e 2e3e P*4e 3e4e P*5e 4e5e P*6e 5e6e P*7e 6e7e 8e8d 1f1d P*2d 1d2d P*3d 2d3d P*4d 3d4d P*5d 4d5d P*6d 5d6d P*7d 6d7d");
    assert!(verify_line_modulo(&board, &pv));
    let (cleaned, _removed, _cut) = filter_and_truncate_pv(&board, &pv);
    assert_eq!(cleaned.len(), 7, "cleaned: {cleaned:?}");
    assert!(verify_line_modulo(&board, &cleaned));
}

#[test]
fn z063_rt_pv_has_no_mate_modulo_prefix() {
    // Kanju No.63 (stated 15): rt's own strict 31-ply PV cannot be
    // shortened by either operation -- pair deletion removes 0 pairs
    // (every pawn-interposition capture advances the capturing
    // piece) and tail truncation cuts 0 plies, because at every
    // defender node of *this* line a real defence (a king move or a
    // capture) still exists; the line never passes through a
    // mate-modulo position before the strict mate. The composer's
    // 15-ply line does end in such a position, but reaching it is a
    // PV-selection problem, not a post-processing one. This test
    // pins the current, measured behaviour.
    use rust_tsume::mudaai::{filter_and_truncate_pv, truncate_pv};
    let board =
        Board::from_sfen("9/9/9/6+P2/1R5+bn/6P2/4g1B2/6k2/4PL1Ls b R2Gg3s3n2l15p 1").unwrap();
    let pv = parse_pv("G*4h 5g4h G*3i 4h3i R*9h P*8h 9h8h P*7h 8h7h P*6h 7h6h P*5h 6h5h P*4h 5h4h 3h3g 8e8g P*7g 8g7g P*6g 7g6g P*5g 6g5g P*4g 5g4g 3g3f 4h3h 3i3h P*3g 3h3g 4g4f");
    assert!(verify_line_modulo(&board, &pv));
    let (truncated, cut) = truncate_pv(&board, &pv);
    assert_eq!(cut, 0);
    assert_eq!(truncated.len(), 31);
    let (cleaned, removed, cut2) = filter_and_truncate_pv(&board, &pv);
    assert_eq!((removed, cut2), (0, 0));
    assert_eq!(cleaned.len(), 31);
}

#[test]
fn z063_sakui_line_extended_with_futile_tail_truncates_to_15() {
    // Kanju No.63, the composer's line: 15 plies ending in mate
    // modulo mudaai (every remaining defence is an interposition on
    // the f-rank). Playing the futile tail out to a strict mate
    // (pawn interpositions, each captured by the rook advancing one
    // square) gives a 23-ply strict line; tail truncation ends it
    // back at the mate-modulo position, ply 15, without rewriting
    // any move.
    use rust_tsume::mudaai::truncate_pv;
    use rust_tsume::solver::verify_pv;
    let board =
        Board::from_sfen("9/9/9/6+P2/1R5+bn/6P2/4g1B2/6k2/4PL1Ls b R2Gg3s3n2l15p 1").unwrap();
    let pv = parse_pv("G*4h 5g4h G*3i 4h3i R*9h P*8h 9h8h 3h3g 8e8g 3g3f 8h3h 3i3h P*3g 3h3g 8g8f P*7f 8f7f P*6f 7f6f P*5f 6f5f P*4f 5f4f");
    assert!(
        verify_pv(&board, &pv),
        "extended line must be a strict mate line"
    );
    let (truncated, cut) = truncate_pv(&board, &pv);
    assert_eq!(truncated.len(), 15);
    assert_eq!(cut, 8);
    assert!(verify_line_modulo(&board, &truncated));
}

#[test]
fn truncate_controlled_respects_cancellation() {
    use rust_tsume::control::{Control, StopReason};
    use rust_tsume::mudaai::truncate_pv_controlled;
    use std::sync::atomic::AtomicBool;

    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let pv = parse_pv("7e7b+ 6d5d 7f5f P*8g 9h8g P*7f 8g7f L*6e 7f6e");
    let stop = AtomicBool::new(true);
    let mut ctl = Control::new(Some(&stop), None, None);
    assert_eq!(
        truncate_pv_controlled(&board, &pv, &mut ctl),
        Err(StopReason::Cancelled)
    );
}

#[test]
fn select_nominal_pv_z076_picks_nominal_line_not_strict_line() {
    // Kanju No.76: the strict 9-ply line follows futile interpositions;
    // the nominal (mudaai exclusion) value is 3, and selection must
    // return a 3-ply nominal line instead of the incumbent strict line.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let incumbent = parse_pv("7e7b+ 6d5d 7f5f P*8g 9h8g P*7f 8g7f L*6e 7f6e");
    let selected = select_nominal_pv(&board, &incumbent, None, None).expect("nominal resolves");
    assert_eq!(selected.len(), 3, "selected: {selected:?}");
    assert!(verify_line_modulo(&board, &selected));
}

#[test]
fn select_nominal_pv_z177_corrects_under_resisted_line() {
    // Kanju No.177: the strict incumbent is 9 plies, but under the
    // nominal counting the value is 7 (the work's stated length): the
    // incumbent's tail carries a futile interposition pair that pair
    // removal cannot splice out. Selection must return a 7-ply line.
    let board = Board::from_sfen("2l6/3RS4/B1nSp4/3k1+p3/9/1s2P4/9/9/9 b RSb4g3n3l15p 1").unwrap();
    let incumbent = parse_pv("S*6e 7c6e R*9d B*7d 6c7d 6d5d B*3f 4d4e 7d6c");
    let selected = select_nominal_pv(&board, &incumbent, None, None).expect("nominal resolves");
    assert_eq!(selected.len(), 7, "selected: {selected:?}");
    assert!(verify_line_modulo(&board, &selected));
}

#[test]
fn z027_no_interpositions_unchanged() {
    // Kanju No.27: KHO PV already matches the stated 11 moves.
    let sfen = "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1";
    let pv = "S*3b 4a3b 3a2b+ 3b4c 1c3c+ 2a3c R*4e 5c4d B*3b 4c3d 2b2c";
    let (filtered, removed) = filter(sfen, pv);
    assert_eq!(filtered.len(), 11);
    assert_eq!(removed, 0);
}

#[test]
fn verify_line_modulo_rejects_attacker_mated_by_reverse_check() {
    use rust_tsume::movegen::{checking_moves, is_mated, legal_moves};
    use rust_tsume::mudaai::verify_line_modulo_for;
    use rust_tsume::piece::Color;
    use rust_tsume::sakui::verify_sakui;
    use rust_tsume::solver::{verify_pv, verify_pv_excl, verify_pv_for};

    // Candidate 1: WK 9a, WR 2a, WG 3h, BB 3i, BK 1i.
    // 3i2h checks WK 9a; 3h2h captures BB and mates BK 1i by reverse check.
    let board1 = Board::from_sfen("k6r1/9/9/9/9/9/9/6g2/6B1K b - 1").unwrap();
    let pv1 = parse_pv("3i2h 3h2h");
    assert!(checking_moves(&board1).contains(&pv1[0]));
    let b1 = board1.apply(pv1[0]);
    assert!(legal_moves(&b1).contains(&pv1[1]));
    let b2 = b1.apply(pv1[1]);
    assert_eq!(b2.turn, Color::Black);
    assert!(is_mated(&b2), "attacker must be strictly mated");

    assert!(!verify_pv(&board1, &pv1));
    assert!(!verify_pv_for(&board1, &pv1, Color::Black));
    assert!(!verify_line_modulo(&board1, &pv1));
    assert!(!verify_line_modulo_for(&board1, &pv1, Color::Black));
    assert!(!verify_pv_excl(&board1, &pv1));
    let report1 = verify_sakui(&board1, &pv1);
    assert!(!report1.line_valid);
    assert!(!report1.holds);

    // Candidate 2 (variant from solver_tests): BB on 3g.
    let board2 = Board::from_sfen("k6r1/9/9/9/9/9/6B2/6g2/8K b - 1").unwrap();
    let pv2 = parse_pv("3g2h 3h2h");
    assert!(checking_moves(&board2).contains(&pv2[0]));
    let b2_1 = board2.apply(pv2[0]);
    assert!(legal_moves(&b2_1).contains(&pv2[1]));
    let b2_2 = b2_1.apply(pv2[1]);
    assert_eq!(b2_2.turn, Color::Black);
    assert!(is_mated(&b2_2));

    assert!(!verify_line_modulo(&board2, &pv2));
    assert!(!verify_pv_excl(&board2, &pv2));
    let report2 = verify_sakui(&board2, &pv2);
    assert!(!report2.line_valid);
    assert!(!report2.holds);
}

#[test]
fn verify_line_modulo_rejects_attacker_mate_modulo_by_reverse_check() {
    use rust_tsume::movegen::{checking_moves, is_mated, legal_moves};
    use rust_tsume::mudaai::{is_mate_modulo, verify_line_modulo_for};
    use rust_tsume::piece::Color;
    use rust_tsume::sakui::verify_sakui;
    use rust_tsume::solver::verify_pv_excl;

    // WR 1a, WK 2c, WG 1d, WG 2g, WP 2h, BK 1i; Black holds G and P.
    // G*2d checks WK 2c; 1d2d opens WR 1a check on BK 1i.
    // BK 1i cannot move and only has futile pawn drops P*1b..P*1h,
    // so after 1d2d Black (attacker) is not strictly mated, only mate-modulo.
    let board = Board::from_sfen("8r/9/7k1/8g/9/9/7g1/7p1/8K b GP 1").unwrap();
    let pv = parse_pv("G*2d 1d2d");
    assert!(checking_moves(&board).contains(&pv[0]));
    let b1 = board.apply(pv[0]);
    assert!(legal_moves(&b1).contains(&pv[1]));
    let b2 = b1.apply(pv[1]);
    assert_eq!(b2.turn, Color::Black);
    assert!(!is_mated(&b2), "attacker has pawn interpositions left");
    assert!(is_mate_modulo(&b2), "attacker is mate modulo mudaai");

    assert!(!verify_line_modulo(&board, &pv));
    assert!(!verify_line_modulo_for(&board, &pv, Color::Black));
    assert!(!verify_pv_excl(&board, &pv));
    let report = verify_sakui(&board, &pv);
    assert!(!report.line_valid);
    assert!(!report.holds);
}

#[test]
fn mudaai_controlled_respects_cancellation_and_deadline() {
    use rust_tsume::control::{Control, StopReason};
    use rust_tsume::mudaai::{filter_pv_controlled, verify_line_modulo_controlled};
    use rust_tsume::piece::Color;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let pv = parse_pv("7e7b+ 6d5d 7f5f P*8g 9h8g P*7f 8g7f L*6e 7f6e");

    let stop = AtomicBool::new(true);
    let mut ctl_cancel = Control::new(Some(&stop), None, None);
    assert_eq!(
        verify_line_modulo_controlled(&board, &pv, Color::Black, &mut ctl_cancel),
        Err(StopReason::Cancelled)
    );
    let mut ctl_cancel2 = Control::new(Some(&stop), None, None);
    assert_eq!(
        filter_pv_controlled(&board, &pv, &mut ctl_cancel2),
        Err(StopReason::Cancelled)
    );

    let past = Instant::now() - Duration::from_secs(1);
    let mut ctl_deadline = Control::new(None, Some(past), None);
    assert_eq!(
        verify_line_modulo_controlled(&board, &pv, Color::Black, &mut ctl_deadline),
        Err(StopReason::Deadline)
    );
    let mut ctl_deadline2 = Control::new(None, Some(past), None);
    assert_eq!(
        filter_pv_controlled(&board, &pv, &mut ctl_deadline2),
        Err(StopReason::Deadline)
    );
}

#[test]
fn mate_modulo_budget_exhaustion_is_err_not_a_verdict() {
    use rust_tsume::control::Control;
    use rust_tsume::mudaai::{is_mate_modulo_checked, is_mate_modulo_controlled};

    // Constructed position: the defender king is boxed in the corner
    // by its own immobile pieces, a bishop checks along the long
    // diagonal, and the defender's rich hand makes every defence an
    // interposition on the diagonal. The position IS mate modulo
    // mudaai, but the interposition tree is wide enough that
    // verifying it takes well over a hundred nodes.
    //
    // The contract `Solver` relies on: with an artificially tiny
    // budget the controlled form must report the stop (Err) instead
    // of collapsing into a verdict, and the checked form under the
    // production budget must answer Some(true). An exhausted check
    // is undecided -- never a definite "not mate modulo".
    let board = Board::from_sfen("8B/9/9/9/9/9/9/8R/kl7 w 4p2l2n2s2g1b1r 1").unwrap();
    // With defender-hand dominance collapse, this 7-square diagonal resolves in ~8 nodes,
    // so use a 3-node budget to exercise the budget-exhaustion contract.
    let mut ctl = Control::new(None, None, Some(3));
    assert!(
        is_mate_modulo_controlled(&board, &mut ctl).is_err(),
        "a 3-node budget must stop before the verdict"
    );
    assert_eq!(is_mate_modulo_checked(&board), Some(true));
}

/// The selection node budget is derived from the caller's remaining
/// time, not fixed: the old fixed cap (500M) was itself the binding
/// constraint for z003's selection (threshold above 500M nodes) and
/// sat close to the thresholds of z221 / z045 / z048 / z041 (>150M).
#[test]
fn selection_node_limit_scales_with_time_budget() {
    // No deadline: the historical fixed budget.
    assert_eq!(selection_node_limit(None), SELECT_NOMINAL_NODE_LIMIT);
    // The floor applies to negligible budgets.
    assert_eq!(selection_node_limit(Some(0)), SELECT_NOMINAL_NODE_LIMIT);
    assert_eq!(selection_node_limit(Some(10)), SELECT_NOMINAL_NODE_LIMIT);
    // A 120-second bench budget derives a limit far above the old
    // fixed cap, so the deadline -- not the node budget -- binds.
    assert!(selection_node_limit(Some(120_000)) > SELECT_NOMINAL_NODE_LIMIT);
    // Exact values across the derived range: the floor crossing
    // (100,000 ms x 5,000 nodes/ms = the old fixed cap), the linear
    // region, the cap point, and overflow safety at u64::MAX.
    assert_eq!(selection_node_limit(Some(100_000)), 500_000_000);
    assert_eq!(selection_node_limit(Some(100_001)), 500_005_000);
    assert_eq!(selection_node_limit(Some(120_000)), 600_000_000);
    assert_eq!(
        selection_node_limit(Some(10_000_000)),
        SELECT_NOMINAL_NODE_LIMIT_MAX
    );
    assert_eq!(
        selection_node_limit(Some(u64::MAX)),
        SELECT_NOMINAL_NODE_LIMIT_MAX
    );
    // The absolute runaway cap binds for effectively unbounded budgets.
    assert_eq!(
        selection_node_limit(Some(86_400_000)),
        SELECT_NOMINAL_NODE_LIMIT_MAX
    );
}
