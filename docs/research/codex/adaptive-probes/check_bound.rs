// Evaluator input is the measured strict upper bound and the starting SFEN.
// This program does not call the experimental engine.
use rust_tsume::board::{Board, Move};
use rust_tsume::movegen::checking_moves;
use rust_tsume::proof::{build_proof_for_controlled, check_proof, proof_plies, Proof};
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let bound = args.next().expect("bound").parse().expect("integer plies");
    let board = Board::from_sfen(&args.next().expect("SFEN")).expect("valid SFEN");
    // Optional hint from a solver replay. Restrict only the attacker's
    // first choice. The child builder still covers every legal defence.
    let first = args.next().map(|s| Move::from_usi(&s).expect("USI move"));
    let (start, remaining) = match first {
        Some(mv) => {
            assert!(bound > 0 && checking_moves(&board).contains(&mv));
            (board.apply(mv), bound - 1)
        }
        None => (board.clone(), bound),
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let result =
        build_proof_for_controlled(&start, board.turn, remaining, 250_000, None, Some(deadline));
    match result.proof {
        Some(child) => {
            let proof = match first {
                Some(mv) => Proof::Attack {
                    mv,
                    child: Box::new(child),
                },
                None => child,
            };
            assert!(check_proof(&board, &proof));
            assert!(proof_plies(&proof) <= bound);
            println!(
                "accepted bound={} nodes={}",
                proof_plies(&proof),
                result.nodes_used
            );
        }
        None => println!(
            "unverified nodes={} stop={:?}",
            result.nodes_used, result.stop_reason
        ),
    }
}
