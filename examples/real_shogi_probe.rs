//! Real-shogi connection probe (E12): does the production
//! df-pn search show the graph model's cliff signature —
//! history-dependence pressure (hd_unshared: disproofs the
//! Phase 0-B stopgap refused to share) and superlinear
//! cost — on real problems? Runs each SFEN with the
//! stopgap ON (production) and OFF (unsafe A/B), same
//! node budget, reporting verdict, wall time, nodes if
//! exposed, hd_unshared, and peak RSS (VmHWM).

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use std::time::Instant;

fn vmhwm_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(0)
}

fn main() {
    let budget: u64 = std::env::args()
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(3_000_000);
    let problems: Vec<(&str, &str)> = vec![
        ("z206 (nominal 43)", "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1"),
        ("embedded A", "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1"),
        ("embedded B", "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1"),
        ("embedded C", "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1"),
        ("embedded D", "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1"),
    ];
    for (name, sfen) in problems {
        let b = Board::from_sfen(sfen).unwrap();
        for unsafe_ in [false, true] {
            let mut s = DfpnSolver::new(budget);
            if unsafe_ {
                s.set_ghi_unsafe_for_testing(true);
            }
            let t = Instant::now();
            let r = s.solve(&b);
            let ms = t.elapsed().as_millis();
            let (verdict, visits, nodes) = match r {
                DfpnResult::Mate { visits, nodes, .. } => ("Mate", visits, nodes),
                DfpnResult::NoMate { visits, nodes } => ("NoMate", visits, nodes),
                DfpnResult::Unknown { visits, nodes } => ("Unknown", visits, nodes),
            };
            println!(
                "{name} {}: {verdict} wall_ms={ms} visits={visits} nodes={nodes} hd_unshared={} vmhwm_kb={}",
                if unsafe_ { "unsafe" } else { "safe  " },
                s.hd_unshared(),
                vmhwm_kb()
            );
        }
    }
}
