//! REQ-008 stage 2-2 counterfactual runner: evaluate one
//! counterfactual operation (piece removal / relocation, hand
//! change, ply swap, play-earlier) on a composed line and print
//! the outcome as JSON.
//!
//! Usage:
//!   req008_cf --sfen <SFEN> --line "B*9d G*8e ..." --op <spec> \
//!       [--fast 2000000]
//!
//! Operation specs:
//!   remove:<sq>            e.g. remove:8e
//!   move:<sq>><sq>         e.g. move:5h>5i
//!   hand:<b|w>:<kind>=<n>  e.g. hand:b:gold=2 (kind: pawn / lance
//!                          / knight / silver / gold / bishop / rook)
//!   swap:<ply>,<ply>       e.g. swap:1,3
//!   earlier:<src>><dst>    e.g. earlier:3>1
//!
//! `--fast` is the per-alternative fast-prover node budget of
//! the budgeted verification used for the decider calls (the
//! decider pool is 64x, as in `AltBudgetPlan::uniform`).

use rust_tsume::board::{Board, Move, Square};
use rust_tsume::counterfactual::{evaluate_counterfactual, CfOp};
use rust_tsume::piece::{Color, HandKind};
use rust_tsume::sakui::AltBudgetPlan;

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
}

fn parse_sq(s: &str) -> Result<Square, String> {
    let b = s.as_bytes();
    if b.len() != 2 || !b[0].is_ascii_digit() || !(b'a'..=b'i').contains(&b[1]) {
        return Err(format!("bad square: {s}"));
    }
    let file = 9 - (b[0] - b'0') as i32;
    let rank = (b[1] - b'a') as i32;
    Ok((rank * 9 + file) as Square)
}

fn parse_op(spec: &str) -> Result<CfOp, String> {
    let (kind, rest) = spec
        .split_once(':')
        .ok_or_else(|| format!("bad op spec: {spec}"))?;
    match kind {
        "remove" => Ok(CfOp::RemovePiece {
            sq: parse_sq(rest)?,
        }),
        "move" => {
            let (from, to) = rest
                .split_once('>')
                .ok_or_else(|| format!("bad move spec: {spec}"))?;
            Ok(CfOp::MovePiece {
                from: parse_sq(from)?,
                to: parse_sq(to)?,
            })
        }
        "hand" => {
            let (color_kind, count) = rest
                .split_once('=')
                .ok_or_else(|| format!("bad hand spec: {spec}"))?;
            let (c, k) = color_kind
                .split_once(':')
                .ok_or_else(|| format!("bad hand spec: {spec}"))?;
            let color = match c {
                "b" => Color::Black,
                "w" => Color::White,
                _ => return Err(format!("bad colour in hand spec: {spec}")),
            };
            let kind = match k {
                "pawn" => HandKind::Pawn,
                "lance" => HandKind::Lance,
                "knight" => HandKind::Knight,
                "silver" => HandKind::Silver,
                "gold" => HandKind::Gold,
                "bishop" => HandKind::Bishop,
                "rook" => HandKind::Rook,
                _ => return Err(format!("bad kind in hand spec: {spec}")),
            };
            let count: u8 = count
                .parse()
                .map_err(|_| format!("bad count in hand spec: {spec}"))?;
            Ok(CfOp::SetHand { color, kind, count })
        }
        "swap" => {
            let (a, b) = rest
                .split_once(',')
                .ok_or_else(|| format!("bad swap spec: {spec}"))?;
            Ok(CfOp::SwapPlies {
                a: a.parse().map_err(|_| format!("bad swap spec: {spec}"))?,
                b: b.parse().map_err(|_| format!("bad swap spec: {spec}"))?,
            })
        }
        "earlier" => {
            let (src, dst) = rest
                .split_once('>')
                .ok_or_else(|| format!("bad earlier spec: {spec}"))?;
            Ok(CfOp::PlayEarlier {
                source_ply: src
                    .parse()
                    .map_err(|_| format!("bad earlier spec: {spec}"))?,
                target_ply: dst
                    .parse()
                    .map_err(|_| format!("bad earlier spec: {spec}"))?,
            })
        }
        _ => Err(format!("unknown op kind: {kind}")),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let sfen = arg_value(&args, "--sfen").expect("--sfen required");
    let line_str = arg_value(&args, "--line").expect("--line required");
    let op_spec = arg_value(&args, "--op").expect("--op required");
    let fast: u64 = arg_value(&args, "--fast")
        .and_then(|v| v.parse().ok())
        .unwrap_or(2_000_000);

    let board = Board::from_sfen(&sfen).expect("SFEN parse failed");
    let line: Vec<Move> = line_str
        .split_whitespace()
        .map(|t| Move::from_usi(t).unwrap_or_else(|| panic!("bad USI move: {t}")))
        .collect();
    let op = parse_op(&op_spec).expect("op parse failed");
    let plan = AltBudgetPlan::uniform(fast);
    let outcome = evaluate_counterfactual(&board, &line, &op, &plan);
    println!("{}", outcome.to_json());
}
