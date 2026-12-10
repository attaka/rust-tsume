use rust_tsume::board::Board;
use rust_tsume::solver::{verify_pv_excl, SolveResult, Solver};

const USAGE: &str = "\
usage: rust-tsume \"<SFEN>\" [--dfpn] [--proof-only] [--check] [--explain] [--analyze] [--analysis-json] [--work-id ID] [--cf OP] [--sakui \"<USI moves>\"] [--alt-budget N] [--alt-budget-ply PLY:N] [--decider-mode MODE] [--max-plies N] [--node-limit N]
       rust-tsume --kif-to-usi <KIF file>
       rust-tsume [usi|--usi]";

fn die(message: &str) -> ! {
    eprintln!("error: {message}");
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn take_value<'a>(args: &'a [String], i: &mut usize, flag: &str) -> &'a str {
    match args.get(*i + 1) {
        Some(value) => {
            *i += 2;
            value.as_str()
        }
        None => die(&format!("{flag} requires a value")),
    }
}

fn parse_value<T: std::str::FromStr>(args: &[String], i: &mut usize, flag: &str) -> T {
    let raw = take_value(args, i, flag);
    raw.parse()
        .unwrap_or_else(|_| die(&format!("invalid value for {flag}: {raw}")))
}

fn parse_cf_op(raw: &str) -> Result<rust_tsume::counterfactual::CfOp, String> {
    use rust_tsume::board::usi_to_sq;
    use rust_tsume::counterfactual::CfOp;
    use rust_tsume::piece::{Color, HandKind};

    let Some((tag, body)) = raw.split_once(':') else {
        return Err(format!("--cf expects <kind>:<spec>, got {raw}"));
    };
    match tag {
        "remove" => {
            let sq = usi_to_sq(body).ok_or_else(|| format!("invalid square in --cf: {raw}"))?;
            Ok(CfOp::RemovePiece { sq })
        }
        "move" => {
            let Some((f, t)) = body.split_once('>') else {
                return Err(format!("--cf move expects move:<from>><to>, got {raw}"));
            };
            let from = usi_to_sq(f).ok_or_else(|| format!("invalid from square in --cf: {raw}"))?;
            let to = usi_to_sq(t).ok_or_else(|| format!("invalid to square in --cf: {raw}"))?;
            Ok(CfOp::MovePiece { from, to })
        }
        "hand" => {
            let Some((c_str, rest)) = body.split_once(':') else {
                return Err(format!(
                    "--cf hand expects hand:<b|w>:<kind>=<count>, got {raw}"
                ));
            };
            let color = match c_str {
                "b" => Color::Black,
                "w" => Color::White,
                _ => return Err(format!("invalid color in --cf hand: {raw}")),
            };
            let Some((k_str, cnt_str)) = rest.split_once('=') else {
                return Err(format!(
                    "--cf hand expects hand:<b|w>:<kind>=<count>, got {raw}"
                ));
            };
            let kind = match k_str {
                "pawn" | "p" => HandKind::Pawn,
                "lance" | "l" => HandKind::Lance,
                "knight" | "n" => HandKind::Knight,
                "silver" | "s" => HandKind::Silver,
                "gold" | "g" => HandKind::Gold,
                "bishop" | "b" => HandKind::Bishop,
                "rook" | "r" => HandKind::Rook,
                _ => return Err(format!("invalid piece kind in --cf hand: {raw}")),
            };
            let count: u8 = cnt_str
                .parse()
                .map_err(|_| format!("invalid count in --cf hand: {raw}"))?;
            Ok(CfOp::SetHand { color, kind, count })
        }
        "swap" => {
            let Some((a_str, b_str)) = body.split_once("<>") else {
                return Err(format!("--cf swap expects swap:<a><><b>, got {raw}"));
            };
            let a: usize = a_str
                .parse()
                .map_err(|_| format!("invalid ply in --cf swap: {raw}"))?;
            let b: usize = b_str
                .parse()
                .map_err(|_| format!("invalid ply in --cf swap: {raw}"))?;
            Ok(CfOp::SwapPlies { a, b })
        }
        "earlier" => {
            let Some((s_str, t_str)) = body.split_once('>') else {
                return Err(format!(
                    "--cf earlier expects earlier:<source>><target>, got {raw}"
                ));
            };
            let source_ply: usize = s_str
                .parse()
                .map_err(|_| format!("invalid source ply in --cf earlier: {raw}"))?;
            let target_ply: usize = t_str
                .parse()
                .map_err(|_| format!("invalid target ply in --cf earlier: {raw}"))?;
            Ok(CfOp::PlayEarlier {
                source_ply,
                target_ply,
            })
        }
        _ => Err(format!("unknown --cf operation: {raw}")),
    }
}

fn print_explanation(board: &Board, solver: &rust_tsume::dfpn::DfpnSolver) {
    match solver.last_proof_dag() {
        Some(dag) => match rust_tsume::explain::explain_proof(board, dag, board.turn) {
            Ok(explanation) => print!("{}", rust_tsume::explain::render(&explanation)),
            Err(e) => eprintln!("explain error: {e}"),
        },
        None => eprintln!("explain: no proof DAG retained (use Full mode, not --proof-only)"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // USI engine mode: no arguments (how USI GUIs launch an engine),
    // or an explicit `usi` / `--usi`.
    if args.len() < 2 {
        rust_tsume::usi::run();
        return;
    }
    if args[1] == "usi" || args[1] == "--usi" {
        if args.len() > 2 {
            die("USI mode does not take arguments");
        }
        rust_tsume::usi::run();
        return;
    }
    if args[1] == "-h" || args[1] == "--help" {
        println!("{USAGE}");
        return;
    }
    if args[1] == "--kif-to-usi" {
        if args.len() != 3 {
            die("--kif-to-usi takes exactly one KIF file path");
        }
        let path = &args[2];
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| die(&format!("cannot read {path}: {e}")));
        match rust_tsume::kif::sakui_line_from_kif(&text) {
            Ok(moves) => {
                let usi: Vec<String> = moves.iter().map(|m| m.to_usi()).collect();
                println!("{}", usi.join(" "));
            }
            Err(e) => {
                eprintln!("KIF parse error: {e}");
                std::process::exit(2);
            }
        }
        return;
    }
    if args[1].starts_with('-') {
        die(&format!("unknown option: {}", args[1]));
    }
    let sfen = &args[1];
    let mut max_plies: usize = 9;
    let mut node_limit: u64 = 2_000_000;
    let mut use_dfpn = false;
    let mut proof_only = false;
    let mut explain = false;
    let mut analyze = false;
    let mut analysis_json = false;
    let mut work_id: Option<String> = None;
    let mut cf_ops: Vec<rust_tsume::counterfactual::CfOp> = Vec::new();
    let mut check = false;
    let mut sakui_line: Option<String> = None;
    let mut alt_budget: Option<u64> = None;
    let mut alt_budget_ply: Vec<(usize, u64)> = Vec::new();
    let mut decider_mode: Option<rust_tsume::sakui::DeciderMode> = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--dfpn" => {
                use_dfpn = true;
                i += 1;
            }
            "--proof-only" => {
                // ProofOnly is a df-pn mode: implying --dfpn keeps
                // `--proof-only` alone from silently running the
                // AND/OR solver instead.
                proof_only = true;
                use_dfpn = true;
                i += 1;
            }
            "--explain" => {
                // Explanations are derived from the proof DAG, so this
                // implies the df-pn path.
                explain = true;
                use_dfpn = true;
                i += 1;
            }
            "--analyze" => {
                analyze = true;
                i += 1;
            }
            "--analysis-json" => {
                analysis_json = true;
                i += 1;
            }
            "--work-id" => {
                work_id = Some(take_value(&args, &mut i, "--work-id").to_string());
            }
            "--cf" => {
                let raw = take_value(&args, &mut i, "--cf");
                let op = parse_cf_op(raw).unwrap_or_else(|e| die(&e));
                cf_ops.push(op);
            }
            "--check" => {
                check = true;
                i += 1;
            }
            "--sakui" => {
                sakui_line = Some(take_value(&args, &mut i, "--sakui").to_string());
            }
            "--alt-budget" => {
                alt_budget = Some(parse_value(&args, &mut i, "--alt-budget"));
            }
            "--alt-budget-ply" => {
                let raw = take_value(&args, &mut i, "--alt-budget-ply").to_string();
                let Some((ply, fast)) = raw.split_once(':') else {
                    die(&format!("--alt-budget-ply expects PLY:N, got {raw}"));
                };
                let ply: usize = ply
                    .parse()
                    .unwrap_or_else(|_| die(&format!("invalid ply in --alt-budget-ply: {raw}")));
                let fast: u64 = fast
                    .parse()
                    .unwrap_or_else(|_| die(&format!("invalid budget in --alt-budget-ply: {raw}")));
                if ply == 0 {
                    die("--alt-budget-ply ply is 1-based");
                }
                alt_budget_ply.push((ply, fast));
            }
            "--decider-mode" => {
                let raw = take_value(&args, &mut i, "--decider-mode");
                decider_mode = Some(
                    rust_tsume::sakui::DeciderMode::parse_mode(raw).unwrap_or_else(|| {
                        die(&format!(
                            "invalid --decider-mode: {raw} (expected solver|kh+solver|sh+solver|coop+solver|cascade)"
                        ))
                    }),
                );
            }
            "--max-plies" => {
                max_plies = parse_value(&args, &mut i, "--max-plies");
            }
            "--node-limit" => {
                node_limit = parse_value(&args, &mut i, "--node-limit");
            }
            other => die(&format!("unknown arg: {other}")),
        }
    }
    let board = Board::from_sfen(sfen).unwrap_or_else(|e| {
        eprintln!("SFEN error: {e}");
        std::process::exit(2);
    });
    let analysis_mode = analysis_json || !cf_ops.is_empty();
    if analyze && sakui_line.is_none() {
        die("--analyze requires --sakui");
    }
    if (analysis_mode || work_id.is_some()) && sakui_line.is_none() {
        die("--analysis-json, --work-id, and --cf require --sakui");
    }
    if work_id.is_some() && !analysis_mode {
        die("--work-id requires --analysis-json or --cf");
    }
    if let Some(ref wid) = work_id {
        if wid.trim().is_empty() {
            die("--work-id must be non-empty");
        }
    }
    if analysis_mode && (analyze || check || use_dfpn || proof_only || explain) {
        die("--analysis-json and --cf cannot be combined with --analyze, --check, --dfpn, --proof-only, or --explain");
    }
    if (alt_budget.is_some() || !alt_budget_ply.is_empty()) && sakui_line.is_none() {
        die("--alt-budget and --alt-budget-ply require --sakui");
    }
    if proof_only && explain {
        die("--proof-only and --explain are mutually exclusive");
    }
    if check {
        if sakui_line.is_some() {
            die("--check and --sakui are mutually exclusive");
        }
        if use_dfpn || proof_only || explain {
            die("--check cannot be combined with --dfpn, --proof-only, or --explain");
        }
    }
    if sakui_line.is_some() && (use_dfpn || proof_only || explain) {
        die("--sakui cannot be combined with --dfpn, --proof-only, or --explain");
    }
    if check {
        // REQ-001 / Issue #233 Stage 1: report `[mate_proof]` (proven strict
        // forced-mate upper bound — covering ProofDag bound tightened by (n, r)
        // refinement when applicable — plus strict-model representative line,
        // clearly separated so the representative PV is not mistaken for a
        // standalone forced-mate proof), convention candidate, candidate certification status, and
        // completeness assessment in four separated sections while preserving
        // existing compatibility lines. C2 naming (PR #107): the strict bound
        // is `proven_bound_strict` and the operational candidate length is
        // `nominal_certified=uncertified`.
        use rust_tsume::check::{check_composition, MateStatus};
        use rust_tsume::convention::LengthBreakdown;
        let r = check_composition(&board, node_limit, 2_000_000);
        println!("ruleset: {}", r.ruleset);
        println!("mate_status: {}", r.mate_status.as_str());
        match r.solution {
            Some(sol) => {
                let strict_usi: Vec<String> = sol.strict_line.iter().map(|m| m.to_usi()).collect();
                let usi: Vec<String> = sol.line.iter().map(|m| m.to_usi()).collect();
                let certified = if sol.nominal_certified {
                    "certified"
                } else {
                    "uncertified"
                };

                let strict_cert_note = match &sol.lengths.strict.certificate_ref {
                    Some(cert_ref) => format!(
                        "{}, cert={cert_ref}",
                        sol.lengths.strict.certification.as_str()
                    ),
                    None => sol.lengths.strict.certification.as_str().to_string(),
                };

                println!("[mate_proof]");
                println!(
                    "mate_bound_strict: <= {} plies ({strict_cert_note})",
                    sol.proven_bound_strict
                );
                println!(
                    "strict_representative_line: strict-model representative line ({} plies; not a standalone forced-mate proof): {}",
                    sol.strict_line.len(),
                    strict_usi.join(" ")
                );
                println!("length.strict: {}", sol.lengths.strict);

                println!("[convention_candidate]");
                if sol.line.len() < sol.strict_line.len() {
                    println!(
                        "candidate_line: operational shortened line (candidate, status={}): {} plies: {}",
                        sol.candidate_status.kind_str(),
                        sol.nominal_len,
                        usi.join(" ")
                    );
                } else {
                    println!(
                        "candidate_line: operational candidate line (status={}): {} plies: {}",
                        sol.candidate_status.kind_str(),
                        sol.nominal_len,
                        usi.join(" ")
                    );
                }
                println!(
                    "solution: nominal mate in {}: {} (proven_bound_strict={}, nominal_certified={})",
                    sol.nominal_len,
                    usi.join(" "),
                    sol.proven_bound_strict,
                    certified
                );
                println!("length.mudaai_excluded: {}", sol.lengths.mudaai_excluded);
                println!(
                    "length.composition_evaluated: {}",
                    sol.lengths.composition_evaluated
                );
                println!("author_intent_asserted: {}", sol.author_intent_asserted);

                println!("[candidate_certification]");
                println!("candidate_status: {}", sol.candidate_status);
            }
            None => {
                let unknown = LengthBreakdown::unknown(&r.ruleset);
                let none_label = match r.mate_status {
                    MateStatus::NoMate => "none (no mate)",
                    MateStatus::Unknown | MateStatus::ProvenMate => "none (unknown)",
                };

                println!("[mate_proof]");
                println!("mate_bound_strict: {none_label}");
                println!("strict_representative_line: {none_label}");
                println!("length.strict: {}", unknown.strict);

                println!("[convention_candidate]");
                println!("candidate_line: {none_label}");
                println!("solution: {none_label}");
                println!("length.mudaai_excluded: {}", unknown.mudaai_excluded);
                println!(
                    "length.composition_evaluated: {}",
                    unknown.composition_evaluated
                );
                println!("author_intent_asserted: false");

                println!("[candidate_certification]");
                match r.mate_status {
                    MateStatus::NoMate => println!("candidate_status: none (no mate)"),
                    MateStatus::Unknown | MateStatus::ProvenMate => {
                        println!("candidate_status: undetermined (mate_unknown)")
                    }
                }
            }
        }
        println!("[completeness]");
        println!("completeness: {:?}", r.completeness);
        if r.defects.is_empty() {
            println!("defects: none");
        } else {
            let ds: Vec<String> = r.defects.iter().map(|d| format!("{d:?}")).collect();
            println!("defects: {}", ds.join(", "));
        }
        if r.convention_notes.is_empty() {
            println!("convention_notes: none");
        } else {
            let ns: Vec<&str> = r.convention_notes.iter().map(|n| n.as_str()).collect();
            println!("convention_notes: {}", ns.join(", "));
        }
        println!("variations: {}", r.variations);
        let holds = match r.unverified.report_holds {
            Some(true) => "true",
            Some(false) => "false",
            None => "none",
        };
        println!(
            "unverified: report_holds={} unknown_alternatives={} defender_unique_undetermined={} convention_policy_undetermined={} surplus_undetermined={}",
            holds,
            r.unverified.unknown_alternatives,
            r.unverified.defender_uniqueness_undetermined,
            r.unverified.convention_policy_undetermined,
            r.unverified.surplus_undetermined
        );
        return;
    }
    if let Some(line_str) = sakui_line {
        use rust_tsume::board::Move;
        let mut line: Vec<Move> = Vec::new();
        for tok in line_str.split_whitespace() {
            match Move::from_usi(tok) {
                Some(mv) => line.push(mv),
                None => {
                    eprintln!("bad move {tok}");
                    std::process::exit(2);
                }
            }
        }
        if analysis_mode {
            use rust_tsume::analysis_gen::{generate_record, GenConfig};
            use rust_tsume::counterfactual::evaluate_counterfactual;
            use rust_tsume::sakui::{AltBudgetPlan, PlyBudget};

            if line.is_empty() {
                die("--analysis-json and --cf require a non-empty --sakui line");
            }
            let mut replay = board.clone();
            for (idx, &mv) in line.iter().enumerate() {
                replay = replay.try_apply(mv).unwrap_or_else(|| {
                    die(&format!(
                        "illegal move at ply {} in --sakui: {}",
                        idx + 1,
                        mv.to_usi()
                    ))
                });
            }
            let mut plan = AltBudgetPlan::uniform(alt_budget.unwrap_or(2_000_000));
            if let Some(m) = decider_mode {
                plan.cascade.mode = m;
            }
            for (ply, fast) in &alt_budget_ply {
                plan.per_ply.push((
                    *ply,
                    PlyBudget {
                        fast_nodes: *fast,
                        decider_multiplier: plan.default.decider_multiplier,
                    },
                ));
            }
            let wid = work_id.as_deref().unwrap_or("cli");
            let (mut record, _details) =
                generate_record(&board, &line, wid, &plan, &GenConfig::default());
            for op in &cf_ops {
                record
                    .counterfactuals
                    .push(evaluate_counterfactual(&board, &line, op, &plan));
            }
            if let Err(e) = record.validate() {
                eprintln!("analysis record validation error: {e}");
                std::process::exit(1);
            }
            print!("{}", record.to_json());
            return;
        }
        if alt_budget.is_some() || !alt_budget_ply.is_empty() {
            // REQ-008 stage 0-1: per-ply budgeted alternative checks,
            // with the budget / usage / decided record per ply and
            // the tool version stamp (stage 0-2).
            use rust_tsume::sakui::{verify_sakui_budgeted, AltBudgetPlan, PlyBudget};
            let mut plan = AltBudgetPlan::uniform(alt_budget.unwrap_or(2_000_000));
            if let Some(m) = decider_mode {
                plan.cascade.mode = m;
            }
            for (ply, fast) in &alt_budget_ply {
                plan.per_ply.push((
                    *ply,
                    PlyBudget {
                        fast_nodes: *fast,
                        decider_multiplier: plan.default.decider_multiplier,
                    },
                ));
            }
            let report = verify_sakui_budgeted(&board, &line, &plan);
            println!("tool_commit: {}", rust_tsume::analysis::tool_commit());
            println!("sakui line_valid_modulo: {}", report.line_valid);
            for r in &report.plies {
                println!(
                    "  ply {} ({}): {} alternatives, {} mating, {} unknown (ok={}, decided={}, fast_budget={}, fast_used={}, decider_pool={}, decider_used={})",
                    r.ply,
                    if r.defender { "defender" } else { "attacker" },
                    r.alternatives,
                    r.mating_alternatives,
                    r.unknown_alternatives,
                    r.ok,
                    r.decided(),
                    r.fast_budget,
                    r.fast_nodes_used,
                    r.decider_pool,
                    r.decider_nodes_used
                );
            }
            if !report.undecided_plies.is_empty() {
                println!("undecided plies: {:?}", report.undecided_plies);
            }
            if let Some(ce) = &report.counterexample {
                println!(
                    "counterexample: ply {} move {} (attacker_alternative={})",
                    ce.ply,
                    ce.mv.to_usi(),
                    ce.attacker_alternative
                );
            }
            println!("sakui outcome: {:?}", report.outcome);
            println!("sakui holds: {}", report.holds());
            let cs = &report.cache_stats;
            println!(
                "solver cache: calls={} clears={} fail={}/{} mate={}/{} futile={}/{} hit_rate={:.2}%",
                cs.persistent_calls,
                cs.cache_clears,
                cs.fail_hits,
                cs.fail_lookups,
                cs.mate_hits,
                cs.mate_lookups,
                cs.futile_hits,
                cs.futile_lookups,
                cs.hit_rate() * 100.0
            );
            let ks = &report.cascade_stats;
            println!(
                "cascade ({}): s1={}/{} (disproven_ft={}, nodes={}) s2={}(nomate={},mate={})/{} (ft={}, nodes={}) s3={}/{} (unk={}, nodes={})",
                plan.cascade.mode.as_str(),
                ks.stage1_mate_hits,
                ks.stage1_calls,
                ks.stage1_disproven_fallthroughs,
                ks.stage1_nodes,
                ks.stage2_nomate_hits + ks.stage2_mate_hits,
                ks.stage2_nomate_hits,
                ks.stage2_mate_hits,
                ks.stage2_calls,
                ks.stage2_fallthroughs,
                ks.stage2_nodes,
                ks.stage3_decided,
                ks.stage3_calls,
                ks.stage3_unknown,
                ks.stage3_nodes
            );
            if analyze {
                let analysis = rust_tsume::sakui::analyze_line(&board, &line, 2_000_000);
                print!("{}", rust_tsume::sakui::render_analysis(&analysis));
            }
            return;
        }
        let report = rust_tsume::sakui::verify_sakui(&board, &line);
        println!("sakui line_valid_modulo: {}", report.line_valid);
        for d in &report.defences {
            println!(
                "  defence ply {}: {} alternatives, {} still mate, {} unknown (ok={})",
                d.ply, d.alternatives, d.mating_alternatives, d.unknown_alternatives, d.ok
            );
        }
        for a in &report.attackers {
            println!(
                "  attacker ply {}: {} alternatives, {} also mate, {} unknown (ok={})",
                a.ply, a.alternatives, a.mating_alternatives, a.unknown_alternatives, a.ok
            );
        }
        println!("sakui holds: {}", report.holds);
        if analyze {
            let analysis = rust_tsume::sakui::analyze_line(&board, &line, 2_000_000);
            print!("{}", rust_tsume::sakui::render_analysis(&analysis));
        }
        return;
    }
    if use_dfpn {
        use rust_tsume::dfpn::{DfpnResult, DfpnSolver};
        let mut solver = DfpnSolver::new(node_limit);
        solver.set_proof_only(proof_only);
        let t_start = std::time::Instant::now();
        let result = solver.solve(&board);
        let total_ms = t_start.elapsed().as_millis();
        println!(
            "stats: proof_ms={} total_ms={} est_nodes={} max_depth={}",
            solver.last_proof_ms(),
            total_ms,
            solver.est_nodes(),
            solver.max_depth()
        );
        match result {
            DfpnResult::Mate {
                pv,
                visits,
                nodes,
                pv_minimal,
            } => {
                let usi: Vec<String> = pv.iter().map(|m| m.to_usi()).collect();
                println!(
                    "dfpn mate in {} plies (returned PV length): {} (visits={}, nodes={}, pv_minimal={}, proven_bound_strict={}, nominal_certified=uncertified)",
                    pv.len(),
                    usi.join(" "),
                    visits,
                    nodes,
                    pv_minimal,
                    solver
                        .last_proven_upper_bound()
                        .map(|b| b as i64)
                        .unwrap_or(-1)
                );
                // In ProofOnly mode the CLI skips the mudaai filter
                // too (the solver already skipped refinement): the
                // filter is not part of the proof, and on long mates
                // it costs real time that total_ms above would
                // otherwise hide.
                if !proof_only {
                    let (filtered, removed) = rust_tsume::mudaai::filter_pv(&board, &pv);
                    if removed > 0 {
                        let usi_f: Vec<String> = filtered.iter().map(|m| m.to_usi()).collect();
                        println!(
                            "without mudaai ({} pair(s) removed): {} plies (operational shortened candidate line; nominal value not certified): {}",
                            removed,
                            filtered.len(),
                            usi_f.join(" ")
                        );
                    }
                }
                if explain {
                    print_explanation(&board, &solver);
                }
            }
            DfpnResult::NoMate { visits, nodes } => {
                println!("dfpn no mate (visits={}, nodes={})", visits, nodes);
            }
            DfpnResult::Unknown { visits, nodes } => {
                println!(
                    "dfpn unknown (budget reached, visits={}, nodes={})",
                    visits, nodes
                );
            }
        }
        return;
    }
    let mut solver = Solver::new(node_limit);
    match solver.solve(&board, max_plies) {
        SolveResult::Mate { plies, pv, nodes } => {
            let usi: Vec<String> = pv.iter().map(|m| m.to_usi()).collect();
            let verified = verify_pv_excl(&board, &pv);
            println!(
                "mate in {} plies (modulo count, futile pairs excluded; nominal value not certified): {} (nodes={}, pv_verified={})",
                plies,
                usi.join(" "),
                nodes,
                verified
            );
            let (filtered, removed) = rust_tsume::mudaai::filter_pv(&board, &pv);
            if removed > 0 {
                let usi_f: Vec<String> = filtered.iter().map(|m| m.to_usi()).collect();
                println!(
                    "without mudaai ({} pair(s) removed): {} plies (operational shortened candidate line; nominal value not certified): {}",
                    removed,
                    filtered.len(),
                    usi_f.join(" ")
                );
            }
        }
        SolveResult::NoMateWithinDepth { nodes } => {
            println!("no mate within {} plies (nodes={})", max_plies, nodes);
        }
        SolveResult::Unknown { nodes } => {
            println!("unknown (node limit reached, nodes={})", nodes);
        }
    }
}
