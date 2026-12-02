use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, RootRebuildBudget, SolveMode};
use rust_tsume::oracle::{oracle_solve, OracleVerdict};
use rust_tsume::proof::{check_proof_dag, verify_proof_dag_covering};
use rust_tsume::solver::verify_pv;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const LONE_ROOK: &str = "9/9/9/9/4k4/9/9/9/4R4 b - 1";
const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
const Z010: &str = "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1";
const Z206: &str = "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1";
const MODES: [(&str, u8); 3] = [("F", 0), ("FO", 1), ("FOD", 2)];

fn solver(mode: u8, solve_mode: SolveMode, visits: u64) -> DfpnSolver {
    let mut solver = DfpnSolver::new(visits);
    solver.set_est_config(3, 1200, false);
    solver.set_probe_order_mode(mode);
    solver.set_solve_mode(solve_mode);
    solver.set_keep_proofs(true);
    solver.set_use_dominance(true);
    solver.set_root_rebuild_budget(RootRebuildBudget {
        max_nodes: 0,
        max_ms: None,
    });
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

fn check_cases() {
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
        (
            "z076_defender_pawn",
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b p 1",
            50_000,
        ),
        (
            "z076_defender_knight",
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b n 1",
            50_000,
        ),
        ("silver_escape", "4k4/9/9/9/9/9/9/9/9 b S2p 1", 8_000),
        ("closed_uchifuzume", "8k/9/9/9/9/4B4/9/9/9 b Pp 1", 20_000),
        ("z076", Z076, 150_000),
        ("z010", Z010, 75_000),
    ];

    let mut oracle_decided = 0;
    let mut definite_agreements = 0;
    let mut certificates = 0;
    let mut active_certificates = [0; 3];
    let mut oracle_active_mates = [0; 3];
    let mut oracle_active_no_mates = [0; 3];
    let mut first_defender_promotions = 0;
    for (name, sfen, cap) in cases {
        let board = Board::from_sfen(sfen).unwrap();
        let (oracle, oracle_nodes) = oracle_solve(&board, cap);
        let expected = match oracle {
            OracleVerdict::Mate(_) => Some(Verdict::Mate),
            OracleVerdict::NoMate => Some(Verdict::NoMate),
            OracleVerdict::Unknown => None,
        };
        oracle_decided += usize::from(expected.is_some());
        let mut definite_verdict = expected;
        let mut promotions_by_mode = [0; 3];
        let pilot_control = matches!(name, "z076" | "z010");
        let visit_budget = if pilot_control { 10_000 } else { 300 };
        for (mode_name, mode) in MODES {
            let mut solver = solver(mode, SolveMode::ProofDagOnly, visit_budget);
            let result = solver.solve(&board);
            let (verdict, visits) = describe(&result);
            let promotions = solver.probe_order_promotions();
            if pilot_control {
                assert_eq!(verdict, Verdict::Mate, "{name} / {mode_name}");
                assert!(solver.last_timings().pp_root_extracted_direct);
            }
            let mode_index = usize::from(mode);
            promotions_by_mode[mode_index] = promotions;
            if mode == 0 {
                assert_eq!(promotions, 0);
            }
            if verdict != Verdict::Unknown {
                assert_eq!(
                    verdict,
                    *definite_verdict.get_or_insert(verdict),
                    "{name} / {mode_name} / {sfen}"
                );
                definite_agreements += usize::from(expected.is_some());
                if verdict == Verdict::NoMate && expected.is_some() && promotions > 0 {
                    oracle_active_no_mates[mode_index] += 1;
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
                active_certificates[mode_index] += usize::from(promotions > 0);
                if let OracleVerdict::Mate(minimum) = oracle {
                    assert!(
                        certificate.upper_bound >= minimum as usize,
                        "{name} / {mode_name}"
                    );
                    oracle_active_mates[mode_index] += usize::from(promotions > 0);
                }
            }
            println!("{name}\t{mode_name}\toracle={oracle:?}/{oracle_nodes}\tdfpn={verdict:?}\tvisits={visits}\tpromotions={promotions}\tdag_nodes={dag_nodes}\tdag_bound={dag_bound:?}");
        }
        if promotions_by_mode[1] == 0 && promotions_by_mode[2] > 0 {
            // Until the first FOD defender promotion, the two deterministic
            // searches execute the same attack ordering. FO's zero count
            // therefore identifies FOD's first promotion as defensive.
            first_defender_promotions += 1;
            println!("{name} first_fod_promotion=defender");
        }
    }
    println!("oracle_decided={oracle_decided} definite_agreements={definite_agreements} certificates={certificates} active_certificates={active_certificates:?} oracle_active_mates={oracle_active_mates:?} oracle_active_no_mates={oracle_active_no_mates:?} first_defender_promotions={first_defender_promotions}");
    assert!(oracle_decided >= 12 && definite_agreements >= 30);
    assert!(oracle_active_mates[1] > 0 && oracle_active_mates[2] > 0);
    assert!(oracle_active_no_mates[2] > 0);
    assert!(first_defender_promotions > 0);
}

fn check_stops() {
    let difficult = Board::from_sfen(Z206).unwrap();
    let no_checks = Board::from_sfen("8k/9/9/9/9/9/9/9/9 b - 1").unwrap();
    for (mode_name, mode) in MODES {
        let mut engine = solver(mode, SolveMode::ProofDagOnly, 0);
        let result = engine.solve(&difficult);
        assert_eq!(describe(&result), (Verdict::Unknown, 1));
        assert_eq!(engine.probe_order_promotions(), 0);
        println!("{mode_name} visit_zero {result:?}");

        engine.set_visit_budget(16);
        let result = engine.solve(&difficult);
        assert_eq!(describe(&result), (Verdict::Unknown, 17));
        let promotions = engine.probe_order_promotions();
        assert_eq!(promotions > 0, mode != 0);
        assert!(engine.last_proof_dag().is_none());
        println!("{mode_name} visit_limit {result:?} promotions={promotions}");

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
            let result = engine.solve(&difficult);
            assert_eq!(describe(&result), (Verdict::Unknown, 0));
            assert_eq!(engine.probe_order_promotions(), 0);
            assert!(engine.last_proof_dag().is_none());
            println!("{mode_name} {name} {result:?}");
        }

        for external_cancel in [true, false] {
            let stop = Arc::new(AtomicBool::new(false));
            let trigger = external_cancel.then(|| {
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(80));
                    stop.store(true, Ordering::Relaxed);
                })
            });
            let start = Instant::now();
            let deadline = start
                + if external_cancel {
                    Duration::from_secs(3)
                } else {
                    Duration::from_millis(80)
                };
            engine.set_cancellation(external_cancel.then_some(stop), Some(deadline));
            let result = engine.solve(&difficult);
            let elapsed = start.elapsed();
            if let Some(trigger) = trigger {
                trigger.join().unwrap();
            }
            let (verdict, visits) = describe(&result);
            let promotions = engine.probe_order_promotions();
            assert_eq!(verdict, Verdict::Unknown);
            assert!(visits > 1);
            assert_eq!(promotions > 0, mode != 0);
            assert!(elapsed < Duration::from_secs(1));
            assert!(engine.last_proof_dag().is_none());
            let stop_name = if external_cancel {
                "cancel"
            } else {
                "deadline"
            };
            println!("{mode_name} running_{stop_name} visits={visits} promotions={promotions} elapsed={elapsed:?}");
        }

        engine.set_cancellation(None, None);
        let result = engine.solve(&no_checks);
        assert_eq!(describe(&result), (Verdict::NoMate, 1));
        assert_eq!(engine.probe_order_promotions(), 0);
        println!("{mode_name} reuse_no_checks {result:?} promotions=0");
    }
}

fn main() {
    check_stops();
    check_cases();
}
