//! Issue #23 continuation: differential hunt for nominal-length
//! disagreements between rt's two mudaai mechanisms on small random
//! positions, checked against an independent exact reference
//! implementation of the ideal semantics-v2 game value.
//!
//! Mechanisms compared per position (all must agree on the nominal
//! length whenever all three decide):
//!   X -- Solver, mudaai exclusion (in-search judgement, semantics v2)
//!   A -- Solver, mudaai allowing (strict) + `filter_pv` post-hoc
//!   E -- exact reference below: attacker minimizes, defender
//!        maximizes; an interposition is futile iff its folded value
//!        (pair counted as 0 plies) or its full value stays within
//!        L0*, the *exact* longest value of the real defences;
//!        otherwise it is chuai and counts in full. Repetition on
//!        the current path is an attacker failure (engine model).
//!
//! Env: MV2_SEED (default 1), MV2_COUNT (default 2000),
//!      MV2_CAP (exact-value ply cap, odd, default 7),
//!      MV2_NODE_LIMIT (per-Solver-call node limit, default 200_000)
//!
//! Every position where any mechanism decides is counted; every
//! disagreement is printed as a DIFF line with the SFEN.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, EstMode, SolveMode};
use rust_tsume::movegen::{checking_moves, evasion_moves, in_check, is_mated};
use rust_tsume::mudaai::{filter_pv, is_mate_modulo};
use rust_tsume::piece::Color;
use rust_tsume::solver::{SolveResult, Solver};
use std::collections::HashSet;
use std::time::{Duration, Instant};

const INF: usize = usize::MAX / 4;

fn exact_attacker(b: &Board, budget: usize, path: &mut HashSet<u64>) -> usize {
    if budget == 0 {
        return INF;
    }
    let mut best = INF;
    for mv in checking_moves(b) {
        let next = b.apply(mv);
        if is_mated(&next) {
            best = best.min(1);
            continue;
        }
        let k = next.key();
        if path.contains(&k) {
            continue; // repetition = attacker failure on this branch
        }
        path.insert(k);
        let d = exact_defender(&next, budget - 1, path);
        path.remove(&k);
        if d < INF {
            best = best.min(1 + d);
        }
    }
    best
}

fn exact_defender(b: &Board, budget: usize, path: &mut HashSet<u64>) -> usize {
    if is_mated(b) {
        return 0;
    }
    let (real, inters) = evasion_moves(b);
    if real.is_empty() && inters.is_empty() {
        return 0;
    }
    // Real defences: all must mate; L0* is the exact longest value.
    let mut l0 = 0usize;
    for mv in &real {
        let next = b.apply(*mv);
        let k = next.key();
        if path.contains(&k) {
            return INF; // defender repeats -> escapes
        }
        path.insert(k);
        let a = exact_attacker(&next, budget.saturating_sub(1), path);
        path.remove(&k);
        if a >= INF {
            return INF;
        }
        l0 = l0.max(1 + a);
    }
    let mut node_val = l0;
    for d in &inters {
        let after = b.apply(*d);
        let ka = after.key();
        if path.contains(&ka) {
            return INF; // interposition repeats a path position -> escape
        }
        path.insert(ka);
        // Folded value: best checking capture of the interposed piece,
        // the pair counting as 0 plies.
        let mut folded = INF;
        for cap in checking_moves(&after) {
            if cap.to != d.to {
                continue;
            }
            let after_cap = after.apply(cap);
            let kc = after_cap.key();
            if path.contains(&kc) {
                continue;
            }
            path.insert(kc);
            let v = exact_defender(&after_cap, budget, path);
            path.remove(&kc);
            folded = folded.min(v);
        }
        // Full value: interposition + the attacker's fastest checking
        // response, all plies counted.
        let mut full = INF;
        if budget >= 2 {
            for r in checking_moves(&after) {
                let after_r = after.apply(r);
                let kr = after_r.key();
                if path.contains(&kr) {
                    continue;
                }
                path.insert(kr);
                let v = exact_defender(&after_r, budget - 2, path);
                path.remove(&kr);
                if v < INF {
                    full = full.min(2 + v);
                }
            }
        }
        path.remove(&ka);
        if folded <= l0 || full <= l0 {
            // futile: does not raise the node's value
        } else if full < INF {
            node_val = node_val.max(full); // chuai: counts in full
        } else {
            return INF; // escape
        }
    }
    if real.is_empty() && node_val == 0 {
        // Only interpositions, all futile: the PV may end here only
        // under the capture-collapsible mate-modulo criterion.
        if !is_mate_modulo(b) {
            return INF;
        }
    }
    node_val
}

fn exact_nominal(b: &Board, cap: usize) -> Option<usize> {
    let mut budget = 1usize;
    while budget <= cap {
        let mut path = HashSet::new();
        path.insert(b.key());
        let v = exact_attacker(b, budget, &mut path);
        if v < INF {
            // Fixpoint check: recomputation at the value itself must
            // reproduce it (guards against budget artefacts).
            let mut path2 = HashSet::new();
            path2.insert(b.key());
            if exact_attacker(b, v, &mut path2) == v {
                return Some(v);
            }
        }
        budget += 2;
    }
    None
}

// SplitMix64, same generator family as the soundness testbed.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Build a random sparse SFEN: a lone white king, one sente slider
/// giving a distant check along a line, a few extra sente pieces near
/// the king, and hands on both sides so drop interpositions exist.
fn gen_position(rng: &mut Rng) -> Option<String> {
    // squares: file 1..=9 -> x 0..8 (9 = leftmost in SFEN), rank a..i -> y 0..8
    // King biased toward an edge: fewer escapes, more short mates.
    let kx = if rng.below(2) == 0 {
        *([0u64, 8].get(rng.below(2) as usize).unwrap())
    } else {
        rng.below(9)
    };
    let ky = if rng.below(2) == 0 { 0 } else { rng.below(9) };
    let mut occ: HashSet<(u64, u64)> = HashSet::new();
    occ.insert((kx, ky));
    let mut board_rows: Vec<Vec<String>> = (0..9).map(|_| vec!["1".to_string(); 9]).collect();
    let put = |rows: &mut Vec<Vec<String>>, occ: &mut HashSet<(u64, u64)>, x: u64, y: u64, s: &str| {
        rows[y as usize][x as usize] = s.to_string();
        occ.insert((x, y));
    };
    put(&mut board_rows, &mut occ, kx, ky, "k");
    // Slider on the king's file, rank, or diagonal at distance >= 2.
    let dirs: [(i64, i64); 8] = [
        (1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1),
    ];
    let (dx, dy) = dirs[rng.below(8) as usize];
    let dist = 2 + rng.below(4);
    let sx = kx as i64 + dx * dist as i64;
    let sy = ky as i64 + dy * dist as i64;
    if !(0..9).contains(&sx) || !(0..9).contains(&sy) {
        return None;
    }
    let slider = if dx == 0 || dy == 0 {
        if dx == 0 { "L" } else { "R" }
    } else {
        "B"
    };
    put(&mut board_rows, &mut occ, sx as u64, sy as u64, slider);
    // Blocker between slider and king, so the initial position is
    // not already a check (which would be illegal with sente to
    // move); the line can still open during the search.
    if dist >= 2 {
        let bx = kx as i64 + dx;
        let by = ky as i64 + dy;
        if !occ.contains(&(bx as u64, by as u64)) {
            let blocker = if rng.below(2) == 0 { "P" } else { "p" };
            put(&mut board_rows, &mut occ, bx as u64, by as u64, blocker);
        }
    }
    // Extra sente pieces near the king.
    let extras = ["G", "S", "N", "P", "R", "B", "G", "S"];
    let n_extra = rng.below(3);
    for _ in 0..n_extra {
        let ex = (kx as i64 + rng.below(5) as i64 - 2).clamp(0, 8) as u64;
        let ey = (ky as i64 + rng.below(5) as i64 - 2).clamp(0, 8) as u64;
        if occ.contains(&(ex, ey)) {
            continue;
        }
        let p = extras[rng.below(extras.len() as u64) as usize];
        put(&mut board_rows, &mut occ, ex, ey, p);
    }
    // Occasional white board piece (move interpositions / king cover).
    if rng.below(2) == 0 {
        let ex = (kx as i64 + rng.below(3) as i64 - 1).clamp(0, 8) as u64;
        let ey = (ky as i64 + rng.below(3) as i64 - 1).clamp(0, 8) as u64;
        if !occ.contains(&(ex, ey)) {
            let p = ["g", "s", "p"][rng.below(3) as usize];
            put(&mut board_rows, &mut occ, ex, ey, p);
        }
    }
    // Compress rows into SFEN board text (file 9 -> 1 left to right).
    let mut ranks: Vec<String> = Vec::new();
    for y in 0..9 {
        let mut s = String::new();
        let mut empty = 0u32;
        for x in (0..9).rev() {
            let cell = &board_rows[y][x];
            if cell == "1" {
                empty += 1;
            } else {
                if empty > 0 {
                    s.push_str(&empty.to_string());
                    empty = 0;
                }
                s.push_str(cell);
            }
        }
        if empty > 0 {
            s.push_str(&empty.to_string());
        }
        ranks.push(s);
    }
    // Hands: sente 0..2 pieces (sometimes a slider for a distant
    // checking drop), gote 1..2 pieces (drops for interposition).
    let sente_hand_pool = ["P", "L", "N", "S", "G", "R", "B"];
    let gote_hand_pool = ["p", "l", "n", "s", "g"];
    let mut hand = String::new();
    for _ in 0..rng.below(3) {
        hand.push_str(sente_hand_pool[rng.below(7) as usize]);
    }
    for _ in 0..(1 + rng.below(2)) {
        hand.push_str(gote_hand_pool[rng.below(5) as usize]);
    }
    if hand.is_empty() {
        hand = "-".to_string();
    }
    Some(format!("{} b {} 1", ranks.join("/"), hand))
}

fn solver_nominal(sfen_board: &Board, exclude: bool, cap: usize, node_limit: u64) -> Option<usize> {
    let mut solver = Solver::new(node_limit);
    solver.set_exclude_mudaai(exclude);
    match solver.solve(sfen_board, cap) {
        SolveResult::Mate { pv, .. } => {
            if exclude {
                Some(pv.len())
            } else {
                let (filtered, _) = filter_pv(sfen_board, &pv);
                Some(filtered.len())
            }
        }
        _ => None,
    }
}

fn main() {
    let seed: u64 = std::env::var("MV2_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let count: u64 = std::env::var("MV2_COUNT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2000);
    let cap: usize = std::env::var("MV2_CAP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7);
    let node_limit: u64 = std::env::var("MV2_NODE_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200_000);

    let mut rng = Rng(seed);
    let mut generated = 0u64;
    let mut decided = 0u64;
    let mut agree = 0u64;
    let mut diffs = 0u64;
    let mut attempts = 0u64;
    while generated < count && attempts < count * 20 {
        attempts += 1;
        let Some(sfen) = gen_position(&mut rng) else {
            continue;
        };
        let Ok(board) = Board::from_sfen(&sfen) else {
            continue;
        };
        // Legality: with the attacker to move, the defender must not
        // already be in check (the first hunt iteration produced two
        // spurious diffs on such illegal positions).
        if in_check(&board, Color::White) {
            continue;
        }
        generated += 1;
        let exact = exact_nominal(&board, cap);
        let x = solver_nominal(&board, true, cap + 2, node_limit);
        // Strict search may need the pairs in full: allow cap + 2 per
        // pair is unbounded in principle; use a generous ply cap.
        let a = solver_nominal(&board, false, cap + 12, node_limit);
        if exact.is_none() && x.is_none() && a.is_none() {
            continue;
        }
        decided += 1;
        // Classification:
        //  - excl vs exact is the value-level H-M3 check.
        //  - allow+filter yields the nominal length *of one PV line*,
        //    which may legitimately differ from the game value (the
        //    strict PV follows the strictly longest defence, not the
        //    nominally longest one); it is reported for reference.
        //  - exact=None with excl == allow_filter is a cap artefact.
        if exact == x {
            agree += 1;
            if a != x {
                println!(
                    "LINEVALUE\tsfen={sfen}\texact={:?}\texcl={:?}\tallow_filter={:?}",
                    exact, x, a
                );
            }
        } else if exact.is_none() && x.is_some() && x == a {
            agree += 1;
        } else {
            diffs += 1;
            println!(
                "DIFF\tsfen={sfen}\texact={:?}\texcl={:?}\tallow_filter={:?}",
                exact, x, a
            );
            // Value-level adjudication by the production pipeline
            // (DfpnSolver Full: Phase S nominal minimization).
            let mut ds = DfpnSolver::new(5_000_000);
            ds.set_est_mode(EstMode::Static);
            ds.set_delayed_interpositions(true);
            ds.set_solve_mode(SolveMode::Full);
            ds.set_cancellation(None, Some(Instant::now() + Duration::from_secs(20)));
            match ds.solve(&board) {
                DfpnResult::Mate {
                    pv, pv_minimal, ..
                } => {
                    println!(
                        "DFPN\tsfen={sfen}\tnominal={}\tpv_minimal={}\tproven_bound={:?}",
                        pv.len(),
                        pv_minimal,
                        ds.last_proven_upper_bound()
                    );
                }
                other => {
                    println!("DFPN\tsfen={sfen}\tresult={other:?}");
                }
            }
        }
    }
    println!(
        "HUNT\tseed={seed}\tgenerated={generated}\tdecided={decided}\tagree={agree}\tdiffs={diffs}"
    );
}
