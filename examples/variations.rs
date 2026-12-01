use rust_tsume::board::{Board, Move};
use rust_tsume::movegen::legal_moves;
use rust_tsume::mudaai::filter_pv;
use rust_tsume::solver::{SolveResult, Solver};

fn line_str(pv: &[Move]) -> String {
    pv.iter().map(|m| m.to_usi()).collect::<Vec<_>>().join(" ")
}

fn main() {
    let sfen = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    let board = Board::from_sfen(sfen).unwrap();

    // After the composed first move 7e7b+, list every defence and solve.
    let first = Move::from_usi("7e7b+").unwrap();
    let after_first = board.apply(first);
    println!("== defences after 7e7b+ ==");
    for d in legal_moves(&after_first) {
        let pos = after_first.apply(d);
        let mut s = Solver::new(2_000_000);
        match s.solve(&pos, 9) {
            SolveResult::Mate { pv, .. } => {
                let (f, removed) = filter_pv(&pos, &pv);
                println!(
                    "{} -> strict {}: {} | modulo {}: {} ({} pairs removed)",
                    d.to_usi(),
                    pv.len(),
                    line_str(&pv),
                    f.len(),
                    line_str(&f),
                    removed
                );
            }
            other => println!("{} -> {:?}", d.to_usi(), other),
        }
    }

    // The trap first move 7e7c+: find a concrete escaping defence.
    let trap = Move::from_usi("7e7c+").unwrap();
    let after_trap = board.apply(trap);
    println!("== defences after 7e7c+ (trap) ==");
    for d in legal_moves(&after_trap) {
        let pos = after_trap.apply(d);
        let mut s = Solver::new(2_000_000);
        match s.solve(&pos, 7) {
            SolveResult::NoMateWithinDepth { .. } => {
                println!("{} -> ESCAPES (no mate within 7 plies)", d.to_usi());
            }
            SolveResult::Mate { pv, .. } => {
                println!("{} -> mate in {}: {}", d.to_usi(), pv.len(), line_str(&pv));
            }
            other => println!("{} -> {:?}", d.to_usi(), other),
        }
    }
}
