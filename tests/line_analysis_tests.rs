use rust_tsume::board::{Board, Move};
use rust_tsume::sakui::{analyze_line, Verdict};

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

#[test]
fn rejected_alternatives_are_explained_as_no() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let line = usi_line("G*5b");
    let analysis = analyze_line(&board, &line, 2_000_000);
    assert!(analysis.line_valid);
    assert_eq!(analysis.plies.len(), 1);
    assert!(analysis.plies[0].attacker);
    assert!(!analysis.plies[0].alternatives.is_empty());
    assert!(
        analysis.plies[0]
            .alternatives
            .iter()
            .all(|a| a.verdict != Verdict::Yes),
        "unexpected mating alternative: {:?}",
        analysis.plies[0].alternatives
    );
}

#[test]
fn ambiguous_first_move_is_visible_as_yes() {
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let analysis = analyze_line(&board, &usi_line("G*1b"), 2_000_000);
    assert!(analysis.line_valid);
    let yes: Vec<_> = analysis.plies[0]
        .alternatives
        .iter()
        .filter(|a| a.verdict == Verdict::Yes)
        .map(|a| a.mv.to_usi())
        .collect();
    assert_eq!(yes, vec!["G*2b".to_string()]);
}

#[test]
fn mudaai_appendix_does_not_make_the_longer_line_a_yes_alternative() {
    let board = Board::from_sfen("6G1k/4S4/9/8B/9/8R/9/9/K8 b p 1").unwrap();
    let analysis = analyze_line(&board, &usi_line("1d2c+ P*1e 1f1e"), 2_000_000);
    assert!(analysis.line_valid);
    let alt = analysis.plies[0]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "1d3b+")
        .expect("1d3b+ is a checking alternative");
    assert_ne!(alt.verdict, Verdict::Yes);
}

#[test]
fn renders_natural_language_and_marks_non_uniqueness() {
    use rust_tsume::sakui::render_analysis;
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let analysis = analyze_line(&board, &usi_line("G*1b"), 2_000_000);
    let text = render_analysis(&analysis);
    assert!(text.contains("ply 1 (attacker)"), "text: {text}");
    assert!(text.contains("alt G*2b"), "text: {text}");
    assert!(text.contains("non-unique"), "text: {text}");
}

#[test]
fn ambiguous_alternative_reports_continuation_length() {
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let analysis = analyze_line(&board, &usi_line("G*1b"), 2_000_000);
    let alt = analysis.plies[0]
        .alternatives
        .iter()
        .find(|a| a.mv.to_usi() == "G*2b")
        .expect("G*2b alternative");
    assert_eq!(alt.verdict, Verdict::Yes);
    assert_eq!(alt.mate_in, Some(0), "the alternative move mates directly");
}

#[test]
fn equal_length_variations_compare_continuation_lengths() {
    use rust_tsume::sakui::{
        equal_length_variations, AlternativeVerdict, LineAnalysis, PlyAnalysis,
    };
    let chosen = Move::from_usi("P*1e").unwrap();
    let same = Move::from_usi("P*2e").unwrap();
    let longer = Move::from_usi("P*3e").unwrap();
    let analysis = LineAnalysis {
        line_valid: true,
        plies: vec![PlyAnalysis {
            ply: 2,
            attacker: false,
            chosen,
            chosen_mate_in: Some(2),
            alternatives: vec![
                AlternativeVerdict {
                    mv: same,
                    verdict: Verdict::Yes,
                    mate_in: Some(2),
                },
                AlternativeVerdict {
                    mv: longer,
                    verdict: Verdict::Yes,
                    mate_in: Some(4),
                },
            ],
        }],
    };
    assert_eq!(equal_length_variations(&analysis), vec![(2, same)]);
}
