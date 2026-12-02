//! Proof-pieces (証明駒) cache tests (LONG_MATE_ROADMAP L2-2):
//! population from a proven search, reuse under a covering
//! attacker hand, and the two blocking conditions (attacker hand
//! missing a used piece; defender hand larger than at proof time).

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};

const MATE1: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
const MATE1_EXTRA: &str = "8k/9/8P/9/9/9/9/9/7R1 b GS 1";
const MATE1_NO_GOLD: &str = "8k/9/8P/9/9/9/9/9/7R1 b S 1";
const MATE1_DEF_HAND: &str = "8k/9/8P/9/9/9/9/9/7R1 b Gp 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

fn solve(solver: &mut DfpnSolver, sfen: &str) -> DfpnResult {
    solver.solve(&Board::from_sfen(sfen).unwrap())
}

#[test]
fn proof_pieces_reuse_with_covering_hand() {
    let mut s = DfpnSolver::new(10_000_000);
    // First solve populates the cache from the proven arena.
    assert!(matches!(solve(&mut s, MATE1), DfpnResult::Mate { .. }));
    assert!(s.proof_pieces_len() > 0, "cache must be populated");
    let hits0 = s.proof_pieces_hits();
    // Same squares, attacker hand G+S: the proof used only the
    // gold, so it transfers -- answered at the root, no search.
    match solve(&mut s, MATE1_EXTRA) {
        DfpnResult::Mate { visits, pv, .. } => {
            assert_eq!(visits, 0, "root reuse must not search");
            assert_eq!(pv.len(), 1);
        }
        other => panic!("expected cached mate, got {other:?}"),
    }
    assert!(s.proof_pieces_hits() > hits0);
}

#[test]
fn proof_pieces_blocked_without_the_used_piece() {
    let mut s = DfpnSolver::new(10_000_000);
    assert!(matches!(solve(&mut s, MATE1), DfpnResult::Mate { .. }));
    let hits0 = s.proof_pieces_hits();
    // Silver only: the stored proof drops a gold, so no transfer.
    let r = solve(&mut s, MATE1_NO_GOLD);
    assert!(!matches!(r, DfpnResult::Mate { visits: 0, .. }));
    assert_eq!(s.proof_pieces_hits(), hits0, "no reuse may happen");
}

#[test]
fn proof_pieces_blocked_by_larger_defender_hand() {
    let mut s = DfpnSolver::new(10_000_000);
    assert!(matches!(solve(&mut s, MATE1), DfpnResult::Mate { .. }));
    let hits0 = s.proof_pieces_hits();
    // Defender now holds a pawn (at proof time: nothing). The mate
    // still exists and df-pn finds it by searching, but the cache
    // must not transfer the proof.
    match solve(&mut s, MATE1_DEF_HAND) {
        DfpnResult::Mate { visits, .. } => {
            assert!(visits > 0, "must come from search, not the cache")
        }
        other => panic!("expected mate by search, got {other:?}"),
    }
    assert_eq!(s.proof_pieces_hits(), hits0);
}

#[test]
fn proof_pieces_reuse_z076_second_solve_is_free() {
    let mut s = DfpnSolver::new(10_000_000);
    let first_len = match solve(&mut s, Z076) {
        DfpnResult::Mate { pv, pv_minimal, .. } => {
            assert!(pv_minimal, "fresh solve refines its line");
            pv.len()
        }
        other => panic!("expected mate, got {other:?}"),
    };
    assert!(s.proof_pieces_len() > 0);
    match solve(&mut s, Z076) {
        DfpnResult::Mate {
            visits,
            pv,
            pv_minimal,
            ..
        } => {
            assert_eq!(visits, 0);
            // Plan 0-4: a cache hit goes through the same line
            // refinement as a fresh proof, so the second solve
            // reports the same length and minimality as the first
            // (previously it returned the raw extracted line --
            // whatever defence extraction happened to pick first --
            // with pv_minimal = false).
            assert_eq!(pv.len(), first_len);
            assert!(pv_minimal);
        }
        other => panic!("expected cached mate, got {other:?}"),
    }
}

// ---- Plan Phase 0 regression tests (2026-12-01) ----

use rust_tsume::board::Move;
use rust_tsume::piece::{Color, PieceKind};
use rust_tsume::proof::Proof;
use rust_tsume::proofpieces::{attacker_hand_requirement, ProofPieces};

fn mv(from: Option<u8>, to: u8, drop: Option<PieceKind>) -> Move {
    Move {
        from,
        to,
        promote: false,
        drop_kind: drop,
    }
}

/// Plan 0-1 (P0): the hand-requirement computation must not
/// underflow when captures along the line replenish the attacker's
/// hand beyond the starting count. Black rook on 5e captures two
/// white golds (5f, 5g) and then drops a gold: at the drop the hand
/// holds 2 golds against a start of 0, so the requirement for gold
/// is 0 -- the old u8 computation `start - in_hand + 1` panicked in
/// debug builds and wrapped to 255 in release builds.
#[test]
fn hand_requirement_capture_replenished_drop() {
    let board = Board::from_sfen("4k4/9/9/9/4R4/4g4/4g4/9/9 b - 1").unwrap();
    // Squares: sq = rank * 9 + file_index (file_index 0 = 9筋).
    let cap1 = mv(Some(40), 49, None); // R 5e -> 5f xG
    let king1 = mv(Some(4), 3, None); // K 5a -> 6a (walk filler)
    let cap2 = mv(Some(49), 58, None); // R 5f -> 5g xG
    let king2 = mv(Some(3), 4, None); // K back
    let drop = mv(None, 31, Some(PieceKind::Gold)); // G*5d
    let proof = Proof::Attack {
        mv: cap1,
        child: Box::new(Proof::Defend {
            replies: vec![(
                king1,
                Proof::Attack {
                    mv: cap2,
                    child: Box::new(Proof::Defend {
                        replies: vec![(
                            king2,
                            Proof::Attack {
                                mv: drop,
                                child: Box::new(Proof::Mated),
                            },
                        )],
                    }),
                },
            )],
        }),
    };
    let need = attacker_hand_requirement(&board, &proof, Color::Black);
    assert_eq!(need, [0u8; 7], "captured golds fuel the drop");
}

/// Plan 0-1: a drop out of the initial hand requires exactly that
/// piece.
#[test]
fn hand_requirement_initial_hand_drop() {
    let board = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b G 1").unwrap();
    let proof = Proof::Attack {
        mv: mv(None, 3, Some(PieceKind::Gold)),
        child: Box::new(Proof::Mated),
    };
    let need = attacker_hand_requirement(&board, &proof, Color::Black);
    assert_eq!(need[4], 1, "gold index 4");
    assert_eq!(need.iter().sum::<u8>(), 1);
}

/// Defender-to-move position where Black (the attacker) mates by
/// capturing interposed pawns. White king 5a, black pawns 6b/4b,
/// black silvers 6c/4c, black rook 5e; White to move holds pawns.
/// White's only legal replies are pawn interpositions on the rook
/// file (5b, 5c, 5d); every interposition is captured with mate
/// (possibly after one further interposition).
const W2: &str = "4k4/3P1P3/3S1S3/9/4R4/9/9/9/9 w 2p 1";

fn w2_tree() -> Proof {
    let drop = |to: u8| mv(None, to, Some(PieceKind::Pawn));
    let rx = |from: u8, to: u8| mv(Some(from), to, None);
    // Squares: 5b = 13, 5c = 22, 5d = 31, rook starts on 5e = 40.
    Proof::Defend {
        replies: vec![
            (
                drop(13),
                Proof::Attack {
                    mv: rx(40, 13),
                    child: Box::new(Proof::Mated),
                },
            ),
            (
                drop(22),
                Proof::Attack {
                    mv: rx(40, 22),
                    child: Box::new(Proof::Defend {
                        replies: vec![(
                            drop(13),
                            Proof::Attack {
                                mv: rx(22, 13),
                                child: Box::new(Proof::Mated),
                            },
                        )],
                    }),
                },
            ),
            (
                drop(31),
                Proof::Attack {
                    mv: rx(40, 31),
                    child: Box::new(Proof::Defend {
                        replies: vec![
                            (
                                drop(22),
                                Proof::Attack {
                                    mv: rx(31, 22),
                                    child: Box::new(Proof::Mated),
                                },
                            ),
                            (
                                drop(13),
                                Proof::Attack {
                                    mv: rx(31, 13),
                                    child: Box::new(Proof::Mated),
                                },
                            ),
                        ],
                    }),
                },
            ),
        ],
    }
}

/// Plan 0-2: entries are recorded and looked up under an explicit
/// attacker, including for defender-to-move positions. A lookup
/// under the other colour must never hit, and a larger defender
/// hand blocks transfer.
#[test]
fn proof_pieces_defender_node_roles() {
    let board = Board::from_sfen(W2).unwrap();
    let mut pp = ProofPieces::new();
    pp.insert(&board, w2_tree(), Color::Black);
    let (line, plies) = pp
        .lookup(&board, Color::Black)
        .expect("tree validates and transfers under Black attacker");
    // The tree's longest line goes through both interpositions,
    // and extraction now returns that longest line (Phase 0.1-2;
    // it previously returned the first stored reply's 2-ply line).
    assert_eq!(plies, 4);
    assert_eq!(line.len(), 4);
    assert!(pp.lookup(&board, Color::White).is_none());
    let bigger = Board::from_sfen("4k4/3P1P3/3S1S3/9/4R4/9/9/9/9 w 3p 1").unwrap();
    assert!(pp.lookup(&bigger, Color::Black).is_none());
}

/// Plan 0-3: a tree that does not cover every current legal
/// defence must not be reused, even though a mating line through
/// it exists. Here the tree covers only the 5b interposition of
/// the three legal pawn drops.
#[test]
fn proof_pieces_incomplete_tree_not_reused() {
    let board = Board::from_sfen(W2).unwrap();
    let incomplete = Proof::Defend {
        replies: vec![(
            mv(None, 13, Some(PieceKind::Pawn)),
            Proof::Attack {
                mv: mv(Some(40), 13, None),
                child: Box::new(Proof::Mated),
            },
        )],
    };
    let mut pp = ProofPieces::new();
    pp.insert(&board, incomplete, Color::Black);
    assert!(pp.lookup(&board, Color::Black).is_none());
}

// Plan 0-3: the dominance conditions alone would transfer the
// W2 proof to the same position with a *smaller* defender hand
// (1 pawn instead of 2) -- one extracted line does mate -- but
// the stored tree no longer validates there (its subtrees rely
// on a second interposition), so reuse is refused and the caller
// falls back to search.

/// Phase 0.1-2: the line extracted on reuse is the stored tree's
/// longest line (the defender's longest replies), not whichever
/// defence happens to be stored first. For z076 the strict tree's
/// longest line is 9 plies, so the reused line must be 9 long and
/// agree with the reported bound.
#[test]
fn proof_pieces_lookup_extracts_the_longest_line() {
    use rust_tsume::piece::Color;
    use rust_tsume::proof::{build_proof_for, proof_plies};
    use rust_tsume::proofpieces::ProofPieces;
    let board = Board::from_sfen(Z076).unwrap();
    let tree = build_proof_for(&board, Color::Black, 9).expect("z076 tree");
    assert_eq!(proof_plies(&tree), 9);
    let mut ppt = ProofPieces::new();
    ppt.insert(&board, tree, Color::Black);
    let (line, bound) = ppt
        .lookup(&board, Color::Black)
        .expect("reuse must succeed");
    assert_eq!(bound, 9);
    assert_eq!(
        line.len(),
        bound,
        "extracted line must be the tree's longest line"
    );
}

/// Phase 0.1-5: reuse under a *shrunken* defender hand. (This
/// scenario replaces the plan 0-3 test
/// `proof_pieces_unvalidatable_tree_not_reused`, which asserted
/// no reuse here; 0.1-5's covering validation supersedes it.)
/// The W2
/// tree was built with two white pawns in hand; with only one,
/// the second-level interpositions are illegal and the strict
/// checker rejects the tree (reply counts differ) -- but every
/// currently legal defence is still covered, so the covering
/// validation accepts and reuse succeeds.
#[test]
fn proof_pieces_reuse_with_shrunken_defender_hand() {
    use rust_tsume::piece::Color;
    use rust_tsume::proof::{check_proof_covering, check_proof_for};
    use rust_tsume::solver::verify_pv_for;
    let board = Board::from_sfen(W2).unwrap();
    let shrunk = Board::from_sfen("4k4/3P1P3/3S1S3/9/4R4/9/9/9/9 w p 1").unwrap();
    let tree = w2_tree();
    assert!(
        !check_proof_for(&shrunk, &tree, Color::Black),
        "strict checker must reject the shrunken-hand tree"
    );
    assert!(check_proof_covering(&shrunk, &tree, Color::Black));
    let mut pp = ProofPieces::new();
    pp.insert(&board, tree, Color::Black);
    let (line, bound) = pp
        .lookup(&shrunk, Color::Black)
        .expect("covering reuse must succeed under a shrunken defender hand");
    // Phase A-2: with only 1 pawn in hand, every legal reply at `shrunk`
    // ends in 2 plies (no second-level interposition remains), so the
    // integrated covering verifier reports the current-board upper bound
    // (2), not the stale stored bound (4).
    assert_eq!(bound, 2);
    assert_eq!(line.len(), 2);
    assert!(
        verify_pv_for(&shrunk, &line, Color::Black),
        "extracted line must verify at the shrunken position: {line:?}"
    );
}

/// Phase A-2: when a shrunken defender hand changes which defence is
/// longest, `verify_proof_covering` / `lookup` must recompute the
/// current-board upper bound and pick the newly longest line.
#[test]
fn covering_verification_updates_longest_line_when_hand_shrinks() {
    use rust_tsume::movegen::legal_moves;
    use rust_tsume::piece::Color;
    use rust_tsume::proof::{build_proof_for, check_proof_for, proof_plies};
    use rust_tsume::solver::verify_pv_for;

    // White king 5i, Black dragon 5f (in check), White knights 6e/6f,
    // White pawn 5a (blocks P*5g/P*5h by nifu), Black silvers 3f/2f/6i,
    // Black bishop 2g, Black gold 7i, Black knight 4i, Black rooks 1g/1i.
    // With 2p in hand, K5i4h answered by 1g1h is 6 plies (P*2h -> 1h2h -> P*3h -> 2h3h),
    // while 6e5g is 4 plies (5f5g -> 6f5h -> 5g5h). With 0p in hand, K5i4h drops
    // to 2 plies while 6e5g stays 4 plies.
    // Synthetic proof-reuse position (two rooks plus a dragon), so the
    // material check is intentionally skipped.
    let with_2p =
        Board::from_sfen_unchecked("K3p4/9/9/9/3n5/3n+R1SS1/7BR/9/2GSkN2R w 2p 1").unwrap();
    let no_p = Board::from_sfen_unchecked("K3p4/9/9/9/3n5/3n+R1SS1/7BR/9/2GSkN2R w - 1").unwrap();
    let r_1g1h = Move::from_usi("1g1h").unwrap();
    let mut replies = Vec::new();
    for mv in legal_moves(&with_2p) {
        let next = with_2p.apply(mv);
        let sub = if mv.to_usi() == "5i4h" {
            let after_check = next.apply(r_1g1h);
            Proof::Attack {
                mv: r_1g1h,
                child: Box::new(
                    build_proof_for(&after_check, Color::Black, 4).expect("4-ply mate after 1g1h"),
                ),
            }
        } else {
            build_proof_for(&next, Color::Black, 5).expect("<=5-ply proof for other reply")
        };
        replies.push((mv, sub));
    }
    let tree = Proof::Defend { replies };
    assert!(check_proof_for(&with_2p, &tree, Color::Black));
    assert_eq!(proof_plies(&tree), 6);

    let mut pp = ProofPieces::new();
    pp.insert(&with_2p, tree, Color::Black);

    let (line_2p, bound_2p) = pp.lookup(&with_2p, Color::Black).expect("reuse at with_2p");
    assert_eq!(bound_2p, 6);
    assert_eq!(line_2p.len(), 6);
    assert_eq!(line_2p[0].to_usi(), "5i4h");
    assert!(verify_pv_for(&with_2p, &line_2p, Color::Black));

    let (line_0p, bound_0p) = pp.lookup(&no_p, Color::Black).expect("reuse at no_p");
    assert_eq!(bound_0p, 4);
    assert_eq!(line_0p.len(), 4);
    assert_ne!(line_0p[0].to_usi(), "5i4h");
    assert!(verify_pv_for(&no_p, &line_0p, Color::Black));
}

/// Phase 0.1-5: covering validation still verifies attacker
/// moves against the current board -- a stored pawn drop that is
/// uchifuzume here must not validate, and the entry must not be
/// reused.
#[test]
fn covering_validation_rejects_uchifuzume_attack() {
    use rust_tsume::piece::{Color, PieceKind};
    use rust_tsume::proof::{check_proof_covering, Proof};
    // White king 1a, black bishop 5f, rook 2i, black pawn in hand:
    // P*1b would be mate but is uchifuzume (illegal).
    let board = Board::from_sfen("8k/9/9/9/9/4B4/9/9/7R1 b P 1").unwrap();
    let tree = Proof::Attack {
        mv: mv(None, 17, Some(PieceKind::Pawn)), // P*1b (1b = index 17)
        child: Box::new(Proof::Mated),
    };
    assert!(!check_proof_covering(&board, &tree, Color::Black));
    let mut pp = ProofPieces::new();
    pp.insert(&board, tree, Color::Black);
    assert!(pp.lookup(&board, Color::Black).is_none());
}

/// Phase 0.1-5: a tree that leaves a currently legal defence
/// uncovered fails covering validation too.
#[test]
fn covering_validation_rejects_uncovered_defence() {
    use rust_tsume::piece::{Color, PieceKind};
    use rust_tsume::proof::{check_proof_covering, Proof};
    let board = Board::from_sfen(W2).unwrap();
    let incomplete = Proof::Defend {
        replies: vec![(
            mv(None, 13, Some(PieceKind::Pawn)),
            Proof::Attack {
                mv: mv(Some(40), 13, None),
                child: Box::new(Proof::Mated),
            },
        )],
    };
    assert!(!check_proof_covering(&board, &incomplete, Color::Black));
}
