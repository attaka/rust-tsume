//! ProofFootprint performance re-measurement harness (research track,
//! Issue #36 follow-up). Measurement only: nothing here wires lemmas
//! into a solver, and no lemma conclusion is ever consumed as a
//! determination. Every definite verdict goes through
//! `TtSolver::solve_verified` plus independent certificate re-checks.
//!
//! Problem SFENs are read from a local TSV (`name<TAB>sfen`) given as
//! argv[1]; no problem data is embedded in this source.
//!
//! Design (fixed before execution; see
//! `docs/research/muse/FOOTPRINT_PERF_REMEASUREMENT.md`):
//! - L1 measured "similar-position re-proof" as exact-duplicate nodes
//!   only. This harness classifies query positions into
//!   (i) exact: present in the source proof DAG's OR-position set
//!       (already covered by graph sharing / ProofPieces),
//!   (ii) footprint-only: not exact, but some extracted lemma matches,
//!   (iii) none.
//! - Query sets: Q_A = OR positions of an independent Full-mode proof
//!   of the same work; Q_B = OR positions of other works' proofs;
//!   Q_C = attacker-turn positions from seeded random playouts.
//! - Cost: footprint-only positions are re-solved standalone through
//!   the verified boundary (visits + wall time) = addressable volume
//!   (an upper bound for design (b), not a promised saving).
//! - Lookup cost: full-scan `matches()` and the real `LemmaTable`
//!   (32/bucket cap + eviction) timed over Q_A + Q_C.
// The harness is research-only: every item below is gated on
// the `research-footprint` feature individually (a crate-level
// `#![cfg(...)]` would strip the stub `main` as well and the
// example target would fail with E0601 when the feature is off).
#[cfg(not(feature = "research-footprint"))]
fn main() {}

#[cfg(feature = "research-footprint")]
use std::collections::{HashMap, HashSet};
#[cfg(feature = "research-footprint")]
use std::time::Instant;

#[cfg(feature = "research-footprint")]
use rust_tsume::board::Board;
#[cfg(feature = "research-footprint")]
use rust_tsume::control::Control;
#[cfg(feature = "research-footprint")]
use rust_tsume::dfpn::{DfpnResult, DfpnSolver, SolveMode};
#[cfg(feature = "research-footprint")]
use rust_tsume::footprint::{extract_footprint_from_dag, Footprint, LemmaTable, ProofLemma};
#[cfg(feature = "research-footprint")]
use rust_tsume::movegen::{checking_moves, is_mated, legal_moves};
#[cfg(feature = "research-footprint")]
use rust_tsume::piece::Color;
#[cfg(feature = "research-footprint")]
use rust_tsume::proof::{check_proof_dag_for_controlled, ProofDag, ProofDagNode, ProofId};
#[cfg(feature = "research-footprint")]
use rust_tsume::tt_dfpn::{TtSolver, TtVerifiedVerdict};

#[cfg(feature = "research-footprint")]
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Position identity key: SFEN without the move-number token.
#[cfg(feature = "research-footprint")]
fn pos_key(board: &Board) -> String {
    let s = board.to_sfen();
    match s.rfind(' ') {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// Budgeted path-carrying DAG walk. ProofDag node ids are NOT
/// position-unique (the DAG is a shared proof template; positions are
/// carried by the path), so this walk follows actual move paths and
/// dedupes OR positions by exact position key. A global node-visit
/// budget and an OR-position cap keep heavily shared DAGs (z147:
/// ~158k nodes) tractable; traversal order is the DAG's stored order,
/// so sampling is deterministic.
#[cfg(feature = "research-footprint")]
struct OrCollector {
    nodes: Vec<(Board, ProofId)>,
    seen: HashSet<String>,
    visit_budget: usize,
    or_cap: usize,
    capped: bool,
}

#[cfg(feature = "research-footprint")]
fn collect_or_nodes(board: &Board, dag: &ProofDag, attacker: Color) -> OrCollector {
    fn rec(
        board: &Board,
        dag: &ProofDag,
        id: ProofId,
        attacker: Color,
        out: &mut OrCollector,
    ) {
        if out.visit_budget == 0 || out.nodes.len() >= out.or_cap {
            out.capped = true;
            return;
        }
        out.visit_budget -= 1;
        match &dag.nodes[id.0 as usize] {
            ProofDagNode::Mated => {}
            ProofDagNode::Attack { mv, child } => {
                if board.turn == attacker && out.seen.insert(pos_key(board)) {
                    out.nodes.push((board.clone(), id));
                }
                let next = board.apply(*mv);
                rec(&next, dag, *child, attacker, out);
            }
            ProofDagNode::Defend { replies } => {
                for &(mv, child_id) in replies.iter() {
                    let next = board.apply(mv);
                    rec(&next, dag, child_id, attacker, out);
                    if out.visit_budget == 0 || out.nodes.len() >= out.or_cap {
                        out.capped = true;
                        return;
                    }
                }
            }
        }
    }
    let mut out = OrCollector {
        nodes: Vec::new(),
        seen: HashSet::new(),
        visit_budget: 300_000,
        or_cap: 4_000,
        capped: false,
    };
    rec(board, dag, dag.root, attacker, &mut out);
    out
}

#[cfg(feature = "research-footprint")]
fn dedupe_boards(boards: &[Board]) -> Vec<Board> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for b in boards {
        if seen.insert(pos_key(b)) {
            out.push(b.clone());
        }
    }
    out
}

#[cfg(feature = "research-footprint")]
struct SourceData {
    dag: ProofDag,
    /// Deduped OR positions of the source DAG.
    or_positions: Vec<Board>,
    or_set: HashSet<String>,
    /// (source board, footprint, lemma) triples, deduped.
    lemmas: Vec<(Board, Footprint, ProofLemma)>,
    table: LemmaTable,
    solve_visits: u64,
    solve_ms: f64,
    extraction_truncated: usize,
    or_nodes_attempted: usize,
    valid_fps: usize,
    walk_capped: bool,
}

#[cfg(feature = "research-footprint")]
fn solve_dag(board: &Board, mode: SolveMode) -> (DfpnResult, ProofDag, f64) {
    // Same configuration as the ported footprint tests (2M visits,
    // 4 MiB TT): larger budgets let the z147 search grow until the
    // host runs out of memory, and consistency with the porting phase
    // matters more than raw strength for this measurement.
    let mut s = DfpnSolver::new(2_000_000);
    s.set_use_tt_engine(true);
    s.set_tt_mb(4);
    s.set_delayed_interpositions(true);
    s.set_solve_mode(mode);
    let t = Instant::now();
    let res = s.solve(board);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    let dag = s
        .last_proof_dag()
        .or_else(|| s.last_covering_proof_dag())
        .expect("mate solve must leave a proof DAG")
        .as_ref()
        .clone();
    (res, dag, ms)
}

#[cfg(feature = "research-footprint")]
fn build_source(board: &Board) -> SourceData {
    let attacker = board.turn;
    let (res, dag, ms) = solve_dag(board, SolveMode::ProofDagOnly);
    let visits = match &res {
        DfpnResult::Mate { visits, .. } => *visits,
        other => panic!("expected Mate for source solve, got {other:?}"),
    };
    assert_eq!(
        check_proof_dag_for_controlled(board, &dag, attacker, &mut Control::unlimited()),
        Ok(true),
        "source DAG must pass independent verification"
    );
    let collected = collect_or_nodes(board, &dag, attacker);
    let or_positions: Vec<Board> = collected.nodes.iter().map(|(b, _)| b.clone()).collect();
    let or_set: HashSet<String> = or_positions.iter().map(pos_key).collect();
    // Lemma extraction is capped at the first 500 OR positions
    // (deterministic walk order); classification queries are not capped
    // at this stage.
    let or_nodes: Vec<(Board, ProofId)> = collected.nodes.iter().take(500).cloned().collect();

    let extract_budget = 512usize;
    let mut lemmas: Vec<(Board, Footprint, ProofLemma)> = Vec::new();
    let mut truncated = 0usize;
    let mut valid_fps = 0usize;
    for (b, id) in &or_nodes {
        let best_mv = match &dag.nodes[id.0 as usize] {
            ProofDagNode::Attack { mv, .. } => *mv,
            _ => continue,
        };
        let mut budget = extract_budget;
        let fp = extract_footprint_from_dag(b, &dag, *id, attacker, &mut budget);
        if budget == 0 {
            truncated += 1;
        }
        if !fp.valid {
            continue;
        }
        valid_fps += 1;
        if let Some(lemma) = fp.bind(b, attacker, Some(best_mv)) {
            // Dedupe on the lemma's full identity, including the exact
            // pieces bound on mask squares (same mask + occupancy can
            // still bind different piece kinds).
            let dup = lemmas.iter().any(|(_, _, ex)| {
                ex.mask == lemma.mask
                    && ex.occ_masked == lemma.occ_masked
                    && ex.proof_hand == lemma.proof_hand
                    && ex.max_and_hand == lemma.max_and_hand
                    && ex.req_and_pawn_files == lemma.req_and_pawn_files
                    && ex.no_or_pawn_files == lemma.no_or_pawn_files
                    && ex.sqs == lemma.sqs
                    && ex.pcs == lemma.pcs
            });
            if !dup {
                lemmas.push((b.clone(), fp, lemma));
            }
        }
    }

    let mut table = LemmaTable::new();
    for (b, fp, lemma) in &lemmas {
        table.store(b, attacker, *fp, lemma.best_mv);
    }

    SourceData {
        dag,
        or_positions,
        or_set,
        lemmas,
        table,
        solve_visits: visits,
        solve_ms: ms,
        extraction_truncated: truncated,
        or_nodes_attempted: or_nodes.len(),
        valid_fps,
        walk_capped: collected.capped,
    }
}

#[cfg(feature = "research-footprint")]
fn playout_positions(root: &Board, attacker: Color, seed: u64, playouts: usize) -> Vec<Board> {
    let mut rng = seed;
    let mut seen = HashSet::new();
    let mut out: Vec<Board> = Vec::new();
    for _ in 0..playouts {
        let mut b = root.clone();
        for _ply in 0..60 {
            if b.turn == attacker {
                if seen.insert(pos_key(&b)) {
                    out.push(b.clone());
                }
                let checks = checking_moves(&b);
                if checks.is_empty() {
                    break;
                }
                let mv = checks[(splitmix64(&mut rng) % checks.len() as u64) as usize];
                b = b.apply(mv);
            } else {
                if is_mated(&b) {
                    break;
                }
                let legal = legal_moves(&b);
                if legal.is_empty() {
                    break;
                }
                let mv = legal[(splitmix64(&mut rng) % legal.len() as u64) as usize];
                b = b.apply(mv);
            }
        }
    }
    out
}

#[cfg(feature = "research-footprint")]
#[derive(Default)]
struct ClassCounts {
    n: usize,
    exact: usize,
    fp_only: usize,
    none: usize,
    table_fp_only: usize,
}

#[cfg(feature = "research-footprint")]
fn classify(
    src: &SourceData,
    queries: &[Board],
    attacker: Color,
) -> (ClassCounts, Vec<Board>, f64, f64) {
    let mut counts = ClassCounts {
        n: queries.len(),
        ..Default::default()
    };
    let mut fp_only_positions: Vec<Board> = Vec::new();

    // Full-scan timing over all queries.
    let t = Instant::now();
    let mut scan_hits = 0usize;
    for q in queries {
        if src
            .lemmas
            .iter()
            .any(|(_, _, l)| l.matches(q, attacker))
        {
            scan_hits += 1;
        }
    }
    let scan_ms = t.elapsed().as_secs_f64() * 1000.0;
    let _ = scan_hits;

    // LemmaTable timing over all queries.
    let t = Instant::now();
    let mut table_hits = 0usize;
    for q in queries {
        if src.table.lookup_fp(q, attacker).is_some() {
            table_hits += 1;
        }
    }
    let table_ms = t.elapsed().as_secs_f64() * 1000.0;
    let _ = table_hits;

    for q in queries {
        let key = pos_key(q);
        let is_exact = src.or_set.contains(&key);
        let scan_match = src.lemmas.iter().any(|(_, _, l)| l.matches(q, attacker));
        let table_match = src.table.lookup_fp(q, attacker).is_some();
        if is_exact {
            counts.exact += 1;
        } else if scan_match {
            counts.fp_only += 1;
            fp_only_positions.push(q.clone());
            if table_match {
                counts.table_fp_only += 1;
            }
        } else {
            counts.none += 1;
        }
    }
    (counts, fp_only_positions, scan_ms, table_ms)
}

#[cfg(feature = "research-footprint")]
fn flush() {
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

/// Supplementary classification: source-DAG OR positions queried
/// against lemmas extracted at *other* positions of the same proof
/// (self-source lemmas excluded). Measures intra-proof cross-matching
/// without the trivial self-hit.
#[cfg(feature = "research-footprint")]
fn classify_self(src: &SourceData, attacker: Color) -> (usize, usize) {
    let mut cross = 0usize;
    for q in &src.or_positions {
        let qk = pos_key(q);
        let hit = src
            .lemmas
            .iter()
            .any(|(sb, _, l)| pos_key(sb) != qk && l.matches(q, attacker));
        if hit {
            cross += 1;
        }
    }
    (src.or_positions.len(), cross)
}

#[cfg(feature = "research-footprint")]
fn standalone_cost(board: &Board) -> (String, u64, f64, bool) {
    let mut solver = TtSolver::new(64);
    solver.configure(
        true,
        true,
        5_000_000,
        None,
        Some(Instant::now() + std::time::Duration::from_secs(30)),
    );
    let mut ctl = Control::unlimited();
    let t = Instant::now();
    let st = solver
        .solve_verified(board, &mut ctl)
        .expect("verified solve must not abort under an unlimited control");
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    let (kind, dag_ok) = match &st.verdict {
        TtVerifiedVerdict::Mate(dag) => {
            let ok = check_proof_dag_for_controlled(board, dag, board.turn, &mut ctl) == Ok(true);
            ("Mate", ok)
        }
        TtVerifiedVerdict::NoMate(_) => ("NoMate", true),
        TtVerifiedVerdict::Unknown => ("Unknown", true),
    };
    (kind.to_string(), st.raw.visits, ms, dag_ok)
}

#[cfg(feature = "research-footprint")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let tsv_path = args.get(1).expect("usage: footprint_perf <problems.tsv>");
    let probe_only = args.get(2).map(|s| s == "probe").unwrap_or(false);
    let solve_only = args.get(2).map(|s| s == "solveonly").unwrap_or(false);
    let text = std::fs::read_to_string(tsv_path).expect("read problems tsv");
    let problems: Vec<(String, Board)> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (name, sfen) = l.split_once('\t').expect("tsv line");
            (
                name.to_string(),
                Board::from_sfen(sfen).expect("parse sfen"),
            )
        })
        .collect();

    if solve_only {
        for (name, board) in &problems {
            let attacker = board.turn;
            let (res, dag, ms) = solve_dag(board, SolveMode::ProofDagOnly);
            let visits = match &res {
                DfpnResult::Mate { visits, .. } => *visits,
                other => panic!("expected Mate, got {other:?}"),
            };
            let mut walk = collect_or_nodes(board, &dag, attacker);
            println!(
                "SOLVEONLY {name} dag_nodes={} or_nodes={} walk_capped={} visits={visits} ms={ms:.1}",
                dag.nodes.len(),
                walk.nodes.len(),
                walk.capped,
            );
            walk.nodes.clear();
            use std::io::Write;
            let _ = std::io::stdout().flush();
        }
        return;
    }

    // Pass 1: source solves + lemma extraction for all works.
    let mut sources: HashMap<String, SourceData> = HashMap::new();
    for (name, board) in &problems {
        let src = build_source(board);
        println!(
            "SOURCE {name} dag_nodes={} or_positions={} or_nodes_attempted={} valid_fps={} lemmas={} table_stores={} extraction_truncated={} walk_capped={} solve_visits={} solve_ms={:.1}",
            src.dag.nodes.len(),
            src.or_positions.len(),
            src.or_nodes_attempted,
            src.valid_fps,
            src.lemmas.len(),
            src.table.stores,
            src.extraction_truncated,
            src.walk_capped,
            src.solve_visits,
            src.solve_ms,
        );
        use std::io::Write;
        let _ = std::io::stdout().flush();
        sources.insert(name.clone(), src);
    }
    if probe_only {
        return;
    }

    // Pass 2: per-work query sets, classification, costs.
    for (name, board) in &problems {
        let attacker = board.turn;
        let src = &sources[name];

        // Q_A: independent Full-mode proof of the same work.
        let (res_a, dag_a, ms_a) = solve_dag(board, SolveMode::Full);
        let visits_a = match &res_a {
            DfpnResult::Mate { visits, .. } => *visits,
            other => panic!("expected Mate for Full solve of {name}, got {other:?}"),
        };
        assert_eq!(
            check_proof_dag_for_controlled(board, &dag_a, attacker, &mut Control::unlimited()),
            Ok(true),
            "Full-mode DAG must pass independent verification"
        );
        let collected_a = collect_or_nodes(board, &dag_a, attacker);
        let qa: Vec<Board> = collected_a.nodes.iter().map(|(b, _)| b.clone()).collect();
        println!(
            "FULL {name} visits={visits_a} ms={ms_a:.1} dag_nodes={} qa_positions={} qa_capped={}",
            dag_a.nodes.len(),
            qa.len(),
            collected_a.capped
        );
        flush();

        // QS: intra-proof cross-matching (self-source lemmas excluded).
        let (qs_n, qs_cross) = classify_self(src, attacker);
        println!("QUERY {name} QS n={qs_n} cross_match={qs_cross}");
        flush();

        // Q_A2: OR positions of a genuinely different search — the
        // legacy (non-TT) df-pn engine's proof of the same work.
        // (Full mode turned out to return the identical DAG as
        // ProofDagOnly on all four works, so Q_A above is degenerate;
        // Q_A2 is the non-degenerate within-work transfer set.)
        {
            let mut s2 = DfpnSolver::new(2_000_000);
            s2.set_use_tt_engine(false);
            s2.set_delayed_interpositions(true);
            s2.set_solve_mode(SolveMode::ProofDagOnly);
            let t2 = Instant::now();
            let res2 = s2.solve(board);
            let ms2 = t2.elapsed().as_secs_f64() * 1000.0;
            match &res2 {
                DfpnResult::Mate { visits, .. } => {
                    let dag2 = s2
                        .last_proof_dag()
                        .or_else(|| s2.last_covering_proof_dag())
                        .expect("legacy mate must leave a proof DAG")
                        .as_ref()
                        .clone();
                    assert_eq!(
                        check_proof_dag_for_controlled(
                            board,
                            &dag2,
                            attacker,
                            &mut Control::unlimited()
                        ),
                        Ok(true),
                        "legacy-engine DAG must pass independent verification"
                    );
                    let collected2 = collect_or_nodes(board, &dag2, attacker);
                    let qa2: Vec<Board> =
                        collected2.nodes.iter().map(|(b, _)| b.clone()).collect();
                    let (counts2, _, _, _) = classify(src, &qa2, attacker);
                    println!(
                        "QUERY {name} QA2 n={} exact={} fp_only={} none={} legacy_visits={visits} legacy_ms={ms2:.1} legacy_dag_nodes={}",
                        counts2.n,
                        counts2.exact,
                        counts2.fp_only,
                        counts2.none,
                        dag2.nodes.len()
                    );
                }
                other => {
                    println!(
                        "QUERY {name} QA2 unavailable result={other:?} legacy_ms={ms2:.1}"
                    );
                }
            }
            flush();
        }

        // Q_C: playout positions.
        let qc = playout_positions(board, attacker, 0xF007_2026_1203, 400);
        println!("PLAYOUT {name} qc_positions={}", qc.len());

        // Q_B: other works' source OR positions.
        let mut qb: Vec<Board> = Vec::new();
        for (other_name, other) in sources.iter() {
            if other_name != name {
                qb.extend(other.or_positions.iter().cloned());
            }
        }
        let qb = dedupe_boards(&qb);

        let mut cost_positions: Vec<(String, Board)> = Vec::new();
        for (set_name, queries) in [("QA", &qa), ("QB", &qb), ("QC", &qc)] {
            let (counts, fp_only, scan_ms, table_ms) = classify(src, queries, attacker);
            println!(
                "QUERY {name} {set_name} n={} exact={} fp_only={} none={} table_fp_only={} scan_ms={:.2} table_ms={:.2}",
                counts.n, counts.exact, counts.fp_only, counts.none, counts.table_fp_only,
                scan_ms, table_ms
            );
            flush();
            if set_name != "QB" {
                for p in fp_only {
                    cost_positions.push((set_name.to_string(), p));
                }
            }
        }

        // Standalone verified cost of footprint-only positions (cap 25).
        let mut total_cost_visits = 0u64;
        let mut total_cost_ms = 0.0f64;
        let mut measured = 0usize;
        for (set_name, p) in cost_positions.iter().take(25) {
            let (kind, visits, ms, dag_ok) = standalone_cost(p);
            println!(
                "COST {name} set={set_name} key={} verdict={kind} visits={visits} ms={ms:.1} dag_recheck={dag_ok}",
                pos_key(p)
            );
            if kind == "NoMate" {
                println!(
                    "SOUNDNESS_ALERT {name} set={set_name} key={} lemma matched but verified NoMate",
                    pos_key(p)
                );
            }
            total_cost_visits += visits;
            total_cost_ms += ms;
            measured += 1;
        }
        println!(
            "COSTSUM {name} measured={measured} total_fp_only={} sum_visits={total_cost_visits} sum_ms={total_cost_ms:.1} source_visits={} full_visits={visits_a}",
            cost_positions.len(),
            src.solve_visits,
        );
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }
}
