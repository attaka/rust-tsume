use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::proof::{check_proof_dag, verify_proof_dag_covering};
use rust_tsume::solver::verify_pv;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const LONE_ROOK: &str = "9/9/9/9/4k4/9/9/9/4R4 b - 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const Z206: &str = "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1";
const MODES: [(&str, u8); 3] = [("F", 0), ("FW", 1), ("FP", 2)];

fn solver(mode: u8, solve_mode: SolveMode, visits: u64, local_budget: u64) -> DfpnSolver {
    let mut solver = DfpnSolver::new(visits);
    solver.set_est_config(3, local_budget, false);
    solver.set_truncated_probe_mode(mode);
    solver.set_solve_mode(solve_mode);
    solver
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Mate,
    NoMate,
    Unknown,
}

fn describe(result: &DfpnResult) -> (Verdict, u64) {
    match result {
        DfpnResult::Mate { visits, .. } => (Verdict::Mate, *visits),
        DfpnResult::NoMate { visits, .. } => (Verdict::NoMate, *visits),
        DfpnResult::Unknown { visits, .. } => (Verdict::Unknown, *visits),
    }
}

fn check_cases(local_budget: u64) {
    let cases = [
        ("mate1", "8k/9/8P/9/9/9/9/9/7R1 b G 1", 5_000),
        ("white_mate1", "1r7/9/9/9/9/9/p8/9/K8 w g 1", 5_000),
        ("drop_and_reverse", "k6r1/9/9/9/9/9/9/6g2/6B1K b P 1", 5_000),
        ("double_king", "8k/9/8P/9/9/9/9/9/K6R1 b G 1", 5_000),
        ("solo_pawn", "8k/9/9/9/9/9/9/9/9 b P 1", 5_000),
        ("nifu", "8k/9/8P/9/9/4B4/9/9/7R1 b P 1", 10_000),
        ("uchifuzume", "8k/9/9/9/9/4B4/9/9/7R1 b P 1", 10_000),
        ("capture_mate", "7gk/9/8P/9/9/9/9/9/7R1 b R 1", 10_000),
        ("corner_gold", "8k/9/9/9/9/9/9/9/9 b Gp 1", 10_000),
        ("lone_rook_cycle", LONE_ROOK, 20_000),
        (
            "defender_stock_mate1",
            "8k/9/8P/9/9/9/9/9/7R1 b Gbrgsnlp 1",
            20_000,
        ),
        (
            "stock_mate1",
            "8k/9/8P/9/9/9/9/9/7R1 b BGSNLPrgsnlp 1",
            20_000,
        ),
        (
            "open_lures_mate1",
            "8k/9/8P/9/9/4B4/9/9/7R1 b BGSNLPrgsnlp 1",
            20_000,
        ),
        (
            "central_stock",
            "4k4/9/4P4/9/9/2B3B2/9/9/3R1R3 b GSNLPgsnlp 1",
            30_000,
        ),
        (
            "z076_no_def_stock",
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b - 1",
            50_000,
        ),
        (
            "z076_defender_gold",
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b g 1",
            50_000,
        ),
        ("z076", Z076, 150_000),
    ];

    let mut oracle_decided = 0;
    let mut pairs = 0;
    let mut certificates = 0;
    let mut complete_active_certificates = 0;
    let mut positive_same_position_pairs = 0;
    let mut informative_oracle_pairs = 0;
    let mut capped = 0;
    for (name, sfen, cap) in cases {
        let included = match local_budget {
            1 => matches!(name, "solo_pawn" | "corner_gold"),
            4 => matches!(
                name,
                "mate1"
                    | "central_stock"
                    | "corner_gold"
                    | "lone_rook_cycle"
                    | "z076_no_def_stock"
                    | "z076_defender_gold"
            ),
            1200 => true,
            _ => unreachable!(),
        };
        if !included {
            continue;
        }
        let board = Board::from_sfen(sfen).unwrap();
        let (oracle, oracle_nodes) = oracle_solve(&board, cap);
        let expected = match oracle {
            OracleVerdict::Mate(_) => Some(Verdict::Mate),
            OracleVerdict::NoMate => Some(Verdict::NoMate),
            OracleVerdict::Unknown => None,
        };
        oracle_decided += usize::from(expected.is_some());
        capped += usize::from(expected.is_none());
        let mut positive_cutoff_modes = 0;
        let mut prefix_changed = false;
        let mut definite_verdict = expected;
        for (mode_name, mode) in MODES {
            let mut solver = solver(mode, SolveMode::ProofDagOnly, 10_000, local_budget);
            solver.set_cancellation(None, Some(Instant::now() + Duration::from_secs(2)));
            let result = solver.solve(&board);
            let (verdict, visits) = describe(&result);
            let (cutoffs, refinements) = solver.truncated_probe_counts();
            assert!(refinements <= cutoffs);
            if mode != 2 {
                assert_eq!(refinements, 0);
            }
            if verdict != Verdict::Unknown {
                assert_eq!(
                    verdict,
                    *definite_verdict.get_or_insert(verdict),
                    "{name} / {mode_name} / {sfen}"
                );
                if expected.is_some() {
                    pairs += 1;
                    informative_oracle_pairs +=
                        usize::from((mode == 1 && cutoffs > 0) || (mode == 2 && refinements > 0));
                }
            }
            let mut dag_nodes = 0;
            let mut dag_bound = None;
            if let DfpnResult::Mate { pv, .. } = result {
                assert!(verify_pv(&board, &pv), "{name} / {mode_name}");
                let dag = solver
                    .last_proof_dag()
                    .expect("ProofDagOnly accepted without DAG");
                assert!(check_proof_dag(&board, dag), "{name} / {mode_name}");
                certificates += 1;
                dag_nodes = dag.len();
                let certificate =
                    verify_proof_dag_covering(&board, dag, board.turn, &mut Control::unlimited())
                        .unwrap()
                        .expect("strict checker passed a DAG rejected by covering verifier");
                assert_eq!(certificate.pv.len(), certificate.upper_bound);
                assert!(verify_pv(&board, &certificate.pv), "{name} / {mode_name}");
                dag_bound = Some(certificate.upper_bound);
                if mode != 0 && cutoffs > 0 {
                    complete_active_certificates += 1;
                    positive_cutoff_modes += 1;
                    prefix_changed |= refinements > 0;
                }
                if let OracleVerdict::Mate(minimum) = oracle {
                    assert!(
                        certificate.upper_bound >= minimum as usize,
                        "{name} / {mode_name}"
                    );
                }
            }
            println!(
                "{name}\t{mode_name}\tbudget={local_budget}\toracle={oracle:?}/{oracle_nodes}\tdfpn={verdict:?}\tvisits={visits}\tcutoffs={cutoffs}\trefinements={refinements}\tdag_nodes={dag_nodes}\tdag_bound={dag_bound:?}\tdirect={}",
                solver.last_timings().pp_root_extracted_direct,
            );
        }
        positive_same_position_pairs += usize::from(
            positive_cutoff_modes == 2
                && prefix_changed
                && matches!(oracle, OracleVerdict::Mate(_)),
        );
    }
    println!(
        "budget={local_budget} oracle_decided={oracle_decided} oracle_capped={capped} definite_pairs={pairs} certificates={certificates} informative_oracle_pairs={informative_oracle_pairs} complete_active_certificates={complete_active_certificates} positive_same_position_pairs={positive_same_position_pairs}",
    );
    match local_budget {
        1 => {
            assert_eq!(oracle_decided, 2);
            assert_eq!(pairs, 6);
            assert!(informative_oracle_pairs > 0);
        }
        4 => {
            assert_eq!(oracle_decided, 6);
            assert_eq!(pairs, 15);
            assert!(positive_same_position_pairs >= 3);
        }
        1200 => {
            assert_eq!(oracle_decided, 13);
            assert_eq!(pairs, 36);
            assert!(complete_active_certificates >= 4);
        }
        _ => unreachable!(),
    }
}

fn check_stops() {
    let board = Board::from_sfen(Z206).unwrap();
    for (mode_name, mode) in MODES {
        let mut engine = solver(mode, SolveMode::ProofOnly, 0, 32);
        let result = engine.solve(&board);
        assert_eq!(describe(&result), (Verdict::Unknown, 1));
        assert_eq!(engine.truncated_probe_counts(), (0, 0));
        println!("{mode_name} visit_zero {result:?}");

        engine.set_visit_budget(3);
        let result = engine.solve(&board);
        assert_eq!(describe(&result), (Verdict::Unknown, 4));
        assert!(engine.truncated_probe_counts().0 > 0);
        assert!(engine.last_proof_dag().is_none());
        println!(
            "{mode_name} visit_limit {result:?} probe_counts={:?}",
            engine.truncated_probe_counts()
        );

        engine.set_visit_budget(100_000_000);

        for (name, stop, deadline) in [
            (
                "expired",
                None,
                Some(Instant::now() - Duration::from_secs(1)),
            ),
            ("preset", Some(Arc::new(AtomicBool::new(true))), None),
        ] {
            engine.set_cancellation(stop, deadline);
            let result = engine.solve(&board);
            assert_eq!(describe(&result), (Verdict::Unknown, 0));
            assert_eq!(engine.truncated_probe_counts(), (0, 0));
            assert!(engine.last_proof_dag().is_none());
            println!("{mode_name} {name} {result:?}");
        }

        let stop = Arc::new(AtomicBool::new(false));
        engine.set_cancellation(
            Some(Arc::clone(&stop)),
            Some(Instant::now() + Duration::from_secs(3)),
        );
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            stop.store(true, Ordering::Relaxed);
        });
        let start = Instant::now();
        let result = engine.solve(&board);
        let elapsed = start.elapsed();
        thread.join().unwrap();
        let (verdict, visits) = describe(&result);
        let (cutoffs, refinements) = engine.truncated_probe_counts();
        assert_eq!(verdict, Verdict::Unknown);
        assert!(visits > 1);
        assert!(cutoffs > 0);
        assert!(refinements <= cutoffs);
        if mode == 2 {
            assert!(refinements > 0);
        }
        assert!(elapsed < Duration::from_secs(1));
        assert!(engine.last_proof_dag().is_none());
        println!("{mode_name} running_cancel visits={visits} cutoffs={cutoffs} refinements={refinements} elapsed={elapsed:?}");

        let start = Instant::now();
        engine.set_cancellation(None, Some(start + Duration::from_millis(60)));
        let result = engine.solve(&board);
        let elapsed = start.elapsed();
        let (verdict, visits) = describe(&result);
        let (cutoffs, refinements) = engine.truncated_probe_counts();
        assert_eq!(verdict, Verdict::Unknown);
        assert!(visits > 1);
        assert!(cutoffs > 0);
        assert!(refinements <= cutoffs);
        if mode == 2 {
            assert!(refinements > 0);
        }
        assert!(elapsed < Duration::from_secs(1));
        assert!(engine.last_proof_dag().is_none());
        println!("{mode_name} running_deadline visits={visits} cutoffs={cutoffs} refinements={refinements} elapsed={elapsed:?}");
    }
}

fn main() {
    check_stops();
    check_cases(1200);
    check_cases(4);
    check_cases(1);
}
