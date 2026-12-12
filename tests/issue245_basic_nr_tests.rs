//! Issue #245 item 1: basic-model `(n, r)` representative of the default
//! ordinary solve (all moves count one ply, no futile-pair exclusion).
//!
//! Both positions have several replies with the *same* `n`; the tests pin
//! which reply the representative must choose:
//! - defender maximizes `(n, r)` and prefers no surplus (`r = 1`),
//! - attacker minimizes `(n, r)` and prefers surplus (`r = 0`).

use rust_tsume::board::{Board, Move};
use rust_tsume::derive::{derive_basic_nr, BasicNrOutcome};
use rust_tsume::proof::MateValue;
use rust_tsume::solver::verify_pv;

fn mv(usi: &str) -> Move {
    Move::from_usi(usi).expect("valid USI move")
}

#[test]
fn basic_nr_defender_representative_prefers_no_surplus() {
    // After 4b3c+ the defender has two 3-ply defences. The representative
    // must be 1a1b (attacker hand empty at mate, r = 1), not 2a2b (r = 0).
    let board = Board::from_sfen("7pk/5B3/9/7R1/9/9/9/9/9 b - 1").unwrap();
    match derive_basic_nr(&board, 20_000, 20_000) {
        BasicNrOutcome::Mate(line) => {
            assert!(line.value_refined, "refinement must complete: {line:?}");
            assert_eq!(
                line.value,
                MateValue {
                    plies: 3,
                    no_surplus: true,
                }
            );
            assert_eq!(line.plies, 3);
            assert_eq!(line.pv[0], mv("4b3c+"));
            assert_eq!(line.pv[1], mv("1a1b"));
            assert!(verify_pv(&board, &line.pv));
        }
        other => panic!("expected basic-model mate, got {other:?}"),
    }
}

#[test]
fn basic_nr_attacker_representative_prefers_surplus() {
    // Two 1-ply mates: 2c2a+ captures a pawn (r = 0) and beats the
    // hand-empty 2c1c+ (r = 1) under the basic model.
    let board = Board::from_sfen("6Gpk/9/7R1/9/9/9/9/9/9 b - 1").unwrap();
    match derive_basic_nr(&board, 20_000, 20_000) {
        BasicNrOutcome::Mate(line) => {
            assert!(line.value_refined, "refinement must complete: {line:?}");
            assert_eq!(
                line.value,
                MateValue {
                    plies: 1,
                    no_surplus: false,
                }
            );
            assert_eq!(line.pv, vec![mv("2c2a+")]);
            assert!(verify_pv(&board, &line.pv));
        }
        other => panic!("expected basic-model mate, got {other:?}"),
    }
}
