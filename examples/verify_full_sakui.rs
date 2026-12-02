//! Step 2 integration verification runner: solves positions in `SolveMode::Full`
//! using the Phase T Stage 4 TT engine + Phase S `ProofDagGuided` minimization,
//! separates `proof_ms` / `post_ms` / `total_ms`, and independently verifies
//! strict `ProofDag`, `mudaai`, and `sakui` (yozume / hi-gentei / all-defences).

use rust_tsume::board::Board;
use rust_tsume::control::Control;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, EstMode, SolveMode};
use rust_tsume::mudaai::verify_line_modulo_controlled;
use rust_tsume::proof::check_proof_dag_for_controlled;
use rust_tsume::sakui::verify_sakui_with_budget;
use rust_tsume::shortest::{DisproofSeedPolicy, MinimizationPolicy};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let problems_path =
        arg_value(&args, "--problems").unwrap_or_else(|| "bench/problems_phase_t.tsv".to_string());
    let skip_csv = arg_value(&args, "--skip").unwrap_or_else(|| "okamura-2004".to_string());
    let skip_set: Vec<&str> = skip_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let only_csv = arg_value(&args, "--only").unwrap_or_default();
    let only_set: Vec<&str> = only_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let deadline_ms: u64 = arg_value(&args, "--deadline-ms")
        .or_else(|| std::env::var("RT_VERIFY_DEADLINE_MS").ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(120_000);
    let sakui_budget: u64 = arg_value(&args, "--sakui-budget")
        .or_else(|| std::env::var("RT_SAKUI_BUDGET").ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(2_000_000);
    let out_path = arg_value(&args, "--out").map(PathBuf::from);

    let raw = std::fs::read_to_string(&problems_path)
        .unwrap_or_else(|e| panic!("failed to read {problems_path}: {e}"));

    let header = "problem,stated_plies,verdict,strict_bound,nominal_pvlen,pv_minimal,visits,nodes,proof_ms,post_ms,total_ms,refine_ms,mudaai_ms,pv_extract_ms,min_iters,min_visits,min_proof_hits,min_disproof_hits,min_ghi_aborts,min_ghi_repairs,dag_ok,dag_nodes,dag_bytes,mudaai_ok,sakui_ms,line_valid,sakui_holds,yozume_ply1,yozume_ply1_unk,higentei_plies,atk_unknown_alts,def_failed_plies,def_unknown_alts,pv_usi";

    let mut out_file = out_path.as_ref().map(|p| {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("failed to create output directory");
        }
        let mut f = File::create(p).expect("failed to create CSV output file");
        writeln!(f, "{header}").expect("failed to write CSV header");
        f
    });

    println!("{header}");

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let pid = cols[0].trim();
        let stated = cols[1].trim();
        let sfen = cols[2].trim();
        if !only_set.is_empty() && !only_set.contains(&pid) {
            continue;
        }
        if skip_set.contains(&pid) {
            continue;
        }

        let board = Board::from_sfen(sfen).unwrap_or_else(|e| panic!("bad sfen for {pid}: {e}"));
        let mut solver = DfpnSolver::new(100_000_000);
        solver.set_use_tt_engine(true);
        solver.set_tt_mb(256);
        solver.set_est_mode(EstMode::Static);
        solver.set_delayed_interpositions(true);
        solver.set_use_dominance(true);
        solver.set_solve_mode(SolveMode::Full);
        solver.set_minimization_policy(MinimizationPolicy::ProofDagGuided);
        solver.set_disproof_seed_policy(DisproofSeedPolicy::Off);
        solver.set_cancellation(
            None,
            Some(Instant::now() + Duration::from_millis(deadline_ms)),
        );

        let t0 = Instant::now();
        let result = solver.solve(&board);
        let total_ms = t0.elapsed().as_millis();
        let proof_ms = solver.last_proof_ms();
        let post_ms = total_ms.saturating_sub(proof_ms);
        let timings = solver.last_timings().clone();
        let sstats = solver.last_shortest_stats().cloned().unwrap_or_default();
        let strict_bound = solver
            .last_proven_upper_bound()
            .map(|b| b as i64)
            .unwrap_or(-1);

        let row = match result {
            DfpnResult::Mate {
                pv,
                visits,
                nodes,
                pv_minimal,
            } => {
                let dag_info = solver.last_proof_dag().map(|dag| {
                    let ok = check_proof_dag_for_controlled(
                        &board,
                        dag,
                        board.turn,
                        &mut Control::unlimited(),
                    ) == Ok(true);
                    (ok, dag.len(), dag.estimated_bytes())
                });
                let (dag_ok, dag_nodes, dag_bytes) = dag_info.unwrap_or((false, 0, 0));
                let mudaai_ok = verify_line_modulo_controlled(
                    &board,
                    &pv,
                    board.turn,
                    &mut Control::unlimited(),
                ) == Ok(true);
                let pv_usi = pv.iter().map(|m| m.to_usi()).collect::<Vec<_>>().join(" ");
                eprintln!(
                    "SOLVE\tproblem={pid}\tstated={stated}\tstrict={strict_bound}\tnominal={}\tpv_min={}\tproof_ms={proof_ms}\tpost_ms={post_ms}\ttotal_ms={total_ms}\tdag_ok={}\tmudaai_ok={}\tpv={pv_usi}",
                    pv.len(),
                    usize::from(pv_minimal),
                    usize::from(dag_ok),
                    usize::from(mudaai_ok),
                );

                let ts = Instant::now();
                let report = verify_sakui_with_budget(&board, &pv, sakui_budget);
                let sakui_ms = ts.elapsed().as_millis();

                let yozume_ply1 = report
                    .attackers
                    .first()
                    .map_or(0, |a| a.mating_alternatives);
                let yozume_ply1_unk = report
                    .attackers
                    .first()
                    .map_or(0, |a| a.unknown_alternatives);
                let higentei_plies = report
                    .attackers
                    .iter()
                    .skip(1)
                    .filter(|a| a.mating_alternatives > 0)
                    .count();
                let atk_unknown_alts: usize = report
                    .attackers
                    .iter()
                    .map(|a| a.unknown_alternatives)
                    .sum();
                let def_failed_plies = report
                    .defences
                    .iter()
                    .filter(|d| d.mating_alternatives + d.unknown_alternatives < d.alternatives)
                    .count();
                let def_unknown_alts: usize =
                    report.defences.iter().map(|d| d.unknown_alternatives).sum();

                format!(
                    "{pid},{stated},mate,{strict_bound},{},{},{visits},{nodes},{proof_ms},{post_ms},{total_ms},{:.2},{:.2},{:.2},{},{},{},{},{},{},{},{dag_nodes},{dag_bytes},{},{sakui_ms},{},{},{yozume_ply1},{yozume_ply1_unk},{higentei_plies},{atk_unknown_alts},{def_failed_plies},{def_unknown_alts},{pv_usi}",
                    pv.len(),
                    usize::from(pv_minimal),
                    timings.refine_andor_us as f64 / 1000.0,
                    timings.mudaai_filter_us as f64 / 1000.0,
                    timings.pv_extract_us as f64 / 1000.0,
                    sstats.iterations,
                    sstats.bounded_visits,
                    sstats.proof_reuse_hits,
                    sstats.disproof_reuse_hits,
                    sstats.ghi_aborts,
                    sstats.ghi_repairs,
                    usize::from(dag_ok),
                    usize::from(mudaai_ok),
                    usize::from(report.line_valid),
                    usize::from(report.holds),
                )
            }
            DfpnResult::NoMate { visits, nodes } => {
                format!(
                    "{pid},{stated},nomate,-1,-1,0,{visits},{nodes},{proof_ms},{post_ms},{total_ms},0.00,0.00,0.00,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,"
                )
            }
            DfpnResult::Unknown { visits, nodes } => {
                format!(
                    "{pid},{stated},unknown,{strict_bound},-1,0,{visits},{nodes},{proof_ms},{post_ms},{total_ms},{:.2},{:.2},{:.2},{},{},{},{},{},{},0,0,0,0,0,0,0,0,0,0,0,0,0,",
                    timings.refine_andor_us as f64 / 1000.0,
                    timings.mudaai_filter_us as f64 / 1000.0,
                    timings.pv_extract_us as f64 / 1000.0,
                    sstats.iterations,
                    sstats.bounded_visits,
                    sstats.proof_reuse_hits,
                    sstats.disproof_reuse_hits,
                    sstats.ghi_aborts,
                    sstats.ghi_repairs,
                )
            }
        };

        println!("{row}");
        if let Some(f) = out_file.as_mut() {
            writeln!(f, "{row}").expect("failed to write CSV row");
            f.flush().expect("failed to flush CSV");
        }
    }
}
