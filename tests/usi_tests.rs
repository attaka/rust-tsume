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

/// End-to-end: launch the binary with no arguments (how a USI GUI
/// launches it), speak USI, and check the replies.
#[test]
fn usi_protocol_end_to_end() {
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;
    use std::time::Duration;

    let exe = env!("CARGO_BIN_EXE_rust-tsume");
    let mut child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn engine");
    let (tx, rx) = mpsc::channel::<String>();
    let stdout = child.stdout.take().unwrap();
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
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "usi").unwrap();
        writeln!(stdin, "isready").unwrap();
        writeln!(stdin, "position sfen 8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        writeln!(stdin, "go mate 10000").unwrap();
        stdin.flush().unwrap();
    }
    let mut seen = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !seen.contains("checkmate") {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for checkmate, got:\n{seen}"
        );
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(line) => {
                seen.push_str(&line);
                seen.push('\n');
            }
            Err(e) => panic!("engine output ended early ({e}), got:\n{seen}"),
        }
    }
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "quit").unwrap();
        stdin.flush().unwrap();
    }
    let _ = child.wait();
    assert!(seen.contains("id name rust-tsume"), "got:\n{seen}");
    assert!(seen.contains("usiok"), "got:\n{seen}");
    assert!(seen.contains("readyok"), "got:\n{seen}");
    assert!(
        seen.contains("G*1b") || seen.contains("G*2a"),
        "got:\n{seen}"
    );
}
