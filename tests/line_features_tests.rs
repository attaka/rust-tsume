use rust_tsume::board::Board;
use rust_tsume::features::{line_features, Theme};

fn line(s: &str) -> Vec<rust_tsume::board::Move> {
    s.split_whitespace()
        .map(|t| rust_tsume::board::Move::from_usi(t).unwrap())
        .collect()
}

#[test]
fn mate_in_one_features() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let f = line_features(&board, &line("G*5b"), 2_000_000);
    assert_eq!(f.plies, 1);
    assert_eq!(f.attacker_moves, 1);
    assert_eq!(f.drops, 1);
    assert_eq!(f.promotions, 0);
    assert_eq!(f.sacrifices, 0);
    assert!(!f.surplus);
    let themes = f.themes();
    assert!(themes.contains(&Theme::Drop));
    assert!(!themes.contains(&Theme::Sacrifice));
}

#[test]
fn ambiguous_position_reports_mating_alternatives() {
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    let f = line_features(&board, &line("G*1b"), 2_000_000);
    assert!(f.mating_alternatives >= 1, "features: {f:?}");
    assert!(f.themes().contains(&Theme::NonUnique));
}

#[test]
fn full_line_counts_are_consistent() {
    let board = Board::from_sfen("6G1k/4S4/9/8B/9/8R/9/9/K8 b p 1").unwrap();
    let f = line_features(&board, &line("1d2c+ P*1e 1f1e"), 2_000_000);
    assert_eq!(f.plies, 3);
    assert_eq!(f.attacker_moves, 2);
    assert!(f.captures <= f.attacker_moves);
    assert!(f.drops <= f.attacker_moves);
    assert!(f.sacrifices <= f.attacker_moves);
}
