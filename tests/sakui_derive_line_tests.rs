use rust_tsume::board::Board;
use rust_tsume::derive::{derive_sakui, SakuiOutcome};
use rust_tsume::sakui::{DefenderUniqueness, Verdict};

#[test]
fn derives_a_unique_mate_in_one() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    match derive_sakui(&board, 100_000, 2_000_000) {
        SakuiOutcome::Derived(d) => {
            assert!(d.unique, "expected a unique derivation: {d:?}");
            assert_eq!(d.line.len(), 1);
            assert!(d.report.holds);
            assert!(d.analysis.line_valid);
            assert!(!d.flags.tsumekawari);
            assert_eq!(
                d.flags.defender_uniqueness,
                DefenderUniqueness::Unique,
                "a mate in 1 has no defender ply, so uniqueness is vacuous but proven: {d:?}"
            );
            assert!(d.flags.strict_unique);
            assert!(!d.flags.surplus);
        }
        other => panic!("expected Derived, got {other:?}"),
    }
}

#[test]
fn reports_an_ambiguous_sakui() {
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    match derive_sakui(&board, 100_000, 2_000_000) {
        SakuiOutcome::Derived(d) => {
            assert!(!d.unique, "G*1b and G*2b both mate: {d:?}");
            assert!(d.flags.tsumekawari);
            assert!(!d.flags.strict_unique);
            assert!(
                d.analysis.plies[0]
                    .alternatives
                    .iter()
                    .any(|a| a.verdict == Verdict::Yes),
                "ambiguous alternative must be visible as Yes"
            );
        }
        other => panic!("expected Derived, got {other:?}"),
    }
}

#[test]
fn nomate_is_reported() {
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    assert!(matches!(
        derive_sakui(&board, 100_000, 2_000_000),
        SakuiOutcome::NoMate
    ));
}

#[test]
fn surplus_hand_is_classified() {
    // G*5b mates but one gold remains in hand -> 駒余り.
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b 2G 1").unwrap();
    match derive_sakui(&board, 100_000, 2_000_000) {
        SakuiOutcome::Derived(d) => {
            assert!(d.flags.surplus, "expected a surplus hand: {d:?}");
        }
        other => panic!("expected Derived, got {other:?}"),
    }
}
