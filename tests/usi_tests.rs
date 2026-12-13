use rust_tsume::board::Board;
use rust_tsume::usi::{
    apply_setoption, format_bestmove_result, format_mate_result, parse_go, parse_position,
    solve_mate, GoParams, UsiMateResult, UsiOptions, STARTPOS_SFEN,
};
use std::io::Write;
use std::process::{Command, Stdio};

fn tokens(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

#[test]
fn parse_position_sfen() {
    let b = parse_position(&tokens("position sfen 8k/9/8P/9/9/9/9/9/7R1 b G 1")).unwrap();
    assert_eq!(b.to_sfen(), "8k/9/8P/9/9/9/9/9/7R1 b G 1");
}

#[test]
fn parse_position_startpos_and_moves() {
    let start = Board::from_sfen(STARTPOS_SFEN).unwrap();
    let b = parse_position(&tokens("position startpos moves 7g7f 3c3d")).unwrap();
    let expected = start.apply(rust_tsume::board::Move::from_usi("7g7f").unwrap());
    let expected = expected.apply(rust_tsume::board::Move::from_usi("3c3d").unwrap());
    assert_eq!(b, expected);
}

#[test]
fn parse_position_sfen_with_moves_and_bad_move() {
    let b = parse_position(&tokens(
        "position sfen 8k/9/8P/9/9/9/9/9/7R1 b G 1 moves G*1b",
    ))
    .unwrap();
    assert_eq!(b.turn, rust_tsume::piece::Color::White);
    assert!(parse_position(&tokens(
        "position sfen 8k/9/8P/9/9/9/9/9/7R1 b G 1 moves G*9z"
    ))
    .is_err());
    // Drop of a piece not in hand must be rejected, not panic.
    assert!(parse_position(&tokens(
        "position sfen 8k/9/8P/9/9/9/9/9/7R1 b G 1 moves P*1b"
    ))
    .is_err());
}

#[test]
fn parse_go_variants() {
    let g = parse_go(&tokens("go mate 10000"));
    assert!(g.mate);
    assert_eq!(g.mate_ms, Some(10000));
    assert!(!g.infinite);

    let g = parse_go(&tokens("go mate infinite"));
    assert!(g.mate);
    assert!(g.infinite);
    assert_eq!(g.mate_ms, None);

    let g = parse_go(&tokens("go depth 7"));
    assert_eq!(g.depth, Some(7));

    let g = parse_go(&tokens("go nodes 12345"));
    assert_eq!(g.nodes, Some(12345));
}

#[test]
fn setoption_updates() {
    let mut opts = UsiOptions::default();
    apply_setoption(&mut opts, &tokens("setoption name UseDFPN value false")).unwrap();
    assert!(!opts.use_dfpn);
    apply_setoption(&mut opts, &tokens("setoption name NodeLimit value 42")).unwrap();
    assert_eq!(opts.node_limit, 42);
    apply_setoption(&mut opts, &tokens("setoption name MaxPlies value 11")).unwrap();
    assert_eq!(opts.max_plies, 11);
    assert!(apply_setoption(&mut opts, &tokens("setoption name Nope value 1")).is_err());
}

#[test]
fn solve_mate_in_one_via_usi() {
    let board = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
    let go = GoParams {
        mate: true,
        mate_ms: Some(10_000),
        ..Default::default()
    };
    let result = solve_mate(&board, &UsiOptions::default(), &go, None);
    match &result {
        UsiMateResult::Mate(pv) => assert_eq!(pv.len(), 1),
        other => panic!("expected mate, got {other:?}"),
    }
    assert!(format_mate_result(&result).starts_with("checkmate "));
    assert!(format_bestmove_result(&result).starts_with("bestmove "));
}

#[test]
fn solve_z076_via_usi_is_excl_no_mudaai() {
    // The USI checkmate line must be the mudaai-excluded 3-move line with no
    // interposition in it, not the strict 9-ply line.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let go = GoParams {
        mate: true,
        mate_ms: Some(30_000),
        ..Default::default()
    };
    let result = solve_mate(&board, &UsiOptions::default(), &go, None);
    match &result {
        UsiMateResult::Mate(pv) => {
            assert_eq!(
                pv.len(),
                3,
                "pv: {:?}",
                pv.iter().map(|m| m.to_usi()).collect::<Vec<_>>()
            );
            let mut cur = board.clone();
            for (i, mv) in pv.iter().enumerate() {
                if i % 2 == 1 {
                    assert!(
                        !rust_tsume::mudaai::is_interposition(&cur, *mv),
                        "checkmate line contains interposition {}",
                        mv.to_usi()
                    );
                }
                cur = cur.apply(*mv);
            }
        }
        other => panic!("expected mate (mudaai-exclusion), got {other:?}"),
    }
    assert!(format_mate_result(&result).starts_with("checkmate 7e7b+"));
}

#[test]
fn solve_nomate_via_usi() {
    // Bare king + one gold in hand: df-pn proves there is no mate.
    let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    let go = GoParams {
        mate: true,
        mate_ms: Some(10_000),
        ..Default::default()
    };
    let result = solve_mate(&board, &UsiOptions::default(), &go, None);
    assert_eq!(result, UsiMateResult::Nomate);
    assert_eq!(format_mate_result(&result), "checkmate nomate");
}

#[test]
fn solve_depth_limited_no_mate_is_timeout_not_nomate() {
    // Regression (review P0-3, 2026-12-01): "no mate within depth N"
    // is not a no-mate proof. z076 is mate in 3 (excl), so depth 1
    // must answer timeout, never nomate -- on both the `go depth`
    // path and the UseDFPN=false path.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let go = GoParams {
        mate: true,
        depth: Some(1),
        ..Default::default()
    };
    assert_eq!(
        solve_mate(&board, &UsiOptions::default(), &go, None),
        UsiMateResult::Timeout
    );
    let opts = UsiOptions {
        use_dfpn: false,
        max_plies: 1,
        ..Default::default()
    };
    let go2 = GoParams {
        mate: true,
        mate_ms: Some(10_000),
        ..Default::default()
    };
    assert_eq!(
        solve_mate(&board, &opts, &go2, None),
        UsiMateResult::Timeout
    );
}

#[test]
fn parse_position_rejects_illegal_moves_without_panic() {
    // Regression (review P1-7, 2026-12-01): promoting the king used
    // to panic inside Board::apply.
    assert!(parse_position(&tokens("position startpos moves 5i5h+")).is_err());
    // A pawn cannot jump two squares.
    assert!(parse_position(&tokens("position startpos moves 7g7e")).is_err());
    // Moving the opponent's piece (a white pawn on black's turn).
    assert!(parse_position(&tokens("position startpos moves 3c3d")).is_err());
    // Dropping a king is not a legal move.
    assert!(parse_position(&tokens(
        "position sfen 8k/9/8P/9/9/9/9/9/7R1 b G 1 moves K*1b"
    ))
    .is_err());
}

#[test]
fn sfen_rejects_impossible_hand_counts_without_panic() {
    // Regression (review P1-7, 2026-12-01): `20P` used to panic on
    // the Zobrist hand table (20 entries per kind).
    assert!(Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b 20P 1").is_err());
    assert!(Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b 3R 1").is_err());
    assert!(Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b 99999999999999999999P 1").is_err());
    // The maximum real counts still parse.
    assert!(Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b 18P2R2B4G4S4N4L 1").is_ok());
}

#[test]
fn solve_timeout_when_budget_too_small() {
    // z076 cannot be solved with a visit budget of 10; the engine must
    // say timeout, never nomate.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let opts = UsiOptions {
        node_limit: 10,
        max_plies: 1, // keep the fallback from solving it either
        ..Default::default()
    };
    let go = GoParams {
        mate: true,
        infinite: true,
        nodes: Some(10),
        ..Default::default()
    };
    let result = solve_mate(&board, &opts, &go, None);
    assert_eq!(result, UsiMateResult::Timeout);
    assert_eq!(format_mate_result(&result), "checkmate timeout");
}

/// Overall deadline for waiting on a USI response line.
///
/// Set to 3x the standard `go mate 10000` (10s) budget so debug builds and
/// loaded CI runners have 20s of headroom without spurious timeout panics,
/// while true hangs still fail within a finite bound.
const DEFAULT_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Overall deadline for child process shutdown after sending `quit`.
const QUIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Open-board bare-king position with 2B+4S in hand: no short mate and a huge
/// checking tree, so `go mate infinite` with `NodeLimit = 1000000000` remains
/// actively searching in both debug and release builds until cancelled.
const LONG_SEARCH_SFEN: &str = "9/9/9/9/4k4/9/9/9/9 b 2B4S 1";
const MATE_IN_ONE_A_SFEN: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
const MATE_IN_ONE_B_SFEN: &str = "4k4/9/4P4/9/9/9/9/9/4K4 b G 1";
const NOMATE_SFEN: &str = "9/9/9/9/4k4/9/9/9/9 b G 1";

/// Read lines from `rx` until a line starts with `prefix` or `timeout` elapses.
///
/// Waits up to the full `timeout` across arbitrary silent intervals (no short
/// fixed per-`recv_timeout` panic), fails immediately on channel disconnect,
/// and includes prefix, elapsed time, and received lines on error.
fn recv_until_prefix(
    rx: &std::sync::mpsc::Receiver<String>,
    prefix: &str,
    timeout: std::time::Duration,
) -> Result<Vec<String>, String> {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Instant;

    let mut lines = Vec::new();
    let started = Instant::now();
    let deadline = started + timeout;
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(format!(
                "timed out waiting for prefix {prefix:?} after {:?} (limit {:?}); received {} line(s):\n{}",
                started.elapsed(),
                timeout,
                lines.len(),
                lines.join("\n")
            ));
        };
        match rx.recv_timeout(remaining) {
            Ok(line) => {
                let matched = line.starts_with(prefix);
                lines.push(line);
                if matched {
                    return Ok(lines);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "timed out waiting for prefix {prefix:?} after {:?} (limit {:?}); received {} line(s):\n{}",
                        started.elapsed(),
                        timeout,
                        lines.len(),
                        lines.join("\n")
                    ));
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(format!(
                    "engine output channel disconnected while waiting for prefix {prefix:?} after {:?}; received {} line(s):\n{}",
                    started.elapsed(),
                    lines.len(),
                    lines.join("\n")
                ));
            }
        }
    }
}

/// End-to-end: launch the binary with no arguments (how a USI GUI
/// launches it), speak USI, and check the replies.
#[test]
fn usi_protocol_end_to_end() {
    let mut usi = UsiSession::spawn();
    usi.send("usi");
    usi.send("isready");
    let init = usi.read_until_prefix("readyok");
    usi.send(&format!("position sfen {MATE_IN_ONE_A_SFEN}"));
    usi.send("go mate 10000");
    let mate = usi.read_until_prefix("checkmate ");
    usi.quit();

    let mut seen_lines = init;
    seen_lines.extend(mate);
    let seen = seen_lines.join("\n");
    assert!(seen.contains("id name rust-tsume"), "got:\n{seen}");
    assert!(seen.contains("usiok"), "got:\n{seen}");
    assert!(seen.contains("readyok"), "got:\n{seen}");
    assert!(
        seen.contains("G*1b") || seen.contains("G*2a"),
        "got:\n{seen}"
    );
}

struct UsiSession {
    child: std::process::Child,
    rx: std::sync::mpsc::Receiver<String>,
}

impl UsiSession {
    fn spawn() -> Self {
        use std::io::{BufRead, BufReader};
        use std::sync::mpsc;

        let exe = env!("CARGO_BIN_EXE_rust-tsume");
        let mut child = Command::new(exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn engine");
        let (tx, rx) = mpsc::channel::<String>();
        let stdout = child.stdout.take().expect("piped stdout");
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Self { child, rx }
    }

    fn send(&mut self, cmd: &str) {
        let stdin = self.child.stdin.as_mut().expect("piped stdin");
        writeln!(stdin, "{cmd}").expect("write stdin");
        stdin.flush().expect("flush stdin");
    }

    fn read_until_prefix(&self, prefix: &str) -> Vec<String> {
        recv_until_prefix(&self.rx, prefix, DEFAULT_READ_TIMEOUT)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn init_usi(&mut self) {
        self.send("usi");
        self.send("isready");
        let init = self.read_until_prefix("readyok");
        assert!(init.iter().any(|l| l == "usiok"), "init: {init:?}");
    }

    /// Start an open-ended search and synchronize via USI protocol probes
    /// rather than fixed sleeps so tests stay deterministic under load.
    fn start_active_search(&mut self) {
        self.send("setoption name NodeLimit value 1000000000");
        self.send(&format!("position sfen {LONG_SEARCH_SFEN}"));
        self.send("go mate infinite");
        self.send("go mate 1000");
        assert_eq!(
            self.read_until_prefix("info string already searching"),
            vec!["info string already searching"]
        );
        self.send("isready");
        assert_eq!(self.read_until_prefix("readyok"), vec!["readyok"]);
        self.send("go mate 1000");
        assert_eq!(
            self.read_until_prefix("info string already searching"),
            vec!["info string already searching"]
        );
    }

    fn quit(mut self) {
        use std::time::{Duration, Instant};

        self.send("quit");
        drop(self.child.stdin.take());
        let started = Instant::now();
        let deadline = started + QUIT_TIMEOUT;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    assert!(status.success(), "engine exited with {status} after quit");
                    return;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        panic!(
                            "engine did not exit within {:?} after quit (elapsed {:?})",
                            QUIT_TIMEOUT,
                            started.elapsed()
                        );
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    panic!("failed waiting for engine exit after quit: {e}");
                }
            }
        }
    }
}

impl Drop for UsiSession {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn usi_invalid_position_invalidates_previous_board_and_recovers() {
    let mut usi = UsiSession::spawn();
    usi.init_usi();

    // 1. Valid position -> mate solved.
    usi.send(&format!("position sfen {MATE_IN_ONE_A_SFEN}"));
    usi.send("go mate 10000");
    let first = usi.read_until_prefix("checkmate ");
    let first_reply = first.last().expect("checkmate line");
    assert!(
        first_reply == "checkmate G*1b" || first_reply == "checkmate G*2a",
        "unexpected first mate: {first:?}"
    );

    // 2. Invalid position -> clears previous board; go mate must not return old solution or nomate.
    usi.send("position startpos moves 5i5h+");
    usi.send("d");
    usi.send("go mate 10000");
    let after_invalid = usi.read_until_prefix("checkmate ");
    assert!(
        after_invalid
            .iter()
            .any(|l| l == "info string position error: illegal move 5i5h+"),
        "missing position error: {after_invalid:?}"
    );
    assert!(
        after_invalid
            .iter()
            .any(|l| l == "info string no valid position"),
        "expected no valid position on `d`: {after_invalid:?}"
    );
    assert!(
        !after_invalid.iter().any(|l| l.contains(MATE_IN_ONE_A_SFEN)),
        "stale SFEN leaked after invalid position: {after_invalid:?}"
    );
    assert!(
        after_invalid
            .iter()
            .any(|l| l == "info string go error: no valid position"),
        "missing go error: {after_invalid:?}"
    );
    let invalid_reply = after_invalid.last().expect("checkmate line");
    assert_eq!(invalid_reply, "checkmate timeout", "got: {after_invalid:?}");
    assert_ne!(invalid_reply, "checkmate nomate");
    assert!(!invalid_reply.contains("G*1b") && !invalid_reply.contains("G*2a"));

    // 3. Plain `go` without a valid position must report error + resign.
    usi.send("go");
    let plain_go = usi.read_until_prefix("bestmove ");
    assert!(
        plain_go
            .iter()
            .any(|l| l == "info string go error: no valid position"),
        "missing go error for plain go: {plain_go:?}"
    );
    assert_eq!(plain_go.last().unwrap(), "bestmove resign");

    // 4. `usinewgame` also leaves no valid position until `position` is sent.
    usi.send("usinewgame");
    usi.send("go mate 10000");
    let after_newgame = usi.read_until_prefix("checkmate ");
    assert!(
        after_newgame
            .iter()
            .any(|l| l == "info string go error: no valid position"),
        "missing go error after usinewgame: {after_newgame:?}"
    );
    assert_eq!(after_newgame.last().unwrap(), "checkmate timeout");

    // 5. Re-entering a valid position recovers and solves correctly.
    usi.send(&format!("position sfen {MATE_IN_ONE_A_SFEN}"));
    usi.send("go mate 10000");
    let recovered = usi.read_until_prefix("checkmate ");
    let recovered_reply = recovered.last().expect("checkmate line");
    assert!(
        recovered_reply == "checkmate G*1b" || recovered_reply == "checkmate G*2a",
        "unexpected recovered mate: {recovered:?}"
    );

    usi.quit();
}

#[test]
fn usi_startup_and_malformed_sfen_require_valid_position() {
    let mut usi = UsiSession::spawn();
    usi.init_usi();

    // Before any `position` command, `go mate` must not search an implicit board.
    usi.send("go mate 200");
    let initial = usi.read_until_prefix("checkmate ");
    assert!(
        initial
            .iter()
            .any(|l| l == "info string go error: no valid position"),
        "expected go error on startup: {initial:?}"
    );
    assert_eq!(initial.last().unwrap(), "checkmate timeout");

    // Load a valid unique-mate position (G*5b).
    usi.send(&format!("position sfen {MATE_IN_ONE_B_SFEN}"));
    usi.send("go mate 10000");
    let solved = usi.read_until_prefix("checkmate ");
    assert_eq!(solved.last().unwrap(), "checkmate G*5b");

    // Malformed SFEN invalidates the prior position.
    usi.send("position sfen not-a-valid-sfen");
    usi.send("go mate 10000");
    let malformed = usi.read_until_prefix("checkmate ");
    assert!(
        malformed
            .iter()
            .any(|l| l.starts_with("info string position error:")),
        "missing position error: {malformed:?}"
    );
    assert!(
        malformed
            .iter()
            .any(|l| l == "info string go error: no valid position"),
        "missing go error: {malformed:?}"
    );
    let malformed_reply = malformed.last().expect("checkmate line");
    assert_eq!(malformed_reply, "checkmate timeout");
    assert_ne!(malformed_reply, "checkmate G*5b");
    assert_ne!(malformed_reply, "checkmate nomate");

    // Re-entering a valid position recovers and solves G*5b again.
    usi.send(&format!("position sfen {MATE_IN_ONE_B_SFEN}"));
    usi.send("go mate 10000");
    let recovered = usi.read_until_prefix("checkmate ");
    assert_eq!(recovered.last().unwrap(), "checkmate G*5b");

    usi.quit();
}

#[test]
fn usi_invalid_position_during_active_search_invalidates_and_recovers() {
    let mut usi = UsiSession::spawn();
    usi.init_usi();

    usi.start_active_search();
    usi.send("position startpos moves 5i5h+");
    usi.send("d");
    usi.send("sfen");
    usi.send("go mate 10000");
    usi.send("isready");

    let lines = usi.read_until_prefix("readyok");
    assert_eq!(
        lines,
        vec![
            "checkmate timeout",
            "info string position error: illegal move 5i5h+",
            "info string no valid position",
            "info string no valid position",
            "info string go error: no valid position",
            "checkmate timeout",
            "readyok",
        ]
    );

    usi.send(&format!("position sfen {MATE_IN_ONE_B_SFEN}"));
    usi.send("sfen");
    usi.send("go mate 10000");
    let recovered = usi.read_until_prefix("checkmate ");
    assert_eq!(
        recovered,
        vec![
            format!("info string {MATE_IN_ONE_B_SFEN}"),
            "checkmate G*5b".to_string(),
        ]
    );
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    usi.quit();
}

#[test]
fn usi_active_search_position_switch_does_not_mix_results() {
    let mut usi = UsiSession::spawn();
    usi.init_usi();

    // 1. Active search -> valid position switch with `sfen` boundary marker -> `go mate`.
    usi.start_active_search();
    usi.send(&format!("position sfen {MATE_IN_ONE_B_SFEN}"));
    usi.send("sfen");
    usi.send("go mate 10000");
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec!["checkmate timeout"]
    );
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec![
            format!("info string {MATE_IN_ONE_B_SFEN}"),
            "checkmate G*5b".to_string(),
        ]
    );
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    // 2. Active search -> valid position switch back-to-back without intermediate marker -> `go mate`.
    usi.start_active_search();
    usi.send(&format!("position sfen {MATE_IN_ONE_A_SFEN}"));
    usi.send("go mate 10000");
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec!["checkmate timeout"]
    );
    let second = usi.read_until_prefix("checkmate ");
    assert_eq!(second.len(), 1, "unexpected extra lines: {second:?}");
    assert!(
        second[0] == "checkmate G*1b" || second[0] == "checkmate G*2a",
        "unexpected mate after switch: {second:?}"
    );
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    // 3. Active search -> switch to proven no-mate position -> `go mate`.
    usi.start_active_search();
    usi.send(&format!("position sfen {NOMATE_SFEN}"));
    usi.send("go mate 10000");
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec!["checkmate timeout"]
    );
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec!["checkmate nomate"]
    );
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    usi.quit();
}

#[test]
fn usi_stop_races_with_invalid_and_valid_position_reentry() {
    let mut usi = UsiSession::spawn();
    usi.init_usi();

    // 1. Repeated `stop` while idle produces no extra terminal output.
    usi.send("stop");
    usi.send("stop");
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    // 2. Repeated `stop` during active search emits exactly one `checkmate timeout`.
    usi.start_active_search();
    usi.send("stop");
    usi.send("stop");
    usi.send("stop");
    usi.send("isready");
    assert_eq!(
        usi.read_until_prefix("readyok"),
        vec!["checkmate timeout", "readyok"]
    );

    // 3. Active search -> `stop` -> invalid `position` -> `go mate` -> valid `position` -> `go mate`.
    usi.start_active_search();
    usi.send("stop");
    usi.send("position startpos moves 5i5h+");
    usi.send("go mate 10000");
    usi.send("isready");
    assert_eq!(
        usi.read_until_prefix("readyok"),
        vec![
            "checkmate timeout",
            "info string position error: illegal move 5i5h+",
            "info string go error: no valid position",
            "checkmate timeout",
            "readyok",
        ]
    );
    usi.send(&format!("position sfen {MATE_IN_ONE_B_SFEN}"));
    usi.send("go mate 10000");
    assert_eq!(usi.read_until_prefix("checkmate "), vec!["checkmate G*5b"]);
    usi.send("stop");
    usi.send("stop");
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    // 4. Active search -> `stop` -> valid `position` re-entry -> restart search.
    usi.start_active_search();
    usi.send("stop");
    usi.send(&format!("position sfen {MATE_IN_ONE_A_SFEN}"));
    usi.send("sfen");
    usi.send("go mate 10000");
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec!["checkmate timeout"]
    );
    let restarted = usi.read_until_prefix("checkmate ");
    assert_eq!(restarted.len(), 2, "unexpected lines: {restarted:?}");
    assert_eq!(restarted[0], format!("info string {MATE_IN_ONE_A_SFEN}"));
    assert!(
        restarted[1] == "checkmate G*1b" || restarted[1] == "checkmate G*2a",
        "unexpected restarted mate: {restarted:?}"
    );
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    // 5. Active search -> `stop` -> `NOMATE_SFEN` -> restart search.
    usi.start_active_search();
    usi.send("stop");
    usi.send(&format!("position sfen {NOMATE_SFEN}"));
    usi.send("go mate 10000");
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec!["checkmate timeout"]
    );
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec!["checkmate nomate"]
    );
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    usi.quit();
}

#[test]
fn usi_usinewgame_clears_valid_position_and_sfen_alias_matches_d() {
    let mut usi = UsiSession::spawn();
    usi.init_usi();

    // 1. Startup (no valid position): both `d` and `sfen` report no valid position.
    usi.send("d");
    usi.send("sfen");
    usi.send("isready");
    assert_eq!(
        usi.read_until_prefix("readyok"),
        vec![
            "info string no valid position",
            "info string no valid position",
            "readyok",
        ]
    );

    // 2. Load valid position: both `d` and `sfen` report the loaded SFEN, and `go mate` solves it.
    usi.send(&format!("position sfen {MATE_IN_ONE_B_SFEN}"));
    usi.send("d");
    usi.send("sfen");
    usi.send("isready");
    assert_eq!(
        usi.read_until_prefix("readyok"),
        vec![
            format!("info string {MATE_IN_ONE_B_SFEN}"),
            format!("info string {MATE_IN_ONE_B_SFEN}"),
            "readyok".to_string(),
        ]
    );
    usi.send("go mate 10000");
    assert_eq!(usi.read_until_prefix("checkmate "), vec!["checkmate G*5b"]);
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    // 3. `usinewgame` from a valid position clears it so both `d`/`sfen` and `go`/`go mate` reject.
    usi.send("usinewgame");
    usi.send("d");
    usi.send("sfen");
    usi.send("go mate 10000");
    usi.send("go");
    usi.send("isready");
    assert_eq!(
        usi.read_until_prefix("readyok"),
        vec![
            "info string no valid position",
            "info string no valid position",
            "info string go error: no valid position",
            "checkmate timeout",
            "info string go error: no valid position",
            "bestmove resign",
            "readyok",
        ]
    );

    // 4. `usinewgame` during an active search stops it and clears the board.
    usi.start_active_search();
    usi.send("usinewgame");
    usi.send("sfen");
    usi.send("go mate 10000");
    usi.send("isready");
    assert_eq!(
        usi.read_until_prefix("readyok"),
        vec![
            "checkmate timeout",
            "info string no valid position",
            "info string go error: no valid position",
            "checkmate timeout",
            "readyok",
        ]
    );

    // 5. Re-entering a valid position recovers.
    usi.send(&format!("position sfen {MATE_IN_ONE_B_SFEN}"));
    usi.send("sfen");
    usi.send("go mate 10000");
    assert_eq!(
        usi.read_until_prefix("checkmate "),
        vec![
            format!("info string {MATE_IN_ONE_B_SFEN}"),
            "checkmate G*5b".to_string(),
        ]
    );
    usi.send("isready");
    assert_eq!(usi.read_until_prefix("readyok"), vec!["readyok"]);

    usi.quit();
}

#[test]
fn recv_until_prefix_helper_reports_diagnostics_and_handles_disconnect() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    // 1. Timeout includes waited prefix, elapsed time, and received lines.
    let (tx, rx) = mpsc::channel::<String>();
    tx.send("info string partial".to_string()).unwrap();
    let err = recv_until_prefix(&rx, "checkmate ", Duration::from_millis(50))
        .expect_err("expected timeout");
    assert!(err.contains("checkmate "), "err: {err}");
    assert!(err.contains("info string partial"), "err: {err}");
    assert!(err.contains("timed out"), "err: {err}");
    assert!(err.contains("after "), "err: {err}");

    // 2. Channel disconnect fails promptly instead of waiting for the full timeout.
    let (tx2, rx2) = mpsc::channel::<String>();
    tx2.send("info string partial".to_string()).unwrap();
    drop(tx2);
    let started = Instant::now();
    let err2 = recv_until_prefix(&rx2, "checkmate ", Duration::from_secs(10))
        .expect_err("expected disconnect error");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "disconnect took too long: {:?}",
        started.elapsed()
    );
    assert!(err2.contains("disconnected"), "err2: {err2}");
    assert!(err2.contains("checkmate "), "err2: {err2}");
    assert!(err2.contains("info string partial"), "err2: {err2}");

    // 3. Delayed line within the overall deadline succeeds.
    let (tx3, rx3) = mpsc::channel::<String>();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        let _ = tx3.send("checkmate G*5b".to_string());
    });
    let lines = recv_until_prefix(&rx3, "checkmate ", Duration::from_secs(2))
        .expect("expected delayed reply before deadline");
    assert_eq!(lines, vec!["checkmate G*5b"]);
    handle.join().unwrap();
}
