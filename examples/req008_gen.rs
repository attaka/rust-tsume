//! REQ-008 generation runner: build a structured v2 analysis record for one
//! composed line and write the record plus the generation details as JSON.
//!
//! Usage:
//!   req008_gen --sfen <SFEN> --line "B*9d G*8e ..." --work-id z123 \
//!       [--analysis-mode rigorous|fast] \
//!       [--fast-exact-policy skip|cap:<leaves>] \
//!       [--stop-on-first-defect] \
//!       --fast 2000000 [--ply-fast 6=250000 ...] \
//!       [--branch-nodes 100000000] \
//!       --out record.json --details details.json
//!
//! When `--analysis-mode` is omitted, defaults to `rigorous` (D1) and logs the
//! active mode to stderr; never silently downgrades to `fast`.

use rust_tsume::analysis_gen::{
    analyze_composed_line_fast, analyze_composed_line_rigorous, scan_json,
};
use rust_tsume::analysis_mode::{
    AnalysisMode, FastAnalysisConfig, FastExactBranchPolicy, RigorousAnalysisConfig,
};
use rust_tsume::board::{Board, Move};
use rust_tsume::convention::ConventionRuleset;
use rust_tsume::sakui::{AltBudgetPlan, PlyBudget};

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn die_usage(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(2);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let sfen = arg_value(&args, "--sfen").expect("--sfen required");
    let line_str = arg_value(&args, "--line").expect("--line required");
    let work_id = arg_value(&args, "--work-id").expect("--work-id required");
    let out_path = arg_value(&args, "--out").expect("--out required");
    let details_path = arg_value(&args, "--details").expect("--details required");
    let fast: u64 = arg_value(&args, "--fast")
        .map(|v| v.parse().expect("--fast must be a number"))
        .unwrap_or(2_000_000);

    let requested_mode = arg_value(&args, "--analysis-mode").map(|raw| {
        AnalysisMode::parse_mode(&raw)
            .unwrap_or_else(|| die_usage(&format!("invalid --analysis-mode: {raw}")))
    });
    let fast_policy = arg_value(&args, "--fast-exact-policy").map(|raw| {
        if raw == "skip" {
            FastExactBranchPolicy::Skip
        } else if let Some(rest) = raw.strip_prefix("cap:") {
            let max_leaves: u64 = rest
                .parse()
                .unwrap_or_else(|_| die_usage(&format!("invalid --fast-exact-policy: {raw}")));
            FastExactBranchPolicy::Cap {
                max_leaves,
                max_nodes: max_leaves.saturating_mul(10),
            }
        } else {
            die_usage(&format!("invalid --fast-exact-policy: {raw}"))
        }
    });
    let stop_on_first_defect = has_flag(&args, "--stop-on-first-defect");
    if (fast_policy.is_some() || stop_on_first_defect) && requested_mode != Some(AnalysisMode::Fast)
    {
        die_usage("--fast-exact-policy and --stop-on-first-defect require --analysis-mode fast");
    }

    let board = Board::from_sfen(&sfen).expect("SFEN must parse");
    let line: Vec<Move> = line_str
        .split_whitespace()
        .map(|t| Move::from_usi(t).unwrap_or_else(|| panic!("bad USI move: {t}")))
        .collect();

    let mut plan = AltBudgetPlan::uniform(fast);
    for w in args.windows(2) {
        if w[0] == "--ply-fast" {
            let (ply, nodes) = w[1].split_once('=').expect("--ply-fast must be ply=nodes");
            plan.per_ply.push((
                ply.parse().expect("ply must be a number"),
                PlyBudget {
                    fast_nodes: nodes.parse().expect("nodes must be a number"),
                    decider_multiplier: 64,
                },
            ));
        }
    }

    let branch_node_limit = arg_value(&args, "--branch-nodes")
        .map(|v| v.parse().expect("--branch-nodes must be a number"))
        .unwrap_or(4_000_000);

    let (mode, explicit) = match requested_mode {
        Some(m) => (m, true),
        None => (AnalysisMode::Rigorous, false),
    };
    eprintln!(
        "[req008_gen] analysis_mode={} ({})",
        mode.as_str(),
        if explicit { "explicit" } else { "default" }
    );

    let ruleset = ConventionRuleset::DEFAULT;
    let run = match mode {
        AnalysisMode::Rigorous => {
            let mut cfg = RigorousAnalysisConfig::recommended();
            cfg.alt_plan = plan;
            cfg.branch_node_limit = branch_node_limit;
            analyze_composed_line_rigorous(&board, &line, &work_id, &ruleset, &cfg, None)
        }
        AnalysisMode::Fast => {
            let mut cfg = FastAnalysisConfig::recommended();
            cfg.alt_plan = plan;
            cfg.branch_node_limit = branch_node_limit;
            cfg.exact_branch_policy = fast_policy.unwrap_or(FastExactBranchPolicy::Skip);
            cfg.stop_on_first_defect = stop_on_first_defect;
            analyze_composed_line_fast(&board, &line, &work_id, &ruleset, &cfg, None, None)
        }
    };
    let record = run.record;
    let details = run.details;
    let valid = record.validate().map_err(|e| e.to_string());
    std::fs::write(&out_path, record.to_json()).expect("write record");

    let attacker = board.turn;
    let scans = details
        .scans
        .iter()
        .map(|s| {
            let mover = if s.defender { attacker.opp() } else { attacker };
            scan_json(s, mover)
        })
        .collect::<Vec<_>>()
        .join(",\n    ");
    let inters = details
        .interpositions
        .iter()
        .map(|(ply, class)| format!("{{\"ply\": {ply}, \"class\": \"{}\"}}", class.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let defences = details
        .defences
        .iter()
        .map(|d| {
            let branches = d
                .branches
                .iter()
                .map(|b| {
                    let total = b
                        .total
                        .map(|t| t.to_string())
                        .unwrap_or_else(|| "null".to_string());
                    format!(
                        "{{\"alternative\": \"{}\", \"outcome\": \"{}\", \"total\": {total}, \"method\": \"{}\"}}",
                        b.alternative, b.outcome, b.method
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let elv = d
                .equal_length
                .map(|e| e.to_string())
                .unwrap_or_else(|| "null".to_string());
            format!(
                "{{\"ply\": {}, \"chosen_total\": {}, \"equal_length\": {elv}, \"branches\": [{branches}]}}",
                d.ply, d.chosen_total
            )
        })
        .collect::<Vec<_>>()
        .join(",\n    ");
    let discrepancies = details
        .discrepancies
        .iter()
        .map(|(ply, d)| {
            format!(
                "{{\"ply\": {ply}, \"alternative\": \"{}\", \"fast\": \"{}\", \"decider\": \"{}\"}}",
                d.mv.to_usi(),
                d.fast.as_str(),
                d.decider.as_str()
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let details_json = format!(
        "{{\n  \"work_id\": \"{work_id}\",\n  \"analysis_mode\": \"{}\",\n  \"completeness\": \"{}\",\n  \"completeness_claimable\": {},\n  \"validate\": {},\n  \"verified_claims\": {},\n  \"candidate_claims\": {},\n  \"interpositions\": [{inters}],\n  \"discrepancies\": [{discrepancies}],\n  \"scans\": [\n    {scans}\n  ],\n  \"defences\": [\n    {defences}\n  ]\n}}\n",
        record.analysis_mode.as_str(),
        record.completeness.as_str(),
        record.completeness_claimable,
        match &valid {
            Ok(()) => "\"ok\"".to_string(),
            Err(e) => format!("\"error: {e}\""),
        },
        details.verified_claims,
        details.candidate_claims,
    );
    std::fs::write(&details_path, details_json).expect("write details");
    match valid {
        Ok(()) => println!(
            "{work_id}: record valid (mode={} completeness={} claimable={}); verified={} candidate={}",
            record.analysis_mode.as_str(),
            record.completeness.as_str(),
            record.completeness_claimable,
            details.verified_claims,
            details.candidate_claims
        ),
        Err(e) => {
            println!("{work_id}: record INVALID: {e}");
            std::process::exit(1);
        }
    }
}
