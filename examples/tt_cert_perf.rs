//! Performance measurement for the adversarial review: what does
//! certification cost over the raw TT search, and how does the
//! certified TT path compare with the non-TT DfpnSolver?
//!
//! Method: release build, fresh solver per measurement, wall time of
//! raw `TtSolver::solve_unverified` vs `TtSolver::solve_verified` on
//! identical configurations, plus a `DfpnSolver` (ProofDagOnly)
//! reference. The raw search is research-only API (feature
//! `research-tt-raw`, finding F5), so build with:
//! `cargo run --release --features research-tt-raw --example tt_cert_perf`
//! Run only on an otherwise idle machine; contended numbers are
//! reference values, not measurements (see TT_ADVERSARIAL_REVIEW.md).
use std::time::Instant;

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::tt_dfpn::{TtSolver, TtVerifiedVerdict};

fn peak_rss_mb() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let kb: f64 = rest
                .trim()
                .trim_end_matches(" kB")
                .trim()
                .parse()
                .unwrap_or(0.0);
            return kb / 1024.0;
        }
    }
    0.0
}

fn main() {
    let cases: &[(&str, &str)] = &[
        (
            "z076 (Mate 3/9)",
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        ),
        (
            "z010 (Mate 19)",
            "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        ),
        (
            "interposition (Mate 5)",
            "3pkp3/9/3p1p3/9/4R4/9/9/9/9 b B2p 1",
        ),
        ("cyclic rook + P (NoMate)", "9/9/9/9/4k4/9/9/9/4R4 b p 1"),
        ("uchifuzume (NoMate)", "4k4/9/9/9/9/9/9/9/9 b P 1"),
    ];
    println!(
        "{:<26} {:>9} {:>9} {:>8} {:>10} {:>10}",
        "case", "raw_ms", "ver_ms", "overhead", "raw_verdict", "verified"
    );
    for (name, sfen) in cases {
        let board = Board::from_sfen(sfen).unwrap();

        let mut e = TtSolver::with_clusters_for_test(64);
        e.configure(true, true, 2_000_000, None, None);
        let t0 = Instant::now();
        let raw = e.solve_unverified(&board);
        let raw_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let mut e = TtSolver::with_clusters_for_test(64);
        e.configure(true, true, 2_000_000, None, None);
        let t0 = Instant::now();
        let ver = e
            .solve_verified(&board, &mut Control::unlimited())
            .expect("verified solve must not abort");
        let ver_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let ver_desc = match &ver.verdict {
            TtVerifiedVerdict::Mate(dag) => format!("Mate(dag={})", dag.nodes.len()),
            TtVerifiedVerdict::NoMate(cert) => format!("NoMate(cert={})", cert.len()),
            TtVerifiedVerdict::Unknown => "Unknown".to_string(),
        };
        println!(
            "{:<26} {:>9.2} {:>9.2} {:>7.2}x {:>10?} {:>10} (visits={})",
            name,
            raw_ms,
            ver_ms,
            if raw_ms > 0.0 { ver_ms / raw_ms } else { 0.0 },
            raw.verdict,
            ver_desc,
            ver.raw.visits
        );
    }

    // Non-TT reference: DfpnSolver ProofDagOnly on the mate cases.
    for (name, sfen) in &cases[..3] {
        let board = Board::from_sfen(sfen).unwrap();
        let mut s = DfpnSolver::new(2_000_000);
        s.set_solve_mode(SolveMode::ProofDagOnly);
        let t0 = Instant::now();
        let r = s.solve(&board);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let desc = match r {
            DfpnResult::Mate { .. } => "Mate",
            DfpnResult::NoMate { .. } => "NoMate",
            DfpnResult::Unknown { .. } => "Unknown",
        };
        println!("DfpnSolver ProofDagOnly {name:<20} {ms:>9.2} ms -> {desc}");
    }

    println!("process peak RSS (VmHWM): {:.1} MB", peak_rss_mb());
}
