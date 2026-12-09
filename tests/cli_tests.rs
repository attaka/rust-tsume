//! CLI contract tests for the `rust-tsume` binary.
//!
//! These pin the exit codes and user-facing behaviour of argument
//! validation so regressions ("unknown option silently ignored",
//! "missing value panics") fail CI instead of needing manual checks.

use std::io::Write;
use std::process::{Command, Output, Stdio};

const SFEN: &str = "4k4/9/4P4/9/9/9/9/9/4K4 b G 1";

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rust-tsume"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn rust-tsume")
}

fn run_with_stdin(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rust-tsume"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rust-tsume");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("wait for rust-tsume")
}

fn assert_exit_2(output: &Output, context: &str) {
    assert_eq!(output.status.code(), Some(2), "{context}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("usage:"),
        "{context}: stderr should print usage, got {stderr:?}"
    );
}

#[test]
fn help_exits_zero_and_prints_usage() {
    let out = run(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("usage:"));
}

#[test]
fn missing_option_values_are_rejected() {
    for args in [
        vec!["--kif-to-usi"],
        vec![SFEN, "--max-plies"],
        vec![SFEN, "--node-limit"],
        vec![SFEN, "--sakui"],
    ] {
        let out = run(&args);
        assert_exit_2(&out, &format!("{args:?}"));
    }
}

#[test]
fn invalid_numeric_value_is_rejected() {
    assert_exit_2(&run(&[SFEN, "--node-limit", "abc"]), "--node-limit abc");
    assert_exit_2(&run(&[SFEN, "--max-plies", "1.5"]), "--max-plies 1.5");
}

#[test]
fn unreadable_kif_file_is_rejected() {
    let missing = std::env::temp_dir().join("rust-tsume-cli-test-missing.kif");
    let _ = std::fs::remove_file(&missing);
    let out = run(&["--kif-to-usi", missing.to_str().expect("utf-8 path")]);
    assert_exit_2(&out, "unreadable KIF");
}

#[test]
fn unknown_options_are_rejected_in_every_mode() {
    assert_exit_2(&run(&["--bogus"]), "leading --bogus");
    assert_exit_2(&run(&[SFEN, "--bogus"]), "trailing --bogus");
    // USI mode and KIF mode used to ignore everything after the first
    // recognised argument.
    assert_exit_2(&run(&["--usi", "--bogus"]), "usi --bogus");
    assert_exit_2(&run(&["usi", "--bogus"]), "usi --bogus (bare)");
    assert_exit_2(
        &run(&["--kif-to-usi", "whatever.kif", "--bogus"]),
        "kif + --bogus",
    );
}

#[test]
fn bare_invocation_starts_usi_mode() {
    let out = run_with_stdin(&[], "usi\nquit\n");
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("id name rust-tsume"), "stdout: {stdout}");
    assert!(stdout.contains("usiok"), "stdout: {stdout}");
}

#[test]
fn valid_solve_still_succeeds() {
    let out = run(&[SFEN, "--dfpn", "--node-limit", "100000"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("dfpn mate in 1"), "stdout: {stdout}");
}

#[test]
fn explain_prints_a_validated_proof_tree() {
    let out = run(&[SFEN, "--dfpn", "--node-limit", "100000", "--explain"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("explanation nodes"), "stdout: {stdout}");
    assert!(stdout.contains("1. "), "stdout: {stdout}");
    assert!(stdout.contains("mate"), "stdout: {stdout}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("explain error"), "stderr: {stderr}");
}

#[test]
fn truncated_kif_exits_two() {
    let path = std::env::temp_dir().join("rust-tsume-cli-truncated.kif");
    std::fs::write(&path, "1 ５\n").expect("write KIF");
    let out = run(&["--kif-to-usi", path.to_str().expect("utf-8 path")]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("KIF parse error"));
}

#[test]
fn invalid_position_does_not_crash_usi() {
    let out = run_with_stdin(
        &[],
        "usi\nisready\nposition sfen 8k/9/4p4/9/4p4/9/4R4/9/K8 b 18P 1 moves 5g5e 1a1b 5e5c\nquit\n",
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("position error"), "stdout: {stdout}");
    assert!(!stdout.contains("panicked"), "stdout: {stdout}");
}

#[test]
fn analyze_prints_sakui_alternatives() {
    let out = run(&[SFEN, "--sakui", "G*5b", "--analyze"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("ply 1 (attacker)"), "stdout: {stdout}");
    assert!(stdout.contains("alt "), "stdout: {stdout}");
}

#[test]
fn check_separates_solution_from_completeness() {
    // Unique mate in one: the solve result and the (bounded) completeness
    // assessment are reported as separate lines (REQ-001), with C2 naming
    // (proven_bound_strict + nominal_certified=uncertified).
    let out = run(&[SFEN, "--check", "--node-limit", "100000"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("solution: nominal mate in 1"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("proven_bound_strict="), "stdout: {stdout}");
    assert!(
        stdout.contains("nominal_certified=uncertified"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("completeness: CompleteWithNotes"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("defects: none"), "stdout: {stdout}");
    assert!(
        stdout.contains("unverified: report_holds=true unknown_alternatives=0 defender_unique_undetermined=false"),
        "stdout: {stdout}"
    );
}

#[test]
fn check_reports_side_solution_separately() {
    // G*1b and G*2b both mate: a proven 余詰. The solve result is still
    // reported, separately from the Incomplete assessment.
    let out = run(&[
        "8k/9/7PP/9/9/9/9/9/4K4 b 2G 1",
        "--check",
        "--node-limit",
        "100000",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("solution: nominal mate in 1"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("completeness: Incomplete"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("SideSolution"), "stdout: {stdout}");
    assert!(
        stdout.contains("unverified: report_holds=false"),
        "stdout: {stdout}"
    );
}

#[test]
fn alt_budget_zero_records_undecided_plies() {
    // REQ-008 stage 0-1/0-2: the budgeted path prints the tool
    // stamp and per-ply records; a zero budget leaves plies
    // undecided (Unknown), never decided.
    let out = run(&[
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        "--sakui",
        "7e7b+ 9d9g 7f7c",
        "--alt-budget",
        "0",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("tool_commit: "), "stdout: {stdout}");
    assert!(stdout.contains("undecided plies: "), "stdout: {stdout}");
    assert!(
        stdout.contains("sakui outcome: Unknown"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("sakui holds: false"), "stdout: {stdout}");
}

#[test]
fn alt_budget_ply_rejects_bad_format() {
    let out = run(&[
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        "--sakui",
        "7e7b+ 9d9g 7f7c",
        "--alt-budget-ply",
        "2",
    ]);
    assert_exit_2(&out, "--alt-budget-ply without PLY:N");
}

#[test]
fn analysis_json_and_cf_emit_valid_schema_v1_record() {
    let out = run(&[
        SFEN,
        "--sakui",
        "G*5b",
        "--analysis-json",
        "--work-id",
        "cli-smoke",
        "--cf",
        "remove:5c",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\"schema_version\": 1"), "stdout: {stdout}");
    assert!(
        stdout.contains("\"work_id\": \"cli-smoke\""),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("\"structure\":"), "stdout: {stdout}");
    assert!(stdout.contains("\"counterfactuals\":"), "stdout: {stdout}");
    assert!(stdout.contains("\"remove_piece:5c\""), "stdout: {stdout}");
}

#[test]
fn analysis_json_and_cf_require_sakui() {
    assert_exit_2(&run(&[SFEN, "--analysis-json"]), "--analysis-json alone");
    assert_exit_2(&run(&[SFEN, "--cf", "remove:5c"]), "--cf alone");
    assert_exit_2(
        &run(&[SFEN, "--sakui", "G*5b", "--cf", "bogus:1a"]),
        "--cf invalid op",
    );
    assert_exit_2(
        &run(&[SFEN, "--sakui", "G*5b", "--work-id", "orphan"]),
        "--work-id without --analysis-json/--cf",
    );
    assert_exit_2(
        &run(&[SFEN, "--sakui", "G*5b", "--analysis-json", "--work-id", ""]),
        "empty --work-id",
    );
    assert_exit_2(
        &run(&[SFEN, "--sakui", "G*5b", "--analysis-json", "--analyze"]),
        "--analysis-json + --analyze conflict",
    );
    assert_exit_2(
        &run(&[SFEN, "--sakui", "9i9a", "--analysis-json"]),
        "illegal move in --sakui with --analysis-json",
    );
}

#[test]
fn mutually_exclusive_or_orphan_flags_are_rejected() {
    for args in [
        vec![SFEN, "--proof-only", "--explain"],
        vec![SFEN, "--check", "--dfpn"],
        vec![SFEN, "--check", "--proof-only"],
        vec![SFEN, "--check", "--explain"],
        vec![SFEN, "--sakui", "G*5b", "--dfpn"],
        vec![SFEN, "--sakui", "G*5b", "--proof-only"],
        vec![SFEN, "--sakui", "G*5b", "--explain"],
        vec![SFEN, "--alt-budget", "1000"],
        vec![SFEN, "--alt-budget-ply", "1:1000"],
    ] {
        let out = run(&args);
        assert_exit_2(&out, &format!("{args:?}"));
    }
}

#[test]
fn check_prints_req003_separated_lengths_and_ruleset() {
    let out = run(&[
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        "--check",
        "--node-limit",
        "2000000",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("ruleset: tsume-convention-default@0.1.0-draft"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("mate_status: proven_mate"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("length.strict: observed=9 bounds=[?, 9] status=certified_upper_bound claim=strict_mate_upper_bound rule=strict-all-legal@v1 cert=verify_proof_dag_covering(nodes="),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("length.mudaai_excluded: observed=3 bounds=[?, ?] status=uncertified claim=operational_mudaai_length rule=mudaai-filter-pv@operational cert=none"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("length.composition_evaluated: observed=3 bounds=[?, ?] status=uncertified claim=composition_evaluated_candidate rule=tsume-convention-default@0.1.0-draft cert=none"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("author_intent_asserted: false"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("variable_length_policy_undetermined"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("convention_policy_undetermined=true"),
        "stdout: {stdout}"
    );
}

#[test]
fn check_distinguishes_nomate_and_budget_unknown_in_cli() {
    let nomate = run(&[
        "9/9/9/9/4k4/9/9/9/9 b G 1",
        "--check",
        "--node-limit",
        "100000",
    ]);
    assert_eq!(nomate.status.code(), Some(0));
    let nomate_out = String::from_utf8_lossy(&nomate.stdout);
    assert!(
        nomate_out.contains("mate_status: no_mate"),
        "stdout: {nomate_out}"
    );
    assert!(
        nomate_out.contains("[mate_proof]")
            && nomate_out.contains("[convention_candidate]")
            && nomate_out.contains("[candidate_certification]")
            && nomate_out.contains("[completeness]"),
        "stdout: {nomate_out}"
    );
    assert!(
        nomate_out.contains("mate_bound_strict: none (no mate)"),
        "stdout: {nomate_out}"
    );
    assert!(
        nomate_out.contains("strict_representative_line: none (no mate)"),
        "stdout: {nomate_out}"
    );
    assert!(
        !nomate_out.contains("proof_line:"),
        "must not claim proof_line: {nomate_out}"
    );
    assert!(
        nomate_out.contains("candidate_line: none (no mate)"),
        "stdout: {nomate_out}"
    );
    assert!(
        nomate_out.contains("candidate_status: none (no mate)"),
        "stdout: {nomate_out}"
    );
    assert!(
        nomate_out.contains("solution: none (no mate)"),
        "stdout: {nomate_out}"
    );

    let unknown = run(&[
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        "--check",
        "--node-limit",
        "1",
    ]);
    assert_eq!(unknown.status.code(), Some(0));
    let unknown_out = String::from_utf8_lossy(&unknown.stdout);
    assert!(
        unknown_out.contains("mate_status: unknown"),
        "stdout: {unknown_out}"
    );
    assert!(
        unknown_out.contains("[mate_proof]")
            && unknown_out.contains("[convention_candidate]")
            && unknown_out.contains("[candidate_certification]")
            && unknown_out.contains("[completeness]"),
        "stdout: {unknown_out}"
    );
    assert!(
        unknown_out.contains("mate_bound_strict: none (unknown)"),
        "stdout: {unknown_out}"
    );
    assert!(
        unknown_out.contains("strict_representative_line: none (unknown)"),
        "stdout: {unknown_out}"
    );
    assert!(
        !unknown_out.contains("proof_line:"),
        "must not claim proof_line: {unknown_out}"
    );
    assert!(
        unknown_out.contains("candidate_line: none (unknown)"),
        "stdout: {unknown_out}"
    );
    assert!(
        unknown_out.contains("candidate_status: undetermined (mate_unknown)"),
        "stdout: {unknown_out}"
    );
    assert!(
        unknown_out.contains("solution: none (unknown)"),
        "stdout: {unknown_out}"
    );
}

#[test]
fn check_prints_four_separated_sections_for_mudaai_position() {
    let out = run(&[
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        "--check",
        "--node-limit",
        "2000000",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let idx_proof = stdout
        .find("[mate_proof]")
        .expect("missing [mate_proof] section");
    let idx_cand = stdout
        .find("[convention_candidate]")
        .expect("missing [convention_candidate] section");
    let idx_cert = stdout
        .find("[candidate_certification]")
        .expect("missing [candidate_certification] section");
    let idx_comp = stdout
        .find("[completeness]")
        .expect("missing [completeness] section");
    assert!(
        idx_proof < idx_cand && idx_cand < idx_cert && idx_cert < idx_comp,
        "sections out of order: {stdout}"
    );
    assert!(
        stdout.contains(
            "mate_bound_strict: <= 9 plies (certified_upper_bound, cert=verify_proof_dag_covering("
        ),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains(
            "strict_representative_line: strict-model representative line (9 plies; not a standalone forced-mate proof):"
        ),
        "stdout: {stdout}"
    );
    assert!(
        !stdout.contains("proof_line:") && !stdout.contains("strict mate in "),
        "must not present representative PV as standalone strict mate proof: {stdout}"
    );
    assert!(
        stdout.contains("candidate_line: operational shortened line (candidate, status=not_certified): 3 plies:"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("candidate_status: not_certified (reason="),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("solution: nominal mate in 3:"),
        "stdout: {stdout}"
    );
}
