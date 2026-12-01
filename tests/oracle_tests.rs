//! Tests for the least-fixed-point oracle (Phase 0-B): abstract
//! AND/OR graphs first (cycles, confluence, escapes), then shogi
//! positions, then agreement with df-pn in ProofOnly mode.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::oracle::{oracle_solve, solve_graph, Graph, NodeKind, OracleVerdict};

fn graph(kinds: &[NodeKind], children: &[&[usize]], leaves: &[bool]) -> Graph {
    Graph {
        kinds: kinds.to_vec(),
        children: children.iter().map(|c| c.to_vec()).collect(),
        mate_leaf: leaves.to_vec(),
    }
}

#[test]
fn abstract_pure_cycle_is_not_mate() {
    // OR 0 -> AND 1 -> OR 0: nothing is ever forced, W stays empty.
    let g = graph(
        &[NodeKind::Or, NodeKind::And],
        &[&[1], &[0]],
        &[false, false],
    );
    let d = solve_graph(&g);
    assert_eq!(d, vec![None, None]);
}

#[test]
fn abstract_confluence_shares_distances() {
    // AND root 0 with OR children 1, 2, both pointing at the same
    // mated leaf 3: the shared leaf's distance reaches both parents.
    let g = graph(
        &[NodeKind::And, NodeKind::Or, NodeKind::Or, NodeKind::And],
        &[&[1, 2], &[3], &[3], &[]],
        &[false, false, false, true],
    );
    let d = solve_graph(&g);
    assert_eq!(d[3], Some(0));
    assert_eq!(d[1], Some(1));
    assert_eq!(d[2], Some(1));
    assert_eq!(d[0], Some(2));
}

#[test]
fn abstract_cycle_with_escape_stays_open() {
    // AND 0 defends via leaf 1 (mate) or OR 2, which cycles back to
    // 0. The cycle never enters W, so 0 is not mate -- but OR 3,
    // which can choose the direct line 4 -> 1, is mate in 2.
    let g = graph(
        &[
            NodeKind::And,
            NodeKind::And,
            NodeKind::Or,
            NodeKind::Or,
            NodeKind::And,
        ],
        &[&[1, 2], &[], &[0], &[4], &[1]],
        &[false, true, false, false, false],
    );
    let d = solve_graph(&g);
    assert_eq!(d[0], None, "defender escapes into the cycle");
    assert_eq!(d[2], None);
    assert_eq!(d[4], Some(1));
    assert_eq!(d[3], Some(2));
}

#[test]
fn oracle_mate_in_one_both_colours() {
    let (v, _) = oracle_solve(
        &Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap(),
        100_000,
    );
    assert_eq!(v, OracleVerdict::Mate(1));
    let (v, _) = oracle_solve(
        &Board::from_sfen("1r7/9/9/9/9/9/p8/9/K8 w g 1").unwrap(),
        100_000,
    );
    assert_eq!(v, OracleVerdict::Mate(1));
}

#[test]
fn oracle_lone_gold_is_no_mate() {
    let (v, _) = oracle_solve(
        &Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap(),
        100_000,
    );
    assert_eq!(v, OracleVerdict::NoMate);
}

#[test]
fn ghi_stopgap_turns_cyclic_disproof_unknown() {
    // Case study for GHI.md: lone rook vs lone king is exactly
    // no-mate (the oracle closes the 6,966-position graph), but
    // df-pn's disproof runs through repetition leaves and shared
    // nodes, so the root ends history-dependent and the Phase 0-B
    // stopgap reports Unknown rather than the (here correct)
    // NoMate. Closing this gap is the full GHI design's job.
    let sfen = "9/9/9/9/4k4/9/9/9/4R4 b - 1";
    let b = Board::from_sfen(sfen).unwrap();
    let (ov, _) = oracle_solve(&b, 200_000);
    assert_eq!(ov, OracleVerdict::NoMate);
    assert!(matches!(dfpn_proof_only(sfen), DfpnResult::Unknown { .. }));
}

fn dfpn_proof_only(sfen: &str) -> DfpnResult {
    let b = Board::from_sfen(sfen).unwrap();
    let mut s = DfpnSolver::new(20_000_000);
    s.set_proof_only(true);
    s.solve(&b)
}

#[test]
fn dfpn_agrees_with_oracle_on_small_positions() {
    // Every position small enough for the oracle to close must get
    // the same verdict from df-pn (ProofOnly). This is the
    // differential test the GHI design is validated against.
    let positions = [
        "8k/9/8P/9/9/9/9/9/7R1 b G 1",          // mate in 1
        "1r7/9/9/9/9/9/p8/9/K8 w g 1",          // mate in 1, white
        "9/9/9/9/4k4/9/9/9/9 b G 1",            // lone gold: no mate
        "9/9/9/9/4k4/9/9/9/4R4 b - 1",          // lone rook: cycles exist
        // Wide-branching positions (e.g. rook + bishop vs a roaming
        // king) exceed the oracle's enumeration cap even at shallow
        // depth; the oracle is a small-graph instrument by design.
    ];
    for sfen in positions {
        let b = Board::from_sfen(sfen).unwrap();
        let (ov, n) = oracle_solve(&b, 200_000);
        assert_ne!(ov, OracleVerdict::Unknown, "oracle capped on {sfen} ({n})");
        let dv = dfpn_proof_only(sfen);
        match ov {
            OracleVerdict::Mate(d) => match dv {
                DfpnResult::Mate { pv, .. } => assert_eq!(
                    pv.len() as u32, d,
                    "mate distance differs on {sfen}: oracle {d}, dfpn {}",
                    pv.len()
                ),
                other => panic!("oracle says mate in {d} on {sfen}, dfpn says {other:?}"),
            },
            OracleVerdict::NoMate => assert!(
                !matches!(dv, DfpnResult::Mate { .. }),
                "oracle says no mate on {sfen}, dfpn says {dv:?}"
            ),
            OracleVerdict::Unknown => unreachable!(),
        }
    }
}
