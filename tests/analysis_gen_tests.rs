//! REQ-008 stage 1 (generation): the position scan cross-checked
//! against the independent python-shogi replay of the pilot
//! (values transcribed from `req008_pilot/z123_walk.txt` and
//! `z010_walk.txt`), the line-relative interposition
//! classification, and full record generation on the pilot works.

use rust_tsume::analysis::BackingKind;
#[allow(deprecated)]
use rust_tsume::analysis_gen::generate_record;
use rust_tsume::analysis_gen::{
    classify_interposition_in_line, measure_defence_branches, scan_line, GenConfig,
    InterpositionClass, PlyScan,
};
use rust_tsume::board::{sq_to_usi, Board, Move};
use rust_tsume::piece::PieceKind;
use rust_tsume::sakui::{AltBudgetPlan, SakuiOutcome};

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

fn z123() -> (Board, Vec<Move>) {
    let b = Board::from_sfen("9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1").unwrap();
    (b, usi_line("B*9d G*8e G*5h 6g7g 7e7f 8e7f 8c8f+ 7f8f 5h6g"))
}

fn z010() -> (Board, Vec<Move>) {
    let b =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    (
        b,
        usi_line(
            "3h4g 4f4g 6i5h 4g4f 5g6e S*5g 6h5g 5f5g+ S*4g 5g4g 5h5e 4f5e 5i7g 7h7g R*5f 5e6e \
             8i7g 6e7e G*7f",
        ),
    )
}

/// One expected scan row, transcribed from the python-shogi walk:
/// (captured kind, gives check, [(checker square, kind)],
/// legal replies, mated after, hand_b, hand_w) with hands in
/// HandKind order (Pawn, Lance, Knight, Silver, Gold, Bishop,
/// Rook).
type Row = (
    Option<PieceKind>,
    bool,
    &'static [(&'static str, PieceKind)],
    usize,
    bool,
    [u8; 7],
    [u8; 7],
);

fn check_scan(scans: &[PlyScan], expected: &[Row]) {
    assert_eq!(scans.len(), expected.len());
    for (scan, row) in scans.iter().zip(expected.iter()) {
        let (cap, check, checkers, legal, mated, hb, hw) = row;
        assert_eq!(&scan.captured, cap, "ply {} captured", scan.ply);
        assert_eq!(scan.gives_check, *check, "ply {} gives_check", scan.ply);
        let got: Vec<(String, PieceKind)> = scan
            .checkers
            .iter()
            .map(|(sq, k)| (sq_to_usi(*sq), *k))
            .collect();
        let want: Vec<(String, PieceKind)> =
            checkers.iter().map(|(s, k)| (s.to_string(), *k)).collect();
        assert_eq!(got, want, "ply {} checkers", scan.ply);
        assert_eq!(scan.legal_replies, *legal, "ply {} legal_replies", scan.ply);
        assert_eq!(scan.mated_after, *mated, "ply {} mated_after", scan.ply);
        assert_eq!(scan.hand_after[0], *hb, "ply {} hand_b", scan.ply);
        assert_eq!(scan.hand_after[1], *hw, "ply {} hand_w", scan.ply);
    }
}

#[test]
fn scan_matches_independent_replay_z123() {
    use PieceKind::*;
    let (b, line) = z123();
    let scans = scan_line(&b, &line);
    let w0 = [14, 3, 1, 4, 3, 0, 0];
    let w1 = [14, 3, 1, 4, 2, 0, 0];
    let expected: Vec<Row> = vec![
        (
            None,
            true,
            &[("9d", Bishop)],
            14,
            false,
            [0, 0, 0, 0, 1, 0, 0],
            w0,
        ),
        (None, false, &[], 114, false, [0, 0, 0, 0, 1, 0, 0], w1),
        (None, true, &[("5h", Gold)], 3, false, [0; 7], w1),
        (None, false, &[], 52, false, [0; 7], w1),
        (None, true, &[("7f", Horse)], 2, false, [0; 7], w1),
        (
            Some(Horse),
            false,
            &[],
            46,
            false,
            [0; 7],
            [14, 3, 1, 4, 2, 1, 0],
        ),
        (
            None,
            true,
            &[("8f", Dragon)],
            2,
            false,
            [0; 7],
            [14, 3, 1, 4, 2, 1, 0],
        ),
        (
            Some(Dragon),
            false,
            &[],
            21,
            false,
            [0; 7],
            [14, 3, 1, 4, 2, 1, 1],
        ),
        (
            None,
            true,
            &[("6g", Gold)],
            0,
            true,
            [0; 7],
            [14, 3, 1, 4, 2, 1, 1],
        ),
    ];
    check_scan(&scans, &expected);
}

#[test]
fn scan_matches_independent_replay_z010() {
    use PieceKind::*;
    let (b, line) = z010();
    let scans = scan_line(&b, &line);
    let expected: Vec<Row> = vec![
        (
            None,
            true,
            &[("4g", Gold)],
            1,
            false,
            [0; 7],
            [17, 0, 1, 1, 2, 0, 0],
        ),
        (
            Some(Gold),
            false,
            &[],
            33,
            false,
            [0; 7],
            [17, 0, 1, 1, 3, 0, 0],
        ),
        (
            None,
            true,
            &[("5h", Dragon)],
            1,
            false,
            [0; 7],
            [17, 0, 1, 1, 3, 0, 0],
        ),
        (None, false, &[], 38, false, [0; 7], [17, 0, 1, 1, 3, 0, 0]),
        (
            None,
            true,
            &[("6h", Bishop)],
            6,
            false,
            [0; 7],
            [17, 0, 1, 1, 3, 0, 0],
        ),
        (None, false, &[], 43, false, [0; 7], [17, 0, 1, 0, 3, 0, 0]),
        (
            Some(Silver),
            true,
            &[("5g", Bishop)],
            2,
            false,
            [0, 0, 0, 1, 0, 0, 0],
            [17, 0, 1, 0, 3, 0, 0],
        ),
        (
            Some(Bishop),
            false,
            &[],
            109,
            false,
            [0, 0, 0, 1, 0, 0, 0],
            [17, 0, 1, 0, 3, 1, 0],
        ),
        (
            None,
            true,
            &[("4g", Silver)],
            1,
            false,
            [0; 7],
            [17, 0, 1, 0, 3, 1, 0],
        ),
        (
            Some(Silver),
            false,
            &[],
            46,
            false,
            [0; 7],
            [17, 0, 1, 1, 3, 1, 0],
        ),
        (
            Some(Dragon),
            true,
            &[("5e", Dragon)],
            1,
            false,
            [0, 0, 0, 0, 0, 0, 1],
            [17, 0, 1, 1, 3, 1, 0],
        ),
        (
            Some(Dragon),
            false,
            &[],
            101,
            false,
            [0, 0, 0, 0, 0, 0, 1],
            [17, 0, 1, 1, 3, 1, 1],
        ),
        (
            None,
            true,
            &[("7g", Horse)],
            9,
            false,
            [0, 0, 0, 0, 0, 0, 1],
            [17, 0, 1, 1, 3, 1, 1],
        ),
        (
            Some(Horse),
            false,
            &[],
            94,
            false,
            [0, 0, 0, 0, 0, 0, 1],
            [17, 0, 1, 1, 3, 2, 1],
        ),
        (
            None,
            true,
            &[("5f", Rook)],
            1,
            false,
            [0; 7],
            [17, 0, 1, 1, 3, 2, 1],
        ),
        (
            Some(Knight),
            false,
            &[],
            38,
            false,
            [0; 7],
            [17, 0, 2, 1, 3, 2, 1],
        ),
        (
            Some(Gold),
            true,
            &[("7g", Knight)],
            1,
            false,
            [0, 0, 0, 0, 1, 0, 0],
            [17, 0, 2, 1, 3, 2, 1],
        ),
        (
            Some(Silver),
            false,
            &[],
            103,
            false,
            [0, 0, 0, 0, 1, 0, 0],
            [17, 0, 2, 2, 3, 2, 1],
        ),
        (
            None,
            true,
            &[("7f", Gold)],
            0,
            true,
            [0; 7],
            [17, 0, 2, 2, 3, 2, 1],
        ),
    ];
    check_scan(&scans, &expected);
}

#[test]
fn interposition_classification_line_relative() {
    // z123's gold interposition is never captured by the
    // attacker: the pair never forms, so it is meaningful.
    let (b, line) = z123();
    let scans = scan_line(&b, &line);
    assert_eq!(
        classify_interposition_in_line(&b, &line, &scans, 2),
        InterpositionClass::Meaningful
    );
    // z010's silver interposition is captured at once, but
    // removing the pair breaks the line: meaningful.
    let (b, line) = z010();
    let scans = scan_line(&b, &line);
    assert_eq!(
        classify_interposition_in_line(&b, &line, &scans, 6),
        InterpositionClass::Meaningful
    );
    // z076's allowing PV: the pawn interposition at ply 4 is
    // captured at ply 5 and the pair collapses (the filtered
    // line is the 3-ply mate): futile.
    let b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let line = usi_line("7e7b+ 6d5d 7f5f P*8g 9h8g");
    let scans = scan_line(&b, &line);
    assert_eq!(
        classify_interposition_in_line(&b, &line, &scans, 4),
        InterpositionClass::Futile
    );
}

#[allow(deprecated)]
#[test]
fn generation_z123_matches_pilot() {
    let (b, line) = z123();
    let (record, details) = generate_record(
        &b,
        &line,
        "z123",
        &AltBudgetPlan::uniform(1_000_000),
        &GenConfig::default(),
    );
    record.validate().expect("generated record must validate");
    assert_eq!(record.outcome, SakuiOutcome::Complete);
    // Fact layer: unique attacker moves, the gold interposition
    // meaningful and longest (10 equal-length variations, all
    // stored), R-D1 also at plies 4/6/8 by the mechanical rule.
    let codes: Vec<Vec<&str>> = record
        .plies
        .iter()
        .map(|p| p.facts.codes.iter().map(|c| c.as_str()).collect())
        .collect();
    assert_eq!(codes[0], vec!["R-A1"]);
    assert_eq!(codes[1], vec!["R-D4", "R-D1"]);
    assert_eq!(record.plies[1].facts.equal_length_variations, Some(10));
    assert_eq!(record.plies[1].facts.variations.len(), 10);
    assert_eq!(codes[3], vec!["R-D2", "R-D1"]);
    assert_eq!(codes[5], vec!["R-D2", "R-D1"]);
    assert_eq!(codes[7], vec!["R-D2", "R-D1"]);
    // Interpretation layer: the pilot's names, ply by ply.
    let names: Vec<Vec<&str>> = record
        .plies
        .iter()
        .map(|p| p.interpretation.iter().map(|i| i.name.as_str()).collect())
        .collect();
    assert_eq!(
        names,
        vec![
            vec!["遠隔王手"],
            vec!["中合"],
            vec!["詰め駒の事前配置"],
            vec![],
            vec!["進出王手"],
            vec!["合駒の捕獲"],
            vec!["成り込み王手"],
            vec!["合駒の捕獲"],
            vec!["詰め手"],
        ]
    );
    // Causal claims: the pilot's four, all decider-backed.
    assert_eq!(details.verified_claims, 4);
    assert_eq!(details.candidate_claims, 0);
    assert!(record
        .causal_claims
        .iter()
        .all(|c| c.backing == BackingKind::DeciderComplete));
}

#[allow(deprecated)]
#[test]
fn generation_z010_names_and_claims() {
    // Zero alternative budget: the scan, the classification and
    // the scan-fact extractions are budget-independent; the
    // record stays honestly Unknown with undecided plies listed.
    let (b, line) = z010();
    let (record, details) = generate_record(
        &b,
        &line,
        "z010",
        &AltBudgetPlan::uniform(0),
        &GenConfig::default(),
    );
    record.validate().expect("generated record must validate");
    assert_eq!(record.outcome, SakuiOutcome::Unknown);
    assert!(!record.undecided.is_empty());
    let names: Vec<Vec<&str>> = record
        .plies
        .iter()
        .map(|p| p.interpretation.iter().map(|i| i.name.as_str()).collect())
        .collect();
    assert_eq!(
        names,
        vec![
            vec!["寄せの王手"],
            vec![],
            vec!["寄せの王手"],
            vec![],
            vec!["開き王手"],
            vec!["中合"],
            vec!["合駒取り"],
            vec!["捕獲と成り"],
            vec!["取った駒の再投入"],
            vec![],
            vec!["大駒交換の王手"],
            vec![],
            vec!["進出王手"],
            vec!["捕獲"],
            vec!["取った駒の再投入"],
            vec![],
            vec!["跳ねの王手"],
            vec![],
            vec!["取った駒の再投入"],
        ]
    );
    // The silver interposition is classified meaningful even
    // with no alternative budget (line-relative criterion).
    assert!(record.plies[5].facts.codes.contains(&"R-D4".to_string()));
    // The unique-defence skeleton is the one verified claim.
    assert_eq!(details.verified_claims, 1);
    let skeleton = &record.causal_claims[0];
    assert_eq!(skeleton.backing, BackingKind::FullEnumeration);
    assert_eq!(skeleton.plies, vec![2, 4, 10, 12, 16, 18]);
    // The three capture -> re-drop chains are candidates.
    let chains: Vec<&Vec<usize>> = record
        .causal_claims
        .iter()
        .filter(|c| c.backing == BackingKind::ScanFact)
        .map(|c| &c.plies)
        .collect();
    assert!(chains.contains(&&vec![7, 9]));
    assert!(chains.contains(&&vec![11, 15]));
    assert!(chains.contains(&&vec![17, 19]));
}

/// z010 ply 14: every alternative defence mates, and the exact
/// composed-nominal measurement must see through two effects
/// that defeated the solver-PV measurement at stage 1:
/// (1) the interpositions P*6f / N*6f / R*6f, whose capture pair
/// collapses in the composed line, so the returned PV failed
/// the composed filter check and the branches stayed unmeasured
/// at any node limit; (2) S*6f / G*6f / B*6f, where the solver's
/// PV mates with the captured piece (nominal 4) while the
/// attacker can instead mate with the rook drop R*5f, which
/// needs no captured piece, so the pair collapses and the exact
/// composed value is 2. The chosen defence (capturing the gold)
/// is the unique longest at 6, so equal_length must be Some(0).
#[test]
fn z010_ply14_branch_totals_are_exact_composed_values() {
    let (board, line) = z010();
    // Position before ply 13 (the attacker move preceding the
    // ply-14 defence).
    let mut pos = board;
    for mv in &line[..12] {
        pos = pos.apply(*mv);
    }
    let (detail, _pvs) = measure_defence_branches(&pos, &line[12..], 4_000_000, 6);
    assert_eq!(detail.chosen_total, 6);
    assert_eq!(detail.branches.len(), 8);
    for branch in &detail.branches {
        assert_eq!(branch.outcome, "mate", "branch {}", branch.alternative);
        assert_eq!(
            branch.total,
            Some(2),
            "branch {} must resist exactly 2 nominal plies",
            branch.alternative
        );
        // These branches are small enough for the exact
        // enumeration (stage 2-1 method recording).
        assert_eq!(branch.method, "exact", "branch {}", branch.alternative);
    }
    assert_eq!(detail.equal_length, Some(0));
}

#[allow(deprecated)]
#[test]
fn generation_z123_records_pilot_discrepancies() {
    // Stage 2-1 regression: the pilot's five fast-prover
    // misreads on z123 (the interposition drops at ply 2 and the
    // king capture 6g5h at ply 4, all read "no mate" by the fast
    // prover alone and proved mate by the decider) must be
    // recorded automatically, in the details and in the record.
    let (b, line) = z123();
    let (record, details) = generate_record(
        &b,
        &line,
        "z123",
        &AltBudgetPlan::uniform(2_000_000),
        &GenConfig::default(),
    );
    record.validate().expect("generated record must validate");
    let got: Vec<(usize, String, &'static str, &'static str)> = details
        .discrepancies
        .iter()
        .map(|(ply, d)| (*ply, d.mv.to_usi(), d.fast.as_str(), d.decider.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            (2, "P*8e".to_string(), "no", "yes"),
            (2, "L*8e".to_string(), "no", "yes"),
            (2, "N*8e".to_string(), "no", "yes"),
            (2, "S*8e".to_string(), "no", "yes"),
            (4, "6g5h".to_string(), "no", "yes"),
        ]
    );
    // The record carries the same entries inside the ply
    // alternative summaries.
    let in_record: Vec<(usize, String)> = record
        .plies
        .iter()
        .flat_map(|p| {
            p.facts
                .alt
                .as_ref()
                .map(|a| {
                    a.discrepancies
                        .iter()
                        .map(|d| (p.facts.ply, d.alternative.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(
        in_record,
        vec![
            (2, "P*8e".to_string()),
            (2, "L*8e".to_string()),
            (2, "N*8e".to_string()),
            (2, "S*8e".to_string()),
            (4, "6g5h".to_string()),
        ]
    );
}
