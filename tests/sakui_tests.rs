use rust_tsume::board::{Board, Move};
use rust_tsume::kif::sakui_line_from_kif;
use rust_tsume::sakui::{verify_sakui, verify_sakui_with_budget};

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
