use rust_tsume::board::Board;
use rust_tsume::sakui::{derive_root_mating_moves, Verdict};

const MATE_IN_ONE: &str = "4k4/9/4P4/9/9/9/9/9/4K4 b G 1";

#[test]
fn unique_first_move_is_reported_as_unique() {
    let board = Board::from_sfen(MATE_IN_ONE).expect("sfen");
    let derivation = derive_root_mating_moves(&board, 1, 2_000_000);
    assert_eq!(derivation.mates.len(), 1, "mates: {:?}", derivation.mates);
    assert!(derivation.unknown.is_empty());
    assert!(derivation.is_unique());
    let yes: Vec<_> = derivation
        .candidates
        .iter()
        .filter(|c| c.verdict == Verdict::Yes)
        .collect();
    assert_eq!(yes.len(), 1, "candidates: {:?}", derivation.candidates);
    assert_eq!(yes[0].mv.to_usi(), "G*5b");
}

#[test]
fn two_mating_first_moves_are_reported_as_ambiguous() {
    // White king on 1a; black pawns on 1c/2c defend the two gold drops.
    // G*1b and G*2b both mate, so the first move is not unique.
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").expect("sfen");
    let derivation = derive_root_mating_moves(&board, 1, 2_000_000);
    let mut mates: Vec<String> = derivation.mates.iter().map(|m| m.to_usi()).collect();
    mates.sort();
    assert_eq!(mates, vec!["G*1b".to_string(), "G*2b".to_string()]);
    assert!(!derivation.is_unique());
}
