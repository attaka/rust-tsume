//! Single-position df-pn runner for the benchmark driver (`bench/run_matrix.py`).
//! One process solves one position, so every invocation is a cold start for
//! process-level caches; with `RT_BENCH_REPEAT=1` the same solver solves the
//! position a second time and the second line is labelled `phase=warm`.
//!
//! Configuration comes from the environment:
//!   RT_BENCH_PRINT_DEFAULTS    1 = print compiled default caps and exit
//!   RT_BENCH_SFEN              position (required unless printing defaults)
//!   RT_BENCH_DEADLINE_MS       per-solve solver deadline (default 60000)
//!   RT_BENCH_PROOF_ONLY        1 = ProofOnly mode (no refinement/filter)
//!   RT_BENCH_SOLVE_MODE        full | proof_only | proof_dag_only
//!   RT_BENCH_PRINT_PV          1 = print raw PV and mudaai-filtered PV lines
//!   RT_BENCH_REPEAT            1 = solve twice, second line phase=warm
//!   RT_BENCH_DOMINANCE         0 = disable dominance pruning (default 1)
//!   RT_BENCH_KEEP_PROOFS       0 = disable retained estimate proofs (default 1)
//!   RT_BENCH_MIN_POLICY        guided | kh | legacy (default guided)
//!   RT_BENCH_DISPROOF_SEED     off | certified (default off)
//!   RT_BENCH_VISIT_BUDGET      visit budget per solve (default 100000000)
//!   RT_BENCH_ROOT_REBUILD_NODES  override root rebuild node budget (`0` disables)
//!   RT_BENCH_ROOT_REBUILD_MS     override root rebuild time cap in ms (`none` = None)
//!   RT_EST_DEPTH / RT_EST_BUDGET / RT_EST_LAZY   estimation knobs
//!   RT_EST_MODE                legacy | static | adaptive (default legacy)
//!   RT_DELAYED_INTER           1 = group/defer redundant AND drop interpositions
//!   RT_TT_ENGINE               1 = fixed-memory 8-way compact TT df-pn+ engine
//!   RT_TT_MB                   TT size in MiB when RT_TT_ENGINE=1 (default 256)
//!   RT_DFPN_PROFILE            1 = profile split on stderr
//!
//! BENCH1 length fields (Issue #55, C2 two-tier output): all lengths are
//! labelled by their counting basis. `pvlen_line` is the length of the PV
//! returned by the solver: in Full mode that is the mudaai-filtered line
//! (a modulo count), in ProofOnly / ProofDagOnly modes it is a strict
//! witness line (a strict count). It is one line's length, never a
//! certified game value. `proven_bound_strict` is the certified upper
//! bound on the strict mate length (-1 when no bound was proven); with
//! `pv_minimal=1` it is the exact strict value. A filtered PV length
//! (`FILTERED_PV len_modulo`) must never be reported as a nominal value.
//! `nominal_certified` carries the two-sided nominal certification result
//! (mate at n with a modulo-verified PV, plus no mate within n-2): it is
//! the certified value when such a certification was performed and passed,
//! and `uncertified` otherwise. bench_one never performs nominal
//! certification, so it always reports `nominal_certified=uncertified`.
use rust_tsume::board::Board;
use rust_tsume::control::{Control, StopReason};
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, EstMode, SolveMode};
use rust_tsume::shortest::{DisproofSeedPolicy, MinimizationPolicy};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
fn peak_rss_kb() -> u64 {
    #[repr(C)]
    struct Rusage {
        _utime: [i64; 2],
        _stime: [i64; 2],
        ru_maxrss: isize,
        _rest: [isize; 13],
    }
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }
    let mut usage = std::mem::MaybeUninit::<Rusage>::zeroed();
    let rc = unsafe { getrusage(0, usage.as_mut_ptr()) };
    if rc == 0 {
        let usage = unsafe { usage.assume_init() };
        // On macOS, ru_maxrss is reported in bytes.
        (usage.ru_maxrss.max(0) as u64) / 1024
    } else {
        0
    }
}

#[cfg(not(target_os = "macos"))]
fn peak_rss_kb() -> u64 {
    // Linux VmHWM (peak resident set size of this process in KiB).
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmHWM:") {
                return rest
                    .trim()
                    .trim_end_matches(" kB")
                    .trim()
                    .parse()
                    .unwrap_or(0);
            }
        }
    }
    0
}

fn fmt_ms(us: u64) -> String {
    format!("{:.2}", us as f64 / 1000.0)
}

fn stop_reason_label(reason: Option<StopReason>) -> &'static str {
    match reason {
        None => "none",
        Some(StopReason::NodeBudget) => "node_budget",
        Some(StopReason::Deadline) => "deadline",
        Some(StopReason::Cancelled) => "cancelled",
        Some(StopReason::MemoryBudget) => "memory_budget",
    }
}

fn main() {
    let visit_budget: u64 = std::env::var("RT_BENCH_VISIT_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000_000);
    let mut solver = DfpnSolver::new(visit_budget);

    let mut rrb = solver.root_rebuild_budget();
    let mut rrb_overridden = false;
    if let Ok(v) = std::env::var("RT_BENCH_ROOT_REBUILD_NODES") {
        if let Ok(n) = v.parse::<u64>() {
            rrb.max_nodes = n;
            rrb_overridden = true;
        }
    }
    if let Ok(v) = std::env::var("RT_BENCH_ROOT_REBUILD_MS") {
        if v.is_empty() || v.eq_ignore_ascii_case("none") {
            rrb.max_ms = None;
            rrb_overridden = true;
        } else if let Ok(ms) = v.parse::<u64>() {
            rrb.max_ms = Some(ms);
            rrb_overridden = true;
        }
    }
    if rrb_overridden {
        solver.set_root_rebuild_budget(rrb);
    }

    let eff_rrb = solver.root_rebuild_budget();
    let rrb_ms_cap: i64 = eff_rrb.max_ms.map(|m| m as i64).unwrap_or(-1);

    if std::env::var("RT_BENCH_PRINT_DEFAULTS").as_deref() == Ok("1") {
        println!(
            "DEFAULTS\troot_rebuild_nodes={}\troot_rebuild_ms_cap={rrb_ms_cap}",
            eff_rrb.max_nodes
        );
        return;
    }

    let sfen = std::env::var("RT_BENCH_SFEN").expect("RT_BENCH_SFEN is required");
    let deadline_ms: u64 = std::env::var("RT_BENCH_DEADLINE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60_000);
    let proof_only = std::env::var("RT_BENCH_PROOF_ONLY")
        .map(|v| v == "1")
        .unwrap_or(false);
    let solve_mode = match std::env::var("RT_BENCH_SOLVE_MODE")
        .ok()
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("proof_only") => SolveMode::ProofOnly,
        Some("proof_dag_only") => SolveMode::ProofDagOnly,
        Some("full") => SolveMode::Full,
        _ if proof_only => SolveMode::ProofOnly,
        _ => SolveMode::Full,
    };
    let print_pv = std::env::var("RT_BENCH_PRINT_PV")
        .map(|v| v == "1")
        .unwrap_or(false);
    let repeat = std::env::var("RT_BENCH_REPEAT")
        .map(|v| v == "1")
        .unwrap_or(false);
    let dominance = std::env::var("RT_BENCH_DOMINANCE")
        .map(|v| v != "0")
        .unwrap_or(true);
    let keep_proofs = std::env::var("RT_BENCH_KEEP_PROOFS")
        .map(|v| v != "0")
        .unwrap_or(true);
    let (min_policy, min_policy_label) = match std::env::var("RT_BENCH_MIN_POLICY")
        .ok()
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("kh") => (MinimizationPolicy::KhBoundedDfpn, "kh"),
        Some("legacy") => (MinimizationPolicy::LegacyAndOr, "legacy"),
        Some("guided") | None | Some("") => (MinimizationPolicy::ProofDagGuided, "guided"),
        Some(other) => panic!("unknown RT_BENCH_MIN_POLICY={other:?}"),
    };
    let (disproof_seed, disproof_seed_label) = match std::env::var("RT_BENCH_DISPROOF_SEED")
        .ok()
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("certified") => (DisproofSeedPolicy::CertifiedAcyclic, "certified"),
        Some("off") | None | Some("") => (DisproofSeedPolicy::Off, "off"),
        Some(other) => panic!("unknown RT_BENCH_DISPROOF_SEED={other:?}"),
    };

    let board = Board::from_sfen(&sfen).expect("invalid SFEN");
    solver.set_solve_mode(solve_mode);
    solver.set_use_dominance(dominance);
    solver.set_keep_proofs(keep_proofs);
    solver.set_minimization_policy(min_policy);
    solver.set_disproof_seed_policy(disproof_seed);

    let phases: &[&str] = if repeat { &["cold", "warm"] } else { &["cold"] };
    for phase in phases {
        solver.set_cancellation(
            None,
            Some(Instant::now() + Duration::from_millis(deadline_ms)),
        );
        let hits_before = solver.proof_pieces_hits();
        let t0 = Instant::now();
        let result = solver.solve(&board);
        let total_ms = t0.elapsed().as_millis();
        let proof_ms = solver.last_proof_ms();
        let timings = solver.last_timings().clone();
        let proven_bound = solver
            .last_proven_upper_bound()
            .map(|b| b as i64)
            .unwrap_or(-1);
        let (verdict, pvlen, pv_minimal) = match &result {
            DfpnResult::Mate { pv, pv_minimal, .. } => {
                ("mate", pv.len() as i64, usize::from(*pv_minimal))
            }
            DfpnResult::NoMate { .. } => ("nomate", -1, 0),
            DfpnResult::Unknown { .. } => ("unknown", -1, 0),
        };
        let (visits, nodes) = match &result {
            DfpnResult::Mate { visits, nodes, .. }
            | DfpnResult::NoMate { visits, nodes }
            | DfpnResult::Unknown { visits, nodes } => (*visits, *nodes),
        };
        let pp_hits_delta = solver.proof_pieces_hits() - hits_before;
        let warm_pp_hit = usize::from(pp_hits_delta > 0 && visits == 0);
        let has_exact_dag = usize::from(solver.last_proof_dag().is_some());
        let (generated, hits) = solver.estimate_movegen_counts();
        let sstats = solver.last_shortest_stats().cloned().unwrap_or_default();
        let depth_str = timings
            .tt_depth_visits
            .iter()
            .enumerate()
            .filter(|(_, &n)| n > 0)
            .map(|(d, &n)| format!("{d}:{n}"))
            .collect::<Vec<_>>()
            .join(",");
        let est_depth_str = timings
            .tt_est_calls_by_depth
            .iter()
            .enumerate()
            .filter(|(_, &n)| n > 0)
            .map(|(d, &n)| format!("{d}:{n}"))
            .collect::<Vec<_>>()
            .join(",");
        let est_ns_depth_str = timings
            .tt_est_ns_by_depth
            .iter()
            .enumerate()
            .filter(|(_, &n)| n > 0)
            .map(|(d, &n)| format!("{d}:{}", n / 1000))
            .collect::<Vec<_>>()
            .join(",");
        let trace_str = timings
            .tt_pn_trace
            .iter()
            .map(|(ms, pn, dn)| format!("{ms}:{pn}:{dn}"))
            .collect::<Vec<_>>()
            .join(",");
        let probe_hist_str = |arr: &[u64]| {
            arr.iter()
                .enumerate()
                .filter(|(_, &n)| n > 0)
                .map(|(d, &n)| format!("{d}:{n}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let probe_calls_by_ply_str = probe_hist_str(&timings.tt_probe_calls_by_ply);
        let probe_exp_by_ply_str = probe_hist_str(&timings.tt_probe_exp_by_ply);
        let probe_exp_by_probe_ply_str = probe_hist_str(&timings.tt_probe_exp_by_probe_ply);
        let probe_exhausted_at_visits: i64 = timings
            .tt_probe_exhausted_at_visits
            .map(|v| v as i64)
            .unwrap_or(-1);
        let probe_exhausted_at_ms: i64 = timings
            .tt_probe_exhausted_at_ms
            .map(|v| v as i64)
            .unwrap_or(-1);
        let est_mode_label = match solver.est_mode() {
            EstMode::Legacy => "legacy",
            EstMode::Static => "static",
            EstMode::Adaptive => "adaptive",
        };
        let delayed_inter = usize::from(solver.delayed_interpositions());
        let tt_engine = usize::from(solver.use_tt_engine());
        println!(
            "BENCH1\tphase={phase}\tmin_policy={min_policy_label}\tdisproof_seed={disproof_seed_label}\test_mode={est_mode_label}\tdelayed_inter={delayed_inter}\ttt_engine={tt_engine}\tmin_iters={}\tmin_visits={}\tmin_proof_hits={}\tmin_disproof_hits={}\tmin_ghi_aborts={}\tmin_ghi_repairs={}\tmin_seeded_disproofs={}\test_generated={generated}\tfrontier_hits={hits}\tverdict={verdict}\tpvlen_line={pvlen}\tproven_bound_strict={proven_bound}\tnominal_certified=uncertified\tpv_minimal={pv_minimal}\troot_rebuild_nodes={}\troot_rebuild_ms_cap={rrb_ms_cap}\tkeep_proofs={}\thas_exact_dag={has_exact_dag}\tproof_ms={proof_ms}\ttotal_ms={total_ms}\tpost_ms={}\troot_pp_ms={}\tharvest_extract_ms={}\tharvest_verify_ms={}\troot_rebuild_ms={}\troot_verify_ms={}\trebuild_used_nodes={}\trebuild_calls={}\trebuild_memo_hits={}\trebuild_clone_calls={}\trebuild_clone_nodes={}\trebuild_clone_ms={}\trebuild_movegen_ms={}\trebuild_sfen_ms={}\trebuild_stop={}\tpv_extract_ms={}\trefine_andor_ms={}\tmudaai_filter_ms={}\tpp_harvested={}\tpp_root_rebuilt={}\troot_extracted_direct={}\tproof_dag_nodes={}\tproof_dag_bytes={}\test_proofs_stored={}\twarm_pp_hit={warm_pp_hit}\test_nodes={}\tmax_depth={}\tvisits={visits}\tnodes={nodes}\tdom_hits={}\tpp_hits={pp_hits_delta}\tpeak_rss_kb={}\ttt_hits={}\ttt_misses={}\ttt_stores={}\ttt_replacements={}\ttt_est_calls={}\ttt_est_ms={}\tt_depth_visits={}\tt_est_calls_by_depth={}\tt_est_us_by_depth={}\tt_pn_trace={}\tprobe_mode={}\tprobe_calls={}\tprobe_expansions={}\tprobe_moves={}\tprobe_ms={}\tprobe_terminals={}\tprobe_fb_revisit={}\tprobe_fb_cutoff={}\tprobe_fb_budget={}\tprobe_global_exhausted={}\tprobe_groups={}\tprobe_groups_disc={}\tprobe_rank_changed={}\tprobe_calls_by_ply={}\tprobe_exp_by_ply={}\tprobe_exp_by_probe_ply={}\tprobe_exhausted_at_visits={}\tprobe_exhausted_at_ms={}\tprobe_skip_parent_budget={}\tprobe_skip_global_budget={}\tprobe_truncated_calls={}\tprobe_distinct_states={}\tprobe_reprobes={}",
            sstats.iterations,
            sstats.bounded_visits,
            sstats.proof_reuse_hits,
            sstats.disproof_reuse_hits,
            sstats.ghi_aborts,
            sstats.ghi_repairs,
            sstats.seeded_disproofs,
            eff_rrb.max_nodes,
            usize::from(keep_proofs),
            total_ms.saturating_sub(proof_ms),
            fmt_ms(timings.root_pp_lookup_us),
            fmt_ms(timings.pp_harvest_extract_us),
            fmt_ms(timings.pp_harvest_verify_us),
            fmt_ms(timings.pp_root_rebuild_us),
            fmt_ms(timings.pp_root_verify_us),
            timings.pp_root_rebuild_nodes,
            timings.pp_root_rebuild_calls,
            timings.pp_root_rebuild_memo_hits,
            timings.pp_root_rebuild_clone_calls,
            timings.pp_root_rebuild_clone_nodes,
            fmt_ms(timings.pp_root_rebuild_clone_us),
            fmt_ms(timings.pp_root_rebuild_movegen_us),
            fmt_ms(timings.pp_root_rebuild_sfen_us),
            stop_reason_label(timings.pp_root_rebuild_stop),
            fmt_ms(timings.pv_extract_us),
            fmt_ms(timings.refine_andor_us),
            fmt_ms(timings.mudaai_filter_us),
            timings.pp_harvested,
            usize::from(timings.pp_root_rebuilt),
            usize::from(timings.pp_root_extracted_direct),
            timings.proof_dag_nodes,
            timings.proof_dag_bytes,
            timings.est_proofs_stored,
            solver.est_nodes(),
            solver.max_depth(),
            solver.dominance_hits(),
            peak_rss_kb(),
            timings.tt_hits,
            timings.tt_misses,
            timings.tt_stores,
            timings.tt_replacements,
            timings.tt_est_calls,
            fmt_ms(timings.tt_est_ns / 1000),
            depth_str,
            est_depth_str,
            est_ns_depth_str,
            trace_str,
            timings.tt_probe_mode,
            timings.tt_probe_calls,
            timings.tt_probe_expansions,
            timings.tt_probe_moves,
            fmt_ms(timings.tt_probe_ns / 1000),
            timings.tt_probe_terminals,
            timings.tt_probe_fb_revisit,
            timings.tt_probe_fb_cutoff,
            timings.tt_probe_fb_budget,
            usize::from(timings.tt_probe_global_exhausted),
            timings.tt_probe_groups,
            timings.tt_probe_groups_disc,
            timings.tt_probe_rank_changed,
            probe_calls_by_ply_str,
            probe_exp_by_ply_str,
            probe_exp_by_probe_ply_str,
            probe_exhausted_at_visits,
            probe_exhausted_at_ms,
            timings.tt_probe_skip_parent_budget,
            timings.tt_probe_skip_global_budget,
            timings.tt_probe_truncated_calls,
            timings.tt_probe_distinct_states,
            timings.tt_probe_reprobes,
        );
        if print_pv {
            if let DfpnResult::Mate { pv, .. } = &result {
                let raw_usi: Vec<String> = pv.iter().map(|m| m.to_usi()).collect();
                println!("PV\tlen_line={}\t{}", pv.len(), raw_usi.join(" "));
                let tf = Instant::now();
                let mut f_ctl = Control::unlimited();
                let (filtered, removed) =
                    rust_tsume::mudaai::filter_pv_controlled(&board, pv, &mut f_ctl)
                        .unwrap_or_else(|_| (pv.clone(), 0));
                let mut v_ctl = Control::unlimited();
                let verified = rust_tsume::mudaai::verify_line_modulo_controlled(
                    &board, &filtered, board.turn, &mut v_ctl,
                )
                .unwrap_or(false);
                let filter_us = tf.elapsed().as_micros() as u64;
                let filt_usi: Vec<String> = filtered.iter().map(|m| m.to_usi()).collect();
                println!(
                    "FILTERED_PV\tlen_modulo={}\tremoved={removed}\tverified={}\tfilter_ms={}\t{}",
                    filtered.len(),
                    usize::from(verified),
                    fmt_ms(filter_us),
                    filt_usi.join(" "),
                );
            }
        }
        use std::io::Write;
        std::io::stdout().flush().unwrap();
    }
}
