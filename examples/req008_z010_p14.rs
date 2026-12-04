//! REQ-008 z010 final-form measurement: exact branch totals for
//! every alternative defence at ply 14 of z010's sakui line.
//!
//! Two values are computed by exhaustive enumeration with rt's
//! own move generation (no search heuristics):
//! - `raw_total`: forced-mate depth in raw plies from the defence
//!   ply (attacker minimises, defender maximises), capped at 6.
//! - `nominal_total`: the same min-max, but with the cost of a
//!   completed path defined as the nominal (modulo) length of
//!   the composed line, `filter_pv(line).len() - 13`, matching
//!   the definition `analysis_gen::measure_defence_branches`
//!   uses for `chosen_total` and for the branches it can verify.
//!   The two differ exactly when an interposition pair collapses
//!   (a futile interposition counts 0 nominal plies).
//!
//! Usage:
//!   req008_z010_p14 --sfen <SFEN> --line "<USI moves>"
//!       [--ply 14] [--cap 5]
//!
//! `--ply` selects the (even, defender) ply whose alternatives
//! are measured; `--cap` is the raw-ply budget from the defence
//! ply for the enumeration.

use rust_tsume::board::{Board, Move};
use rust_tsume::movegen::{checking_moves, evasion_moves, is_mated};
use rust_tsume::mudaai::{filter_pv, verify_line_modulo};

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
}

/// Cost of a completed branch path: maps (root, prefix, path) to
/// the path's total under one counting convention.
type PathCost<'a> = dyn Fn(&Board, &[Move], &[Move]) -> usize + 'a;

fn all_evasions(board: &Board) -> Vec<Move> {
    let (real, inters) = evasion_moves(board);
    real.into_iter().chain(inters).collect()
}

/// Nominal cost of a completed branch path (moves starting at
/// the defence ply, ending in mate), composed onto the prefix
/// of the sakui line up to and including the attacker move that
/// precedes the defence ply.
fn nominal_cost(root: &Board, prefix: &[Move], path: &[Move]) -> usize {
    let mut full: Vec<Move> = prefix.to_vec();
    full.extend(path.iter().copied());
    assert!(
        verify_line_modulo(root, &full),
        "composed line must modulo-verify"
    );
    let (filtered, _) = filter_pv(root, &full);
    filtered.len() - prefix.len()
}

/// Min-max over the branch subtree. `cost` maps a completed
/// path (from the defence ply) to its total. At attacker nodes
/// the attacker minimises, at defender nodes the defender
/// maximises. `budget` is the raw plies still allowed from the
/// defence ply. Returns (value, witness path).
fn minmax(
    root: &Board,
    prefix: &[Move],
    pos: &Board,
    path: &mut Vec<Move>,
    budget: usize,
    cost: &PathCost<'_>,
) -> Option<(usize, Vec<Move>)> {
    // Attacker to move at `pos`.
    if budget == 0 {
        return None;
    }
    let mut best: Option<(usize, Vec<Move>)> = None;
    for c in checking_moves(pos) {
        let next = pos.apply(c);
        path.push(c);
        let cand = if is_mated(&next) {
            Some((cost(root, prefix, path), path.clone()))
        } else if budget >= 3 {
            // Defender node: every evasion must still mate.
            let replies = all_evasions(&next);
            if replies.is_empty() {
                Some((cost(root, prefix, path), path.clone()))
            } else {
                let mut worst: Option<(usize, Vec<Move>)> = None;
                let mut ok = true;
                for r in replies {
                    let pos3 = next.apply(r);
                    path.push(r);
                    match minmax(root, prefix, &pos3, path, budget - 2, cost) {
                        Some((v, w)) => {
                            if worst.as_ref().is_none_or(|(wv, _)| v > *wv) {
                                worst = Some((v, w));
                            }
                        }
                        None => {
                            ok = false;
                            path.pop();
                            break;
                        }
                    }
                    path.pop();
                }
                if ok {
                    worst
                } else {
                    None
                }
            }
        } else {
            None
        };
        path.pop();
        if let Some((v, w)) = cand {
            if best.as_ref().is_none_or(|(bv, _)| v < *bv) {
                best = Some((v, w));
            }
        }
    }
    best
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let sfen = arg_value(&args, "--sfen").expect("--sfen required");
    let line_str = arg_value(&args, "--line").expect("--line required");
    let board = Board::from_sfen(&sfen).expect("SFEN must parse");
    let line: Vec<Move> = line_str
        .split_whitespace()
        .map(|t| Move::from_usi(t).unwrap_or_else(|| panic!("bad USI move: {t}")))
        .collect();
    let ply: usize = arg_value(&args, "--ply")
        .map(|v| v.parse().expect("--ply must be a number"))
        .unwrap_or(14);
    let cap: usize = arg_value(&args, "--cap")
        .map(|v| v.parse().expect("--cap must be a number"))
        .unwrap_or(5);
    assert!(line.len() >= ply, "line must reach the requested ply");

    let mut attacker_pos = board.clone();
    for mv in &line[..ply - 2] {
        attacker_pos = attacker_pos.apply(*mv);
    }
    let def_pos = attacker_pos.apply(line[ply - 2]);
    let chosen = line[ply - 1];
    let prefix: Vec<Move> = line[..ply - 1].to_vec();

    let (real, inters) = evasion_moves(&def_pos);
    let mut alternatives: Vec<Move> = real.into_iter().chain(inters).collect();
    alternatives.sort_by_key(|m| m.to_usi());

    let raw_cost = |_: &Board, _: &[Move], path: &[Move]| path.len();
    let nom_cost = |root: &Board, prefix: &[Move], path: &[Move]| nominal_cost(root, prefix, path);

    println!(
        "{{\"ply\": {}, \"chosen\": \"{}\", \"branches\": [",
        ply,
        chosen.to_usi()
    );
    let mut first = true;
    for a in alternatives {
        let child = def_pos.apply(a);
        let mut path = vec![a];
        let raw = minmax(&board, &prefix, &child, &mut path, cap, &raw_cost);
        let mut path2 = vec![a];
        let nom = minmax(&board, &prefix, &child, &mut path2, cap, &nom_cost);
        let fmt = |r: &Option<(usize, Vec<Move>)>| -> (String, String) {
            match r {
                Some((v, w)) => (
                    v.to_string(),
                    w.iter()
                        .skip(1)
                        .map(|m| m.to_usi())
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                None => ("null".to_string(), String::new()),
            }
        };
        let (raw_v, raw_w) = fmt(&raw);
        let (nom_v, nom_w) = fmt(&nom);
        if !first {
            println!(",");
        }
        first = false;
        print!(
            "  {{\"alternative\": \"{}\", \"raw_total\": {}, \"nominal_total\": {}, \"raw_witness_after\": \"{}\", \"nominal_witness_after\": \"{}\"}}",
            a.to_usi(), raw_v, nom_v, raw_w, nom_w
        );
    }
    println!("\n]}}");
}
