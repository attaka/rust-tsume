//! Regression: PV presentation cleaning (駒余り removal, Issue #25).
//!
//! The komagomari audit of the PR #146 formal-regression bench found
//! 23 of the 50 corpus works whose returned PV ended with surplus
//! pieces in the attacker's hand (作意 side: none). The cleaning
//! post-process in `src/pv_clean.rs` (wired into
//! `DfpnSolver::finish_with_mudaai`) must, for 22 of those works,
//! present a same-length PV that ends with an empty attacker hand,
//! without changing the verdict, the proven bound, or the
//! `pv_minimal` flag. z063 is the one work where no clean line of the
//! PV's length is confirmed to exist; the test pins that the current
//! (surplus) PV is returned unchanged there, so a future improvement
//! that finds a clean z063 line updates this anchor deliberately.
//!
//! Positions: most corpus SFENs are not distributed in this
//! repository (licence-unconfirmed works are kept in a local ledger
//! only). The three works whose SFENs are in-repo
//! (`bench/corpus/corpus.csv`: z019, z045, z144) are embedded below;
//! the full 23-work table runs when `RT_KOMAGOMARI_WORKS_TSV` points
//! to a TSV file with `id<TAB>sfen` lines (the local ledger export).
//! The test asserts that at least the embedded works were exercised,
//! so it is never vacuous.
//!
//! Full solves are release-only (`#[cfg(not(debug_assertions))]`):
//! debug-profile solves of the mid-length works would take minutes
//! each. The mechanism itself is covered in all profiles by the unit
//! tests in `src/pv_clean.rs` and by the parse checks below.

use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
use rust_tsume::movegen::is_mated;
use rust_tsume::solver::verify_pv;
use std::collections::HashMap;
use std::time::{Duration, Instant};

// `minimal` / `clean` / `limit_s` are only read by the release-gated
// solving tests; in debug builds they (and the helpers below) would
// otherwise trip dead-code lints.
#[allow(dead_code)]
struct Work {
    id: &'static str,
    /// Shortest observed PV length returned by the stock engine (audit, PR #146 bench).
    /// When `pv_len < bound` (e.g. z045: 19 vs 23), Phase S HashMap iteration order can
    /// legitimately yield any odd witness length in `pv_len..=bound` while preserving
    /// `bound` and `minimal`; when `pv_len == bound` (e.g. z019, z144), the range pins
    /// the exact length.
    pv_len: usize,
    /// Proven forced-mate upper bound (`last_proven_upper_bound`).
    bound: usize,
    /// `pv_minimal` reported by the stock engine.
    minimal: bool,
    /// True when a clean (empty-hand) PV within `pv_len..=bound` must be
    /// presented; false only for z063 (unconfirmed -- the stock PV
    /// must come back unchanged).
    clean: bool,
    /// Bench time band (seconds) used as the solve deadline.
    limit_s: u64,
}

const WORKS: &[Work] = &[
    Work {
        id: "z003",
        pv_len: 19,
        bound: 19,
        minimal: true,
        clean: true,
        limit_s: 120,
    },
    Work {
        id: "z019",
        pv_len: 23,
        bound: 23,
        minimal: true,
        clean: true,
        limit_s: 120,
    },
    Work {
        id: "z034",
        pv_len: 15,
        bound: 15,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z037",
        pv_len: 11,
        bound: 11,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z045",
        pv_len: 19,
        bound: 23,
        minimal: true,
        clean: true,
        limit_s: 120,
    },
    Work {
        id: "z063",
        pv_len: 31,
        bound: 31,
        minimal: true,
        clean: false,
        limit_s: 60,
    },
    Work {
        id: "z073",
        pv_len: 15,
        bound: 15,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z093",
        pv_len: 9,
        bound: 13,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z115",
        pv_len: 17,
        bound: 17,
        minimal: false,
        clean: true,
        limit_s: 120,
    },
    Work {
        id: "z119",
        pv_len: 15,
        bound: 15,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z123",
        pv_len: 11,
        bound: 11,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z144",
        pv_len: 21,
        bound: 21,
        minimal: false,
        clean: true,
        limit_s: 120,
    },
    Work {
        id: "z152",
        pv_len: 15,
        bound: 15,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z160",
        pv_len: 17,
        bound: 17,
        minimal: true,
        clean: true,
        limit_s: 120,
    },
    Work {
        id: "z171",
        pv_len: 15,
        bound: 15,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z177",
        pv_len: 9,
        bound: 9,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z182",
        pv_len: 23,
        bound: 23,
        minimal: true,
        clean: true,
        limit_s: 120,
    },
    Work {
        id: "z185",
        pv_len: 17,
        bound: 17,
        minimal: true,
        clean: true,
        limit_s: 120,
    },
    Work {
        id: "z191",
        pv_len: 15,
        bound: 17,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z195",
        pv_len: 13,
        bound: 15,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z199",
        pv_len: 11,
        bound: 11,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z217",
        pv_len: 15,
        bound: 15,
        minimal: true,
        clean: true,
        limit_s: 60,
    },
    Work {
        id: "z221",
        pv_len: 19,
        bound: 19,
        minimal: true,
        clean: true,
        limit_s: 120,
    },
];

/// SFENs already distributed in this repository
/// (`bench/corpus/corpus.csv`); the rest live in the local ledger.
const EMBEDDED_SFENS: &[(&str, &str)] = &[
    (
        "z019",
        "9/4n3s/2r4pg/6P1n/4B+RN1k/6p2/8S/9/9 b Pb3g2sn4l14p 1",
    ),
    (
        "z045",
        "b1kgp4/p1p6/n4S3/1+R7/N+pS6/1N7/9/9/9 b Br3g2sn4l14p 1",
    ),
    (
        "z144",
        "9/9/3n5/2+bl+P1p2/1spk1S3/n4N3/2r2+r3/1+B7/P2N5 b 3G2S2Lgl14p 1",
    ),
];

fn sfen_map() -> HashMap<String, String> {
    let mut map: HashMap<String, String> = EMBEDDED_SFENS
        .iter()
        .map(|(id, sfen)| (id.to_string(), sfen.to_string()))
        .collect();
    if let Ok(path) = std::env::var("RT_KOMAGOMARI_WORKS_TSV") {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read RT_KOMAGOMARI_WORKS_TSV {path}: {e}"));
        for line in text.lines() {
            if let Some((id, sfen)) = line.split_once('\t') {
                map.insert(id.trim().to_string(), sfen.trim().to_string());
            }
        }
    }
    map
}

#[allow(dead_code)] // used by the release-gated solving tests only
fn solve(sfen: &str, limit_s: u64, clean: bool) -> (DfpnResult, DfpnSolver) {
    let board = Board::from_sfen(sfen).expect("corpus SFEN parses");
    let mut solver = DfpnSolver::new(100_000_000);
    solver.set_pv_clean(clean);
    solver.set_cancellation(None, Some(Instant::now() + Duration::from_secs(limit_s)));
    let result = solver.solve(&board);
    (result, solver)
}

#[allow(dead_code)] // used by the release-gated solving tests only
fn check_work(work: &Work, sfen: &str) -> Result<(), String> {
    let board = Board::from_sfen(sfen).map_err(|e| format!("{}: SFEN: {e}", work.id))?;
    let (result, solver) = solve(sfen, work.limit_s, true);
    let (pv, minimal) = match &result {
        DfpnResult::Mate { pv, pv_minimal, .. } => (pv.clone(), *pv_minimal),
        other => return Err(format!("{}: expected Mate, got {other:?}", work.id)),
    };
    // Phase S (`minimize_strict_mate_with_bounds`) iterates HashMaps with
    // process-randomized `RandomState`, so works whose representative witness
    // can be shorter than `work.bound` (notably z045: `pv_len = 19`,
    // `bound = 23`) may legitimately return either a shorter witness (19) or
    // a full-bound witness (23) while keeping `proven_bound_strict == bound`
    // and `pv_minimal == minimal`. Works with `pv_len == bound` (z019, z144)
    // still require the exact length.
    if pv.len() % 2 != 1 || pv.len() < work.pv_len || pv.len() > work.bound {
        return Err(format!(
            "{}: PV length {} outside expected odd range {}..={}",
            work.id,
            pv.len(),
            work.pv_len,
            work.bound
        ));
    }
    if minimal != work.minimal {
        return Err(format!(
            "{}: pv_minimal {minimal} != expected {}",
            work.id, work.minimal
        ));
    }
    if solver.last_proven_upper_bound() != Some(work.bound) {
        return Err(format!(
            "{}: proven bound {:?} != expected {}",
            work.id,
            solver.last_proven_upper_bound(),
            work.bound
        ));
    }
    if !verify_pv(&board, &pv) {
        return Err(format!("{}: returned PV fails verify_pv", work.id));
    }
    let mut fin = board.clone();
    for mv in &pv {
        fin = fin.apply(*mv);
    }
    if !is_mated(&fin) {
        return Err(format!("{}: returned PV does not reach mate", work.id));
    }
    let hand = fin.hand(board.turn);
    if work.clean {
        if hand.iter().any(|&n| n != 0) {
            return Err(format!(
                "{}: PV still ends with surplus pieces in hand {hand:?}",
                work.id
            ));
        }
    } else {
        // z063: no clean line is confirmed; the stock PV (31 plies,
        // eight surplus pawns) must come back unchanged. A future
        // improvement that finds a clean line fails here on purpose
        // and updates the anchor.
        if !(hand[0] == 8 && hand.iter().sum::<u8>() == 8) {
            return Err(format!(
                "{}: expected the unchanged stock PV (8 surplus pawns), got hand {hand:?}",
                work.id
            ));
        }
    }
    Ok(())
}

#[test]
fn komagomari_table_is_consistent() {
    assert_eq!(WORKS.len(), 23);
    let sfens = sfen_map();
    for work in WORKS {
        assert!(work.pv_len % 2 == 1, "{}: PV length must be odd", work.id);
        assert!(
            work.bound >= work.pv_len,
            "{}: proven bound must cover the PV length",
            work.id
        );
        if let Some(sfen) = sfens.get(work.id) {
            assert!(
                Board::from_sfen(sfen).is_ok(),
                "{}: SFEN must parse",
                work.id
            );
        }
    }
    // The embedded works are always resolvable.
    for (id, _) in EMBEDDED_SFENS {
        assert!(sfens.contains_key(*id), "embedded SFEN for {id}");
        assert!(WORKS.iter().any(|w| w.id == *id), "{id} in table");
    }
}

#[cfg(not(debug_assertions))]
#[test]
fn komagomari_audit_works_present_clean_pvs() {
    let sfens = sfen_map();
    let mut exercised = 0usize;
    let mut failures: Vec<String> = Vec::new();
    for work in WORKS {
        let Some(sfen) = sfens.get(work.id) else {
            continue; // local-ledger-only SFEN, not provided here
        };
        exercised += 1;
        if let Err(e) = check_work(work, sfen) {
            failures.push(e);
        }
    }
    assert!(
        exercised >= EMBEDDED_SFENS.len(),
        "only {exercised} works exercised; the embedded ones must always run"
    );
    assert!(
        failures.is_empty(),
        "komagomari regression failures:\n{}",
        failures.join("\n")
    );
}

#[cfg(not(debug_assertions))]
#[test]
fn pv_clean_opt_out_restores_stock_pv() {
    // Under #222 §2 `(n, r)` proof-DAG aggregation, z144 and z019 already
    // produce clean (empty-hand) stock PVs even with `pv_clean` disabled
    // (defender prefers `r = 1` on equal plies). Exercise the
    // `set_pv_clean(false)` / `set_pv_clean(true)` toggle on a 1-ply position
    // (`8k/9/7G1/9/9/9/9/9/K7R b G 1`) where the stock solver picks a
    // surplus mate (`2c1b`, gold left in hand) while `pv_clean` rewrites it
    // to the same-length empty-hand mate (`G*1b`).
    let sfen = "8k/9/7G1/9/9/9/9/9/K7R b G 1";
    let board = Board::from_sfen(sfen).unwrap();

    let (off_result, off_solver) = solve(sfen, 10, false);
    let DfpnResult::Mate {
        pv: off_pv,
        pv_minimal: off_minimal,
        ..
    } = &off_result
    else {
        panic!("expected Mate with cleaning off, got {off_result:?}");
    };
    assert_eq!(off_pv.len(), 1);
    assert!(verify_pv(&board, off_pv));
    let mut fin = board.clone();
    for mv in off_pv {
        fin = fin.apply(*mv);
    }
    assert!(is_mated(&fin));
    let off_hand = fin.hand(board.turn);
    assert!(
        off_hand.iter().any(|&n| n != 0),
        "stock PV must keep the surplus piece when pv_clean is disabled, got {off_hand:?}"
    );

    let (on_result, on_solver) = solve(sfen, 10, true);
    let DfpnResult::Mate {
        pv: on_pv,
        pv_minimal: on_minimal,
        ..
    } = &on_result
    else {
        panic!("expected Mate with cleaning on, got {on_result:?}");
    };
    assert_eq!(on_pv.len(), off_pv.len());
    assert_eq!(on_minimal, off_minimal);
    assert_eq!(
        on_solver.last_proven_upper_bound(),
        off_solver.last_proven_upper_bound()
    );
    assert!(verify_pv(&board, on_pv));
    let mut fin = board.clone();
    for mv in on_pv {
        fin = fin.apply(*mv);
    }
    assert!(is_mated(&fin));
    assert!(
        fin.hand(board.turn).iter().all(|&n| n == 0),
        "cleaned PV must end with an empty hand"
    );
}
