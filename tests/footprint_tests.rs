//! ProofFootprint soundness tests, adapted to the verified certification
//! boundary of current main (research track, Issue #36 follow-up).
//!
//! The PR #15 original asserted the footprint transfer claim against the
//! raw TT verdict (`TtSolver::solve` / `TtVerdict`). On current main the
//! raw verdict is `TtRawVerdict`, explicitly unverified, and is not a
//! public search outcome in the default build. These tests therefore
//! route every footprint conclusion through the independent boundary:
//! a mutated position that matches a lemma must be returned as
//! `TtVerifiedVerdict::Mate` by `TtSolver::solve_verified`, and the
//! `ProofDag` carried by that verdict must re-pass
//! `check_proof_dag_for_controlled`. A footprint claim that only the raw
//! search agrees with does NOT satisfy these tests.
#![cfg(feature = "research-footprint")]

use rust_tsume::board::{file_of, rank_of, Board, Move, Square};
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::footprint::{
    backprop_or_footprint, extract_footprint_from_dag, pawn_files_mask, sq_bit, Footprint,
    ProofLemma, MAX_HAND,
};
use rust_tsume::piece::{Color, HandKind, Piece, PieceKind};
use rust_tsume::proof::{check_proof_dag_for_controlled, ProofDag, ProofDagNode, ProofId};
use rust_tsume::tt_dfpn::{verify_disproof_certificate, TtSolver, TtVerifiedVerdict};

fn verdict_kind(v: &TtVerifiedVerdict) -> &'static str {
    match v {
        TtVerifiedVerdict::Mate(_) => "Mate",
        TtVerifiedVerdict::NoMate(_) => "NoMate",
        TtVerifiedVerdict::Unknown => "Unknown",
    }
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn total_piece_counts(board: &Board) -> [u8; 7] {
    let mut counts = [0u8; 7];
    for c in [Color::Black, Color::White] {
        let h = board.hand(c);
        for k in 0..7 {
            counts[k] = counts[k].saturating_add(h[k]);
        }
    }
    for p in board.squares.iter().flatten() {
        if let Some(hk) = p.kind.as_hand_kind() {
            counts[hk as usize] = counts[hk as usize].saturating_add(1);
        }
    }
    counts
}

fn collect_or_lemmas_from_dag(
    board: &Board,
    dag: &ProofDag,
    id: ProofId,
    attacker: Color,
    out: &mut Vec<(Board, Footprint, ProofLemma)>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match &dag.nodes[id.0 as usize] {
        ProofDagNode::Mated => {}
        ProofDagNode::Attack { mv, child } => {
            if board.turn == attacker {
                let mut budget = 64usize;
                let fp = extract_footprint_from_dag(board, dag, id, attacker, &mut budget);
                if fp.valid {
                    if let Some(lemma) = fp.bind(board, attacker, Some(*mv)) {
                        out.push((board.clone(), fp, lemma));
                    }
                }
                let next = board.apply(*mv);
                collect_or_lemmas_from_dag(&next, dag, *child, attacker, out, limit);
            }
        }
        ProofDagNode::Defend { replies } => {
            for &(mv, child_id) in replies.iter().take(4) {
                let next = board.apply(mv);
                collect_or_lemmas_from_dag(&next, dag, child_id, attacker, out, limit);
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
}

fn solve_strict_with_tt(sfen: &str) -> (Board, ProofDag) {
    let board = Board::from_sfen(sfen).unwrap();
    let mut s = DfpnSolver::new(2_000_000);
    s.set_use_tt_engine(true);
    s.set_tt_mb(4);
    s.set_delayed_interpositions(true);
    s.set_solve_mode(SolveMode::ProofDagOnly);
    match s.solve(&board) {
        DfpnResult::Mate { .. } => {
            let dag = s.last_proof_dag().unwrap().as_ref().clone();
            assert_eq!(
                check_proof_dag_for_controlled(&board, &dag, board.turn, &mut Control::unlimited()),
                Ok(true)
            );
            (board, dag)
        }
        other => panic!("expected Mate on {sfen}, got {other:?}"),
    }
}

fn mutate_outside_mask(
    base: &Board,
    fp: &Footprint,
    attacker: Color,
    rng: &mut u64,
) -> Option<Board> {
    let defender = attacker.opp();
    let mut b = base.clone();

    // Randomly trim attacker hand above `proof_hand` or cap defender hand up to `max_and_hand`
    // while keeping total pieces within Shogi limits.
    let mut counts = total_piece_counts(&b);
    for (k, _hk) in HandKind::ALL.iter().enumerate() {
        let atk_cur = b.hand(attacker)[k];
        if atk_cur > fp.proof_hand[k] && (splitmix64(rng) & 1) == 0 {
            let new_v =
                fp.proof_hand[k] + (splitmix64(rng) as u8 % (atk_cur - fp.proof_hand[k] + 1));
            let diff = atk_cur - new_v;
            b.hand_mut(attacker)[k] = new_v;
            counts[k] -= diff;
        }
        let def_cur = b.hand(defender)[k];
        if def_cur > fp.max_and_hand[k] {
            return None;
        }
        let avail = MAX_HAND[k].saturating_sub(counts[k]);
        let room_def = fp.max_and_hand[k].saturating_sub(def_cur).min(avail);
        if room_def > 0 && splitmix64(rng).is_multiple_of(3) {
            let add = (splitmix64(rng) as u8 % (room_def.min(2) + 1)).min(room_def);
            b.hand_mut(defender)[k] += add;
            counts[k] += add;
        }
        let avail_after = MAX_HAND[k].saturating_sub(counts[k]);
        if avail_after > 0 && splitmix64(rng).is_multiple_of(4) {
            let add = (splitmix64(rng) as u8 % 2).min(avail_after);
            b.hand_mut(attacker)[k] += add;
            counts[k] += add;
        }
    }

    // Mutate up to 4 empty squares strictly outside `fp.mask`.
    let candidate_kinds = [
        HandKind::Pawn,
        HandKind::Lance,
        HandKind::Knight,
        HandKind::Silver,
        HandKind::Gold,
        HandKind::Bishop,
        HandKind::Rook,
    ];
    let tries = 1 + (splitmix64(rng) % 4);
    for _ in 0..tries {
        let sq = (splitmix64(rng) % 81) as Square;
        if (fp.mask & sq_bit(sq)) != 0 || b.squares[sq as usize].is_some() {
            continue;
        }
        let color = if (splitmix64(rng) & 1) == 0 {
            attacker
        } else {
            defender
        };
        let hk = candidate_kinds[(splitmix64(rng) as usize) % candidate_kinds.len()];
        let idx = hk as usize;
        if counts[idx] >= MAX_HAND[idx] {
            continue;
        }
        let r = rank_of(sq);
        let f = file_of(sq) as u32;
        if hk == HandKind::Pawn {
            if (color == Color::Black && r == 0) || (color == Color::White && r == 8) {
                continue;
            }
            if (pawn_files_mask(&b, color) & (1u16 << f)) != 0 {
                continue;
            }
            if color == attacker && (fp.no_or_pawn_files & (1u16 << f)) != 0 {
                continue;
            }
        } else if hk == HandKind::Lance {
            if (color == Color::Black && r == 0) || (color == Color::White && r == 8) {
                continue;
            }
        } else if hk == HandKind::Knight
            && ((color == Color::Black && r <= 1) || (color == Color::White && r >= 7))
        {
            continue;
        }
        b.squares[sq as usize] = Some(Piece {
            color,
            kind: hk.to_piece_kind(),
        });
        counts[idx] += 1;
    }

    // Recompute all internal bitboards & Zobrist hashes from SFEN cleanly.
    Board::from_sfen(&b.to_sfen()).ok()
}

#[test]
fn footprint_soundness_fuzzer_positive_240_plus_mutations() {
    let problems = [
        ("toybox_01", "3sks3/9/4+P4/9/9/+B8/9/9/9 b S2rb4gs4n4l17p 1"),
        (
            "toybox_03",
            "4k4/9/PPPPPPPPP/9/9/9/9/9/9 b B4L2rb4g4s4n9p 1",
        ),
        (
            "z027",
            "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        ),
        (
            "z010",
            "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        ),
        (
            "muso_030",
            "3+P5/5s1k1/5p3/7b1/3L1B3/3L5/3L5/3R5/9 b G2Pr3g3s4nl14p 1",
        ),
        ("pin_and_nifu", "3pkp3/9/3pPp3/9/9/9/9/9/9 b Gp 1"),
    ];

    let mut rng = 0x51A6_E5F0_07B4_9C21u64;
    let mut total_tested = 0usize;

    for (name, sfen) in problems {
        let (board, dag) = solve_strict_with_tt(sfen);
        let mut collected = Vec::new();
        collect_or_lemmas_from_dag(&board, &dag, dag.root, board.turn, &mut collected, 8);
        assert!(
            !collected.is_empty(),
            "expected at least 1 valid OR footprint for {name}"
        );

        let mut per_problem = 0usize;
        let mut attempts = 0usize;
        while per_problem < 45 && attempts < 800 {
            attempts += 1;
            let (ref base, ref fp, ref lemma) = collected[attempts % collected.len()];
            let Some(mutated) = mutate_outside_mask(base, fp, base.turn, &mut rng) else {
                continue;
            };
            assert!(
                lemma.matches(&mutated, base.turn),
                "internal fuzzer mutation violated matches on {name}"
            );

            let mut checker = TtSolver::new(1);
            checker.configure(true, true, 500_000, None, None);
            let mut ctl = Control::unlimited();
            let st = checker
                .solve_verified(&mutated, &mut ctl)
                .expect("verified solve must not abort under an unlimited control");
            let dag = match &st.verdict {
                TtVerifiedVerdict::Mate(dag) => dag.clone(),
                other => panic!(
                    "SOUNDNESS VIOLATION on {name}: mutated board matched footprint yet the \
                     verified boundary returned {}! sfen={}",
                    verdict_kind(other),
                    mutated.to_sfen()
                ),
            };
            assert_eq!(
                check_proof_dag_for_controlled(&mutated, &dag, mutated.turn, &mut ctl),
                Ok(true),
                "certified ProofDag re-validation failed on mutated {name}: {}",
                mutated.to_sfen()
            );
            per_problem += 1;
            total_tested += 1;
        }
        assert!(
            per_problem >= 40,
            "expected >=40 mutations tested on {name}, got {per_problem}"
        );
    }
    assert!(
        total_tested >= 240,
        "expected >=240 total mutations across suite, got {total_tested}"
    );
    eprintln!("FOOTPRINT_FUZZ_PASSED total_mutations={total_tested}");
}

#[test]
fn footprint_negative_controls_and_guards() {
    // 1. Mutate inside mask + exceed max_and_hand on toybox_01.
    let (toy1, dag1) = solve_strict_with_tt("3sks3/9/4+P4/9/9/+B8/9/9/9 b S2rb4gs4n4l17p 1");
    let mut b1 = 64usize;
    let fp1 = extract_footprint_from_dag(&toy1, &dag1, dag1.root, toy1.turn, &mut b1);
    assert!(fp1.valid);
    let best1 = match &dag1.nodes[dag1.root.0 as usize] {
        ProofDagNode::Attack { mv, .. } => *mv,
        _ => panic!("expected Attack root"),
    };
    let lemma1 = fp1.bind(&toy1, toy1.turn, Some(best1)).unwrap();
    assert!(lemma1.matches(&toy1, toy1.turn));

    // Mutate inside mask: remove attacker's Bishop on 46 (inside mask -> turns Mate into NoMate).
    let mut inside_mut = toy1.clone();
    let mut bsq_found = None;
    for sq in 0..81u8 {
        if inside_mut.squares[sq as usize]
            .is_some_and(|p| p.color == Color::Black && p.kind == PieceKind::Horse)
        {
            bsq_found = Some(sq);
            break;
        }
    }
    let bsq = bsq_found.expect("Horse (+B) must be on board");
    assert!((fp1.mask & sq_bit(bsq)) != 0);
    inside_mut.squares[bsq as usize] = None;
    let inside_mut = Board::from_sfen(&inside_mut.to_sfen()).unwrap();
    assert!(
        !lemma1.matches(&inside_mut, Color::Black),
        "removing piece inside mask must fail lemma.matches"
    );

    // 2. Sliding-check max_and_hand violation turns mate into nomate.
    let (slide_b, slide_dag) = solve_strict_with_tt("4k4/9/4R4/4P4/9/9/9/9/9 b G 1");
    let mut b_s = 64usize;
    let slide_fp =
        extract_footprint_from_dag(&slide_b, &slide_dag, slide_dag.root, Color::Black, &mut b_s);
    if slide_fp.valid {
        let best_s = match &slide_dag.nodes[slide_dag.root.0 as usize] {
            ProofDagNode::Attack { mv, .. } => *mv,
            _ => panic!("expected Attack root"),
        };
        let slide_lemma = slide_fp.bind(&slide_b, Color::Black, Some(best_s)).unwrap();
        let mut with_extra_def_gold = slide_b.clone();
        with_extra_def_gold.hand_mut(Color::White)[HandKind::Gold as usize] += 1;
        let with_extra_def_gold = Board::from_sfen(&with_extra_def_gold.to_sfen()).unwrap();
        // Defender had no gold/rook/bishop/etc., so giving defender interpositions violates max_and_hand.
        if slide_fp.max_and_hand[HandKind::Gold as usize] == 0 {
            assert!(!slide_lemma.matches(&with_extra_def_gold, Color::Black));
        }
    }

    // 3. `req_and_pawn_files`: defender cannot interpose P on 1b due to existing White pawn on 1i.
    //    Only mating line is Rook 9c->1c(+), where 1b has no other attacker so removing 1i allows P*1b -> NoMate.
    let nifu_exact = Board::from_sfen("7pk/7p1/R8/9/9/9/9/9/8p b p 1").unwrap();
    let mut chk = TtSolver::new(1);
    chk.configure(true, true, 100_000, None, None);
    let mut ctl = Control::unlimited();
    let st = chk
        .solve_verified(&nifu_exact, &mut ctl)
        .expect("verified solve must not abort under an unlimited control");
    let dag_n = match &st.verdict {
        TtVerifiedVerdict::Mate(dag) => (**dag).clone(),
        other => panic!(
            "expected verified Mate with nifu lock, got {}",
            verdict_kind(other)
        ),
    };
    let mut b_n = 64usize;
    let fp_n = extract_footprint_from_dag(&nifu_exact, &dag_n, dag_n.root, Color::Black, &mut b_n);
    assert!(fp_n.valid, "corner nifu footprint must be valid");
    assert_ne!(
        fp_n.req_and_pawn_files & (1u16 << 8),
        0,
        "expected file index 8 in req_and_pawn_files, got {:b}",
        fp_n.req_and_pawn_files
    );
    let best_n = match &dag_n.nodes[dag_n.root.0 as usize] {
        ProofDagNode::Attack { mv, .. } => *mv,
        _ => panic!("expected Attack root"),
    };
    let lemma_n = fp_n.bind(&nifu_exact, Color::Black, Some(best_n)).unwrap();
    assert!(lemma_n.matches(&nifu_exact, Color::Black));
    // Remove White P@1i (index 8*9 + 8 = 80) -> matches MUST be false AND position becomes NoMate (White drops P*1b)!
    let mut removed_p1i = nifu_exact.clone();
    removed_p1i.squares[8 * 9 + 8] = None;
    let removed_p1i = Board::from_sfen(&removed_p1i.to_sfen()).unwrap();
    assert!(!lemma_n.matches(&removed_p1i, Color::Black));
    let st_removed = chk
        .solve_verified(&removed_p1i, &mut ctl)
        .expect("verified solve must not abort under an unlimited control");
    match &st_removed.verdict {
        TtVerifiedVerdict::NoMate(cert) => {
            assert_eq!(
                verify_disproof_certificate(&removed_p1i, cert, &mut ctl),
                Ok(true),
                "carried disproof certificate must re-verify independently"
            );
        }
        other => panic!(
            "expected verified NoMate after removing P@1i, got {}",
            verdict_kind(other)
        ),
    }

    // 4. Reject pawn-drop OR move (uchifuzume safety) and double-king position.
    let drop_p = Move::from_usi("P*5b").unwrap();
    assert!(!backprop_or_footprint(&nifu_exact, Color::Black, drop_p, fp_n).valid);

    let dbl_k = Board::from_sfen("3pkp3/9/4P4/9/9/9/9/3r5/4K4 b G 1").unwrap();
    let (_, dag_dk) = solve_strict_with_tt("3pkp3/9/4P4/9/9/9/9/3r5/4K4 b G 1");
    let mut b_dk = 64usize;
    let fp_dk = extract_footprint_from_dag(&dbl_k, &dag_dk, dag_dk.root, Color::Black, &mut b_dk);
    assert!(!fp_dk.valid, "double-king board must be rejected");
}

#[test]
fn footprint_extraction_metrics_report() {
    let suite = [
        ("toybox_01", "3sks3/9/4+P4/9/9/+B8/9/9/9 b S2rb4gs4n4l17p 1"),
        (
            "toybox_02",
            "7nl/7k1/6p2/6S1p/9/9/9/9/9 b GS2r2b3g2s3n3l16p 1",
        ),
        (
            "toybox_03",
            "4k4/9/PPPPPPPPP/9/9/9/9/9/9 b B4L2rb4g4s4n9p 1",
        ),
        (
            "z027",
            "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        ),
        ("z147", "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1"),
        (
            "z010",
            "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        ),
        (
            "muso_030",
            "3+P5/5s1k1/5p3/7b1/3L1B3/3L5/3L5/3R5/9 b G2Pr3g3s4nl14p 1",
        ),
    ];
    eprintln!("problem,or_nodes_sampled,valid_lemmas,avg_mask_pop,avg_pieces");
    for (name, sfen) in suite {
        let (board, dag) = solve_strict_with_tt(sfen);
        let mut collected = Vec::new();
        collect_or_lemmas_from_dag(&board, &dag, dag.root, board.turn, &mut collected, 64);
        let valid = collected.len();
        let sum_pop: u64 = collected
            .iter()
            .map(|(_, fp, _)| u64::from(fp.mask.count_ones()))
            .sum();
        let sum_pcs: u64 = collected
            .iter()
            .map(|(_, _, l)| u64::from(l.num_pieces))
            .sum();
        let avg_pop = if valid > 0 {
            sum_pop as f64 / valid as f64
        } else {
            0.0
        };
        let avg_pcs = if valid > 0 {
            sum_pcs as f64 / valid as f64
        } else {
            0.0
        };
        eprintln!("{name},64,{valid},{avg_pop:.1},{avg_pcs:.1}");
    }
}
