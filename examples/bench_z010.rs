use rust_tsume::board::Board;
use rust_tsume::solver::{SolveResult, Solver};
use std::time::Instant;
fn main() {
    let board =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let t = Instant::now();
    let mut s = Solver::new(100_000_000);
    match s.solve(&board, 19) {
        SolveResult::Mate {
            plies: p,
            pv,
            nodes,
        } => println!(
            "z010 excl: MATE {p} nodes={nodes} {:?}ms pv={}",
            t.elapsed().as_millis(),
            pv.iter().map(|m| m.to_usi()).collect::<Vec<_>>().join(" ")
        ),
        SolveResult::NoMateWithinDepth { nodes } => println!(
            "z010 excl: nomate nodes={nodes} {:?}ms",
            t.elapsed().as_millis()
        ),
        SolveResult::Unknown { nodes } => println!(
            "z010 excl: unknown nodes={nodes} {:?}ms",
            t.elapsed().as_millis()
        ),
    }
}
