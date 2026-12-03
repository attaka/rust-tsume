use rust_tsume::board::{Board, Move};
use rust_tsume::kif::sakui_line_from_kif;
use rust_tsume::movegen::{checking_moves, is_mated, legal_moves};
use rust_tsume::mudaai::{filter_pv, is_interposition, is_mate_modulo, is_mate_modulo_checked, verify_line_modulo};
use rust_tsume::sakui::{verify_sakui, verify_sakui_with_budget};
use std::collections::HashMap;

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

#[test]
fn kif_parser_extracts_composed_lines() {
    // Move sections in the style of the Kanju database KIF files.
    let z076 = "   1 ７二香成(75) \n   2 ９七龍(94)   \n   3 ７三龍(76)   \n   4 詰み         \n";
    assert_eq!(
        sakui_line_from_kif(z076).unwrap(),
        usi_line("7e7b+ 9d9g 7f7c")
    );
    let z177 = "   1 ６五銀打     \n   2 同　桂(73)   \n   3 ９四飛打     \n   4 ８四角打     \n   5 ７四銀(63)   \n   6 ６二角(84)   \n   7 ６三銀成(74) \n   8 詰み         \n";
    assert_eq!(
        sakui_line_from_kif(z177).unwrap(),
        usi_line("S*6e 7c6e R*9d B*8d 6c7d 8d6b 7d6c+")
    );
    let z027 = "   1 ３二銀打     \n   2 同　玉(41)   \n   3 ２二角成(31) \n   4 ４三玉(32)   \n   5 ３三飛成(13) \n   6 同　桂(21)   \n   7 ４五飛打     \n   8 同　桂(33)   \n   9 ５二角打     \n  10 同　金(53)   \n  11 ４四金打     \n";
    assert_eq!(
        sakui_line_from_kif(z027).unwrap(),
        usi_line("S*3b 4a3b 3a2b+ 3b4c 1c3c+ 2a3c R*4e 3c4e B*5b 5c5b G*4d")
    );
}

#[test]
fn sakui_budget_exhaustion_is_unknown_not_no_mate() {
    // Regression (review P0-1, 2026-12-01): with a starved budget the
    // verifier must report unknowns and withhold `holds`, not count
    // unexamined alternatives as non-mating.
    let b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let line = usi_line("7e7b+ 9d9g 7f7c");
    // Budget 0: nothing that needs search nodes can be proven, so
    // every defence alternative (which needs at least one attacker
    // node) must come back unknown. (A merely small budget is not
    // enough: the mate-modulo shortcut settles many z076
    // alternatives without spending search nodes.)
    let report = verify_sakui_with_budget(&b, &line, 0);
    assert!(report.line_valid);
    assert!(!report.holds);
    assert!(
        report
            .attackers
            .iter()
            .chain(report.defences.iter())
            .any(|c| c.unknown_alternatives > 0),
        "expected at least one unknown alternative: {report:?}"
    );
    assert!(
        report
            .attackers
            .iter()
            .chain(report.defences.iter())
            .all(|c| c.unknown_alternatives == 0 || !c.ok),
        "an alternative with unknowns must not be ok: {report:?}"
    );
}

#[test]
fn z076_solves_as_composed() {
    let b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let line = usi_line("7e7b+ 9d9g 7f7c");
    let report = verify_sakui(&b, &line);
    assert!(report.line_valid);
    assert!(
        report.holds,
        "z076 sakui should hold: defences={:?} attackers={:?}",
        report.defences, report.attackers
    );
}

/// Game-value reference for "mates modulo mudaai within `r` filtered
/// plies" (SEMANTICS.md sec. 7): a futile interposition plus its
/// capture costs 0 plies, every other ply costs 1. Used only by the
/// known-limitation test below as an independent semantic oracle.
mod modulo_oracle {
    use super::*;

    pub fn d_mates(pos: &Board, r: usize, memo: &mut HashMap<((u64, u64), usize, bool), bool>, depth: usize) -> bool {
        if is_mated(pos) || is_mate_modulo(pos) {
            return true;
        }
        if r == 0 || depth > 64 {
            return false;
        }
        let key = (pos.position_key(), r, false);
        if let Some(&v) = memo.get(&key) {
            return v;
        }
        let mut all = true;
        for d in legal_moves(pos) {
            if !defence_ok(pos, d, r, memo, depth) {
                all = false;
                break;
            }
        }
        memo.insert(key, all);
        all
    }

    fn a_mates(pos: &Board, r: usize, memo: &mut HashMap<((u64, u64), usize, bool), bool>, depth: usize) -> bool {
        if r == 0 || depth > 64 {
            return false;
        }
        let key = (pos.position_key(), r, true);
        if let Some(&v) = memo.get(&key) {
            return v;
        }
        let mut any = false;
        for m in checking_moves(pos) {
            if d_mates(&pos.apply(m), r - 1, memo, depth + 1) {
                any = true;
                break;
            }
        }
        memo.insert(key, any);
        any
    }

    fn defence_ok(pos: &Board, d: Move, r: usize, memo: &mut HashMap<((u64, u64), usize, bool), bool>, depth: usize) -> bool {
        let child = pos.apply(d);
        if is_interposition(pos, d) {
            for cap in checking_moves(&child) {
                if cap.from.is_some() && cap.to == d.to && d_mates(&child.apply(cap), r, memo, depth + 1) {
                    return true;
                }
            }
            if r >= 2 {
                for m in checking_moves(&child) {
                    if d_mates(&child.apply(m), r - 2, memo, depth + 1) {
                        return true;
                    }
                }
            }
            false
        } else {
            r >= 1 && a_mates(&child, r - 1, memo, depth + 1)
        }
    }
}

#[test]
fn mudaai_pair_midline_defence_counted_as_escape_known_limitation() {
    // PR #83 post-review, residual condition 2 (tracked as Issue #55
    // (A)/(B) work): an alternative defence whose mating line contains
    // a futile interposition pair *mid-line* is invisible to the
    // alternative search. The search counts plies strictly and only
    // consults mate-modulo at defender nodes it reaches within the
    // ply budget; here the pair sits before the final defence, so at
    // budget exhaustion the position is neither mated nor mate modulo
    // and the pair is never absorbed.
    //
    // Position: rook check along the 1-file; the king's only real
    // defence is 1a2a, after which the bishop mates. Every pawn
    // interposition P*1c..P*1h also mates modulo in the same nominal
    // length: the long line through it filters back to the claimed
    // line exactly (asserted below), and the game-value oracle
    // confirms every defence mates modulo within the nominal
    // remaining 2 plies. Semantically the line is complete.
    let board = Board::from_sfen("8k/9/9/6B2/9/9/9/6L2/K6R1 b p 1").unwrap();
    let claimed = usi_line("2i1i 1a2a 3d1b+");
    assert!(verify_line_modulo(&board, &claimed));
    for sq in ["1c", "1d", "1e", "1f", "1g", "1h"] {
        let long = usi_line(&format!("2i1i P*{sq} 1i{sq} 1a2a 3d1b+"));
        assert!(verify_line_modulo(&board, &long), "long line through P*{sq}");
        let (filtered, removed) = filter_pv(&board, &long);
        assert_eq!(removed, 1, "P*{sq} pair must be futile");
        assert_eq!(filtered, claimed, "P*{sq} line must filter to the claimed line");
    }
    // Semantic completeness by the independent game-value oracle.
    let pos1 = board.apply(claimed[0]);
    let mut memo = HashMap::new();
    assert!(
        modulo_oracle::d_mates(&pos1, 2, &mut memo, 0),
        "every defence mates modulo within the nominal remaining length"
    );
    // Non-absorption: after the P*1c pair the defender still has the
    // real defence 1a2a, so the node is not mate modulo.
    let mut cur = board.clone();
    for m in usi_line("2i1i P*1c 1i1c") {
        cur = cur.apply(m);
    }
    assert!(!is_mated(&cur));
    assert_eq!(is_mate_modulo_checked(&cur), Some(false));
    // Current behaviour (the limitation): verify_sakui counts the
    // interposition defences as escapes and rejects the line. When
    // the alternative search learns modulo counting (Issue #55
    // (A)/(B)), the assertions below must flip to holds == true.
    let report = verify_sakui(&board, &claimed);
    assert!(report.line_valid);
    assert_eq!(report.defences.len(), 1);
    assert!(!report.defences[0].ok);
    assert_eq!(report.defences[0].unknown_alternatives, 0);
    assert!(report.attackers.iter().all(|a| a.ok));
    assert!(!report.holds);
}

#[test]
fn mudaai_pair_midline_minimal_counterexample() {
    // Minimised form of the known limitation above (P0 analysis,
    // Issue #55): greedy piece removal / relocation preserving the
    // full phenomenon reduces the originally found instance to four
    // pieces -- gote king 1a, bishop 3d, lance 3e, rook 2i, gote hand
    // pawn. The sente king is inessential and the lance tightens from
    // 3h to 3e; bishop, lance, rook and the king are all essential.
    // This test pins the minimal reproduction so the limitation has a
    // smallest permanent witness; the test above keeps the originally
    // found instance. Both must flip together when the alternative
    // search learns modulo counting (Issue #55 (A)/(B)).
    //
    // Defence accounting at ply 2 (9 legal defences): the claimed
    // 1a2a, plus 8 alternatives of which exactly 2 mate strictly --
    // 1a2b, and P*1b, whose capture 1i1b+ promotes and the dragon
    // covers 2a. The escapes are exactly the interpositions
    // P*1c..P*1h: each mates modulo via the long line asserted below
    // (the promoted bishop 3d1b+ covers 2b with its orthogonal step),
    // and after each capture the real defence 1a2a remains, so the
    // terminal mate-modulo shortcut cannot absorb the pair.
    let board = Board::from_sfen("8k/9/9/6B2/6L2/9/9/9/7R1 b p 1").unwrap();
    let claimed = usi_line("2i1i 1a2a 3d1b+");
    assert!(verify_line_modulo(&board, &claimed));
    for sq in ["1c", "1d", "1e", "1f", "1g", "1h"] {
        let long = usi_line(&format!("2i1i P*{sq} 1i{sq} 1a2a 3d1b+"));
        assert!(verify_line_modulo(&board, &long), "long line through P*{sq}");
        let (filtered, removed) = filter_pv(&board, &long);
        assert_eq!(removed, 1, "P*{sq} pair must be futile");
        assert_eq!(filtered, claimed, "P*{sq} line must filter to the claimed line");
    }
    let pos1 = board.apply(claimed[0]);
    let mut memo = HashMap::new();
    assert!(
        modulo_oracle::d_mates(&pos1, 2, &mut memo, 0),
        "every defence mates modulo within the nominal remaining length"
    );
    let mut cur = board.clone();
    for m in usi_line("2i1i P*1c 1i1c") {
        cur = cur.apply(m);
    }
    assert!(!is_mated(&cur));
    assert_eq!(is_mate_modulo_checked(&cur), Some(false));
    // Current behaviour (the limitation), with the exact accounting.
    let report = verify_sakui(&board, &claimed);
    assert!(report.line_valid);
    assert_eq!(report.defences.len(), 1);
    assert_eq!(report.defences[0].alternatives, 8);
    assert_eq!(report.defences[0].mating_alternatives, 2);
    assert_eq!(report.defences[0].unknown_alternatives, 0);
    assert!(!report.defences[0].ok);
    assert!(report.attackers.iter().all(|a| a.ok));
    assert!(!report.holds);
}

#[test]
fn mudaai_interposition_is_not_a_false_alternative() {
    // Review P2: the same composed mate in one, written with the futile
    // interposition P*1e / 1f1e, must not turn the longer 1d3b+ into a
    // tsumekawari. The alternative search uses the nominal (mudaai-filtered)
    // remaining length.
    let board = Board::from_sfen("6G1k/4S4/9/8B/9/8R/9/9/K8 b p 1").unwrap();
    let short = usi_line("1d2c+");
    let long = usi_line("1d2c+ P*1e 1f1e");
    let short_report = verify_sakui(&board, &short);
    let long_report = verify_sakui(&board, &long);
    assert!(short_report.holds, "short: {short_report:?}");
    assert!(long_report.holds, "long: {long_report:?}");
}
