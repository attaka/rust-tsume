//! REQ-008 stage 1 generation runner: build a structured
//! analysis record for one composed line and write the record
//! plus the generation details (scan, interposition classes,
//! defence-branch measurements) as JSON files.
//!
//! Usage:
//!   req008_gen --sfen <SFEN> --line "B*9d G*8e ..." --work-id z123 \
//!       --fast 2000000 [--ply-fast 6=250000 ...] \
//!       [--branch-nodes 100000000] \
//!       --out record.json --details details.json
//!
//! `--fast` is the default per-alternative fast-prover node
//! budget of the budgeted alternative verification;
//! `--ply-fast <ply>=<nodes>` overrides it at one 1-based ply
//! (the decider pool is always 64x the fast budget, as in
//! `AltBudgetPlan::uniform`). `--branch-nodes` overrides the
//! per-branch node limit of the defence-branch measurement
//! (default: `GenConfig::default()`, 4M). Node budgets only:
//! deterministic and reproducible.

use rust_tsume::analysis_gen::{generate_record, scan_json, GenConfig};
use rust_tsume::board::{Board, Move};
use rust_tsume::sakui::{AltBudgetPlan, PlyBudget};

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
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

    let mut cfg = GenConfig::default();
    if let Some(v) = arg_value(&args, "--branch-nodes") {
        cfg.branch_node_limit = v.parse().expect("--branch-nodes must be a number");
    }
    let (record, details) = generate_record(&board, &line, &work_id, &plan, &cfg);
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
        "{{\n  \"work_id\": \"{work_id}\",\n  \"validate\": {},\n  \"verified_claims\": {},\n  \"candidate_claims\": {},\n  \"interpositions\": [{inters}],\n  \"discrepancies\": [{discrepancies}],\n  \"scans\": [\n    {scans}\n  ],\n  \"defences\": [\n    {defences}\n  ]\n}}\n",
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
            "{work_id}: record valid; verified={} candidate={}",
            details.verified_claims, details.candidate_claims
        ),
        Err(e) => {
            println!("{work_id}: record INVALID: {e}");
            std::process::exit(1);
        }
    }
}
