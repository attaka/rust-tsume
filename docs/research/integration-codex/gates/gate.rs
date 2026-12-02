use rust_tsume::board::{Board, Move};
use rust_tsume::movegen::{
    any_evasion, attackers_of, captures_on, checking_moves, evasion_moves, in_check, is_attacked,
    is_attacked_bruteforce, is_mated, legal_moves,
};
use rust_tsume::piece::{Color, PieceKind};
use std::collections::HashSet;
use std::io::{self, BufWriter, Write};

const MAX_DEPTH: usize = 7;

struct Position {
    id: String,
    category: String,
    attacker_turn: bool,
    board: Board,
}

fn load_positions(path: &str) -> Vec<Position> {
    let source = std::fs::read_to_string(path).unwrap();
    let mut ids = HashSet::new();
    source
        .lines()
        .map(|line| {
            let mut fields = line.splitn(4, '\t');
            let id = fields.next().unwrap().to_string();
            assert!(ids.insert(id.clone()), "duplicate ID {id}");
            let category = fields.next().unwrap().to_string();
            let attacker_turn = match fields.next().unwrap() {
                "attacker" => true,
                "defender" => false,
                role => panic!("unexpected role {role} in {id}"),
            };
            let board = Board::from_sfen(fields.next().unwrap())
                .unwrap_or_else(|err| panic!("invalid SFEN for {id}: {err}"));
            Position {
                id,
                category,
                attacker_turn,
                board,
            }
        })
        .collect()
}

fn ordered(moves: &[Move]) -> String {
    moves.iter().map(Move::to_usi).collect::<Vec<_>>().join(",")
}

fn sorted(moves: &[Move]) -> Vec<String> {
    let mut names: Vec<_> = moves.iter().map(Move::to_usi).collect();
    names.sort_unstable();
    names
}

fn check_move_result(board: &Board, moves: &[Move], id: &str) {
    let names = sorted(moves);
    assert!(
        names.windows(2).all(|w| w[0] != w[1]),
        "duplicate move on {id}"
    );
    let mut copy = board.clone();
    for &m in moves {
        let undo = copy.make_move(m);
        assert_eq!(copy.compute_hash(), copy.hash, "incremental hash on {id}");
        assert_eq!(
            (copy.board_hash, copy.board_hash2),
            copy.compute_board_hashes(),
            "incremental board hashes on {id}"
        );
        assert_eq!(
            copy.to_sfen(),
            board.apply(m).to_sfen(),
            "make vs apply on {id}"
        );
        copy.unmake_move(m, undo);
        assert_eq!(&copy, board, "undo on {id} after {}", m.to_usi());
    }
}

fn dump(pos: &Position, output: &mut impl Write) -> io::Result<()> {
    let Position { id, board, .. } = pos;
    let mover = board.turn;
    let opp = mover.opp();
    let checks = checking_moves(board);
    let legal = legal_moves(board);
    let checked = in_check(board, mover);
    let (real, inter) = evasion_moves(board);
    let has_evasion = any_evasion(board);
    check_move_result(board, &legal, id);
    assert!(
        checks.iter().all(|m| legal.contains(m)),
        "nonlegal check on {id}"
    );
    if !in_check(board, opp) {
        let reference: Vec<_> = legal
            .iter()
            .filter(|m| in_check(&board.apply(**m), opp))
            .copied()
            .collect();
        assert_eq!(
            sorted(&checks),
            sorted(&reference),
            "checking filter on {id}"
        );
    }
    if checked {
        let all: Vec<_> = real.iter().chain(&inter).copied().collect();
        assert_eq!(sorted(&legal), sorted(&all), "evasion partition on {id}");
        assert_eq!(has_evasion, !all.is_empty(), "evasion existence on {id}");
    }
    writeln!(
        output,
        "{id}\t{}\tin_check={checked}\tmated={}\tany_evasion={has_evasion}",
        pos.category,
        is_mated(board)
    )?;
    writeln!(output, "{id}\tchecks\t{}", ordered(&checks))?;
    writeln!(output, "{id}\tlegal\t{}", ordered(&legal))?;
    writeln!(output, "{id}\treal\t{}", ordered(&real))?;
    writeln!(output, "{id}\tinter\t{}", ordered(&inter))?;
    for target in 0..81u8 {
        for color in [Color::Black, Color::White] {
            let attacked = is_attacked(board, target, color);
            assert_eq!(
                attacked,
                is_attacked_bruteforce(board, target, color),
                "attack reference on {id} at {target} by {color:?}"
            );
            let attackers = attackers_of(board, target, color);
            writeln!(
                output,
                "{id}\tattacks\t{target}\t{color:?}\t{attacked}\t{attackers:?}"
            )?;
        }
        if board.squares[target as usize]
            .is_some_and(|p| p.color == opp && p.kind != PieceKind::King)
        {
            let captures = captures_on(board, target);
            let reference: Vec<_> = legal.iter().filter(|m| m.to == target).copied().collect();
            assert_eq!(
                sorted(&captures),
                sorted(&reference),
                "capture filter on {id} at {target}"
            );
            writeln!(output, "{id}\tcaptures\t{target}\t{}", ordered(&captures))?;
        }
    }
    Ok(())
}

fn walk_perft(board: &mut Board, attacker_turn: bool, ply: usize, counts: &mut [u64]) {
    counts[ply] += 1;
    if ply + 1 == counts.len() {
        return;
    }
    let (first, second) = if attacker_turn {
        (checking_moves(board), Vec::new())
    } else {
        evasion_moves(board)
    };
    if first.is_empty() && second.is_empty() {
        for count in &mut counts[ply + 1..] {
            *count += 1;
        }
    }
    for mv in first.into_iter().chain(second) {
        let undo = board.make_move(mv);
        walk_perft(board, !attacker_turn, ply + 1, counts);
        board.unmake_move(mv, undo);
    }
}

fn generate(positions: &[Position], output: &mut impl Write) -> io::Result<()> {
    let mut seen = HashSet::new();
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    for pos in positions.iter().filter(|pos| pos.category == "fixture") {
        for episode in 0..8 {
            let mut board = pos.board.clone();
            for ply in 0..10 {
                let mut moves = legal_moves(&board);
                moves.sort_by_key(Move::to_usi);
                if moves.is_empty() {
                    break;
                }
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let mv = moves[(seed % moves.len() as u64) as usize];
                board = board.apply(mv);
                let sfen = board.to_sfen();
                if seen.insert(sfen.clone()) {
                    writeln!(
                        output,
                        "generated/{}/{episode}/{ply}\tgenerated\tattacker\t{sfen}",
                        pos.id
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let positions = load_positions(&args[2]);
    assert!(!positions.is_empty(), "empty manifest");
    let mut output = BufWriter::new(io::stdout().lock());
    match args[1].as_str() {
        "dump" => {
            for pos in &positions {
                dump(pos, &mut output)?;
            }
        }
        "generate" => generate(&positions, &mut output)?,
        "perft" => {
            let depth = args
                .get(3)
                .map(|d| d.parse::<usize>().unwrap())
                .unwrap_or(MAX_DEPTH);
            for pos in &positions {
                let mut board = pos.board.clone();
                let mut counts = vec![0; depth + 1];
                walk_perft(&mut board, pos.attacker_turn, 0, &mut counts);
                assert_eq!(board, pos.board, "perft undo for {}", pos.id);
                writeln!(output, "{}\t{}\t{counts:?}", pos.id, pos.category)?;
                output.flush()?;
            }
        }
        mode => panic!("unexpected mode {mode}"),
    }
    output.flush()
}
