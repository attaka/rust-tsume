//! L2 factorized-measurement runner (Issue #19; extends the L1 runner).
//! One process solves one position and prints the L1 counters, the
//! final arena scan / memory breakdown, and the progress trace.
//!
//! Configuration comes from the environment:
//!   L1_SFEN            position (required)
//!   L1_DEADLINE_MS     solver deadline (default 120000)
//!   L1_ARENA_CAP       arena node cap override (default: solver default)
//!   L1_SOLVE_MODE      proof_only | proof_dag_only | full (default proof_only)
//!   L1_TT_ENGINE       1 = fixed-memory TT engine
//!   L1_TT_MB           TT size in MiB (default 256)
//!   L1_ON              0 = instrumentation disabled (overhead baseline)
//!   RT_EST_MODE / RT_EST_BUDGET / RT_DELAYED_INTER
//!                      estimation knobs read by `DfpnSolver::new`
use rust_tsume::board::Board;
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
use std::time::{Duration, Instant};

fn peak_rss_kb() -> u64 {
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

fn env_u64(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let sfen = std::env::var("L1_SFEN").expect("L1_SFEN is required");
    let deadline_ms = env_u64("L1_DEADLINE_MS", 120_000);
    let visit_budget = env_u64("L1_VISIT_BUDGET", 100_000_000);
    let l1_on = std::env::var("L1_ON").map(|v| v != "0").unwrap_or(true);
    let tt_engine = std::env::var("L1_TT_ENGINE").map(|v| v == "1").unwrap_or(false);
    let solve_mode = match std::env::var("L1_SOLVE_MODE").ok().as_deref() {
        Some("full") => SolveMode::Full,
        Some("proof_dag_only") => SolveMode::ProofDagOnly,
        _ => SolveMode::ProofOnly,
    };

    let mut solver = DfpnSolver::new(visit_budget);
    if let Ok(cap) = std::env::var("L1_ARENA_CAP") {
        if let Ok(cap) = cap.parse::<usize>() {
            solver.set_arena_cap(cap);
        }
    }
    solver.set_solve_mode(solve_mode);
    if tt_engine {
        solver.set_use_tt_engine(true);
        solver.set_tt_mb(env_u64("L1_TT_MB", 256) as usize);
    }
    solver.set_l1_enabled(l1_on);
    solver.set_cancellation(
        None,
        Some(Instant::now() + Duration::from_millis(deadline_ms)),
    );

    let board = Board::from_sfen(&sfen).expect("invalid SFEN");
    let t0 = Instant::now();
    let result = solver.solve(&board);
    let wall_ms = t0.elapsed().as_millis();
    let (verdict, pvlen) = match &result {
        DfpnResult::Mate { pv, .. } => ("mate", pv.len() as i64),
        DfpnResult::NoMate { .. } => ("nomate", -1),
        DfpnResult::Unknown { .. } => ("unknown", -1),
    };
    let (visits, nodes) = match &result {
        DfpnResult::Mate { visits, nodes, .. }
        | DfpnResult::NoMate { visits, nodes }
        | DfpnResult::Unknown { visits, nodes } => (*visits, *nodes),
    };
    let tm = solver.last_timings().clone();
    println!(
        "L1M\tverdict={verdict}\tpvlen={pvlen}\twall_ms={wall_ms}\tproof_ms={}\ttotal_us={}\tvisits={visits}\tnodes={nodes}\test_nodes={}\tmax_depth={}\thd_unshared={}\tdom_hits={}\tpeak_rss_kb={}",
        solver.last_proof_ms(),
        tm.total_us,
        solver.est_nodes(),
        solver.max_depth(),
        solver.hd_unshared(),
        solver.dominance_hits(),
        peak_rss_kb(),
    );
    println!(
        "L1TIME\tproof_search_us={}\tharvest_extract_us={}\tharvest_verify_us={}\tpv_extract_us={}\trefine_andor_us={}\tmudaai_filter_us={}\troot_pp_lookup_us={}\tproof_dag_nodes={}\tproof_dag_bytes={}\test_proofs_stored={}",
        tm.proof_search_us,
        tm.pp_harvest_extract_us,
        tm.pp_harvest_verify_us,
        tm.pv_extract_us,
        tm.refine_andor_us,
        tm.mudaai_filter_us,
        tm.root_pp_lookup_us,
        tm.proof_dag_nodes,
        tm.proof_dag_bytes,
        tm.est_proofs_stored,
    );
    if l1_on {
        let s = solver.l1_stats().clone();
        println!(
            "L1S\tmake_child_calls={}\tlinks_existing={}\tlinks_existing_proven={}\tlinks_existing_disproven={}\tcreated_registered={}\tcreated_unreg_repetition={}\tcreated_unreg_hd={}\tcreated_unreg_collision={}\tnode_revisits={}\texpansions={}\tbatch_calls={}\tagg_passes={}\tagg_edge_reads={}\tagg_shared_reads={}\tcycle_guard_skips={}\tdescents={}\tdescents_no_change={}\ttt_store_skipped_hd={}\thd_disproof_at_return={}\thd_proof_at_return={}",
            s.make_child_calls,
            s.links_existing,
            s.links_existing_proven,
            s.links_existing_disproven,
            s.created_registered,
            s.created_unreg_repetition,
            s.created_unreg_hd,
            s.created_unreg_collision,
            s.node_revisits,
            s.expansions,
            s.batch_calls,
            s.agg_passes,
            s.agg_edge_reads,
            s.agg_shared_reads,
            s.cycle_guard_skips,
            s.descents,
            s.descents_no_change,
            s.tt_store_skipped_hd,
            s.hd_disproof_at_return,
            s.hd_proof_at_return,
        );
        for tp in &s.trace {
            println!(
                "L1T\tvisits={}\tarena={}\tproven={}\tdisproven={}\troot_pn={}\troot_dn={}\tmax_depth={}",
                tp.visits, tp.arena, tp.proven, tp.disproven, tp.root_pn, tp.root_dn, tp.max_depth,
            );
        }
        let r = solver.l1_report();
        println!(
            "L1R\tnodes_len={}\tnodes_cap={}\tsize_node={}\tsize_board={}\tsize_move={}\tsize_dom_entry={}\tbytes_nodes_vec={}\tedges_len={}\tedges_cap={}\tbytes_edges={}\tmoves_len={}\tmoves_cap={}\tbytes_moves={}\tindex_len={}\tindex_cap={}\tbytes_index_est={}\ttt_len={}\ttt_cap={}\tbytes_tt_est={}\tdom_keys={}\tdom_entries={}\tbytes_dom={}\tproven_leaves_len={}\tbytes_proven_leaves={}\tand_inter_entries={}\tproof_dag_nodes={}\tproof_dag_bytes={}\tppt_entries={}\tbytes_l1_aux={}\tshared_nodes={}\tmax_indeg={}\tredundant_edges={}\tdup_nodes={}\tdup_nodes_proven={}\tdup_nodes_disproven={}\thd_nodes_final={}\tproven_total={}\tdisproven_total={}\texpanded_nodes={}\tunexpanded_nodes={}\tterminal_nodes={}\tunique_visited={}\tmax_node_visits={}\tnodes_visited_ge10={}\tnodes_visited_ge100={}",
            r.nodes_len,
            r.nodes_cap,
            r.size_node,
            r.size_board,
            r.size_move,
            r.size_dom_entry,
            r.bytes_nodes_vec,
            r.edges_len,
            r.edges_cap,
            r.bytes_edges,
            r.moves_len,
            r.moves_cap,
            r.bytes_moves,
            r.index_len,
            r.index_cap,
            r.bytes_index_est,
            r.tt_len,
            r.tt_cap,
            r.bytes_tt_est,
            r.dom_keys,
            r.dom_entries,
            r.bytes_dom,
            r.proven_leaves_len,
            r.bytes_proven_leaves,
            r.and_inter_entries,
            r.proof_dag_nodes,
            r.proof_dag_bytes,
            r.ppt_entries,
            r.bytes_l1_aux,
            r.shared_nodes,
            r.max_indeg,
            r.redundant_edges,
            r.dup_nodes,
            r.dup_nodes_proven,
            r.dup_nodes_disproven,
            r.hd_nodes_final,
            r.proven_total,
            r.disproven_total,
            r.expanded_nodes,
            r.unexpanded_nodes,
            r.terminal_nodes,
            r.unique_visited,
            r.max_node_visits,
            r.nodes_visited_ge10,
            r.nodes_visited_ge100,
        );
        if let Some(tt) = solver.l1_tt_stats() {
            println!(
                "L1TT\tlookups={}\thits={}\tmisses={}\tmiss_after_eviction={}\tstores={}\tstore_new={}\tstore_replace_same_key={}\tevictions={}",
                tt.lookups,
                tt.hits,
                tt.misses,
                tt.miss_after_eviction,
                tt.stores,
                tt.store_new,
                tt.store_replace_same_key,
                tt.evictions,
            );
        }
    }
    if l1_on {
        let z = solver.l2_stats();
        println!(
            "L2S\tt_child_clone_ns={}\tchild_clone_calls={}\tchild_clone_elems={}\tt_agg_ns={}\tt_hd_scan_ns={}\tt_select_ns={}\tt_mc_parent_clone_ns={}\tt_mc_apply_ns={}\tt_mc_index_ns={}\tt_mc_eval_ns={}\tt_mc_ppt_ns={}\tpath_contains_calls={}\tpath_scan_elems={}\tlinks_to_expanded={}\tlinks_to_unexpanded={}\tlinks_to_terminal={}\tboard_clones_expansion={}\tboard_clones_tt_store={}",
            z.t_child_clone_ns, z.child_clone_calls, z.child_clone_elems,
            z.t_agg_ns, z.t_hd_scan_ns, z.t_select_ns,
            z.t_mc_parent_clone_ns, z.t_mc_apply_ns, z.t_mc_index_ns,
            z.t_mc_eval_ns, z.t_mc_ppt_ns,
            z.path_contains_calls, z.path_scan_elems,
            z.links_to_expanded, z.links_to_unexpanded, z.links_to_terminal,
            z.board_clones_expansion, z.board_clones_tt_store,
        );
        let r = solver.l1_report();
        println!(
            "L2R\tfate_expanded={}\tfate_visited_unexpanded={}\tfate_read_unexpanded={}\tfate_terminal_unvisited={}\tfate_untouched={}",
            r.fate_expanded, r.fate_visited_unexpanded, r.fate_read_unexpanded,
            r.fate_terminal_unvisited, r.fate_untouched,
        );
        if let Some(tt) = solver.l1_tt_stats() {
            println!(
                "L2TT\trederive_episodes={}\trederive_visits={}\trederive_max={}\trederive_b0={}\trederive_b10={}\trederive_b100={}\trederive_b1000={}\trederive_bbig={}\trederive_episodes_all={}\trederive_visits_gross={}\ttt_policy={}",
                tt.rederive_episodes, tt.rederive_visits, tt.rederive_max,
                tt.rederive_b0, tt.rederive_b10, tt.rederive_b100,
                tt.rederive_b1000, tt.rederive_bbig, tt.rederive_episodes_all,
                tt.rederive_visits_gross, tt.tt_policy,
            );
        }
    }
    use std::io::Write;
    std::io::stdout().flush().unwrap();
}
