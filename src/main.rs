use rust_tsume::board::Board;
use rust_tsume::solver::{verify_pv_excl, SolveResult, Solver};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // USI engine mode: no arguments (how USI GUIs launch an engine),
    // or an explicit `usi` / `--usi`.
    if args.len() < 2 || args[1] == "usi" || args[1] == "--usi" {
        rust_tsume::usi::run();
        return;
    }
    if args[1] == "--kif-to-usi" {
        let text = std::fs::read_to_string(&args[2]).expect("read KIF file");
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
    let sfen = &args[1];
    let mut max_plies: usize = 9;
    let mut node_limit: u64 = 2_000_000;
    let mut use_dfpn = false;
    let mut proof_only = false;
    let mut sakui_line: Option<String> = None;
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
            "--sakui" => {
                sakui_line = Some(args[i + 1].clone());
                i += 2;
            }
            "--max-plies" => {
                max_plies = args[i + 1].parse().expect("max-plies number");
                i += 2;
            }
            "--node-limit" => {
                node_limit = args[i + 1].parse().expect("node-limit number");
                i += 2;
            }
            other => {
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
        }
    }
    let board = Board::from_sfen(sfen).unwrap_or_else(|e| {
        eprintln!("SFEN error: {e}");
        std::process::exit(2);
    });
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
                    "dfpn mate in {}: {} (visits={}, nodes={}, pv_minimal={})",
                    pv.len(),
                    usi.join(" "),
                    visits,
                    nodes,
                    pv_minimal
                );
                // In ProofOnly mode the CLI skips the mudaai filter
                // too (the solver already skipped refinement): the
                // filter is not part of the proof, and on long mates
                // it costs real time that total_ms above would
                // otherwise hide.
                if !proof_only {
                    let (filtered, removed) = rust_tsume::mudaai::filter_pv(&board, &pv);
                    if removed > 0 {
                        let usi_f: Vec<String> =
                            filtered.iter().map(|m| m.to_usi()).collect();
                        println!(
                            "without mudaai ({} pair(s) removed): mate in {}: {}",
                            removed,
                            filtered.len(),
                            usi_f.join(" ")
                        );
                    }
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
                "mate in {}: {} (nodes={}, pv_verified={})",
                plies,
                usi.join(" "),
                nodes,
                verified
            );
            let (filtered, removed) = rust_tsume::mudaai::filter_pv(&board, &pv);
            if removed > 0 {
                let usi_f: Vec<String> = filtered.iter().map(|m| m.to_usi()).collect();
                println!(
                    "without mudaai ({} pair(s) removed): mate in {}: {}",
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
