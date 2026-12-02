use rust_tsume::board::{Board, Move};
use rust_tsume::control::{Control, StopReason};
use rust_tsume::kif::sakui_line_from_kif;
use rust_tsume::movegen::{checking_moves, in_check, legal_moves};
use rust_tsume::mudaai::is_interposition;
use rust_tsume::proof::{
    build_proof_dag_for_with_control, check_proof_dag_for_controlled, verify_proof_dag_covering,
    BuildStats, ProofDag, ProofDagNode, ProofId,
};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const MAX_PLIES: usize = 65;
const USAGE: &str = "usage:
  frontier-diagnostic unrestricted NODES MS 'SFEN'
  frontier-diagnostic forced-first NODES MS 'SFEN' SOURCE_MOVE
  frontier-diagnostic source-replies 'SFEN' SOURCE_MOVE
  frontier-diagnostic published-prefix 'SFEN' UTF8_KIF REMAINING_PLIES [MAX_MOVES]";

#[derive(Clone, Copy)]
enum Mode {
    Unrestricted,
    ForcedFirst(Move),
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Unrestricted => "unrestricted",
            Self::ForcedFirst(_) => "forced-first",
        }
    }
}

#[derive(Default)]
struct Phase {
    steps: u64,
    elapsed: Duration,
}

impl Phase {
    fn measure<T>(&mut self, ctl: &mut Control, work: impl FnOnce(&mut Control) -> T) -> T {
        let start = Instant::now();
        let before = ctl.nodes_used();
        let result = work(ctl);
        self.steps = ctl.nodes_used() - before;
        self.elapsed = start.elapsed();
        result
    }
}

#[derive(Default)]
struct Metrics {
    total: Duration,
    build: Phase,
    strict: Phase,
    bound: Phase,
    repetition: Phase,
    builder: BuildStats,
    dag_nodes: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum Unknown {
    Stopped(StopReason),
    IllegalSource,
    NoCompleteProof,
    StrictCheckRejected,
    BoundCheckRejected,
    ExactPathRepetition,
}

impl Unknown {
    fn label(&self) -> &'static str {
        match self {
            Self::Stopped(StopReason::NodeBudget) => "node_budget",
            Self::Stopped(StopReason::MemoryBudget) => "memory_budget",
            Self::Stopped(StopReason::Deadline) => "deadline",
            Self::Stopped(StopReason::Cancelled) => "cancelled",
            Self::IllegalSource => "illegal_source_check",
            Self::NoCompleteProof => "no_complete_proof_within_depth",
            Self::StrictCheckRejected => "strict_check_rejected",
            Self::BoundCheckRejected => "bound_check_rejected",
            Self::ExactPathRepetition => "exact_path_repetition",
        }
    }
}

impl From<StopReason> for Unknown {
    fn from(stop: StopReason) -> Self {
        Self::Stopped(stop)
    }
}

#[derive(Debug)]
struct Certificate {
    dag: ProofDag,
    checked_upper_bound: usize,
}

/// The strict checker has already verified every edge and rejected ProofId
/// cycles. Concrete boards can still repeat under different ProofIds.
fn check_repetition_free(
    board: &Board,
    dag: &ProofDag,
    id: ProofId,
    ancestors: &mut Vec<Board>,
    ctl: &mut Control,
) -> Result<bool, StopReason> {
    ctl.step()?;
    if ancestors.iter().any(|past| {
        past.squares == board.squares
            && past.turn == board.turn
            && past.hand_black == board.hand_black
            && past.hand_white == board.hand_white
    }) {
        return Ok(false);
    }
    ancestors.push(board.clone());
    let result = match &dag.nodes[id.0 as usize] {
        ProofDagNode::Mated => true,
        ProofDagNode::Attack { mv, child } => {
            check_repetition_free(&board.apply(*mv), dag, *child, ancestors, ctl)?
        }
        ProofDagNode::Defend { replies } => {
            let mut all_clear = true;
            for &(mv, child) in replies {
                if !check_repetition_free(&board.apply(mv), dag, child, ancestors, ctl)? {
                    all_clear = false;
                    break;
                }
            }
            all_clear
        }
    };
    ancestors.pop();
    Ok(result)
}

fn certify(
    board: &Board,
    mode: Mode,
    max_plies: usize,
    ctl: &mut Control,
    metrics: &mut Metrics,
) -> Result<Certificate, Unknown> {
    let attacker = board.turn;
    let dag = metrics.build.measure(ctl, |ctl| {
        let outcome = match mode {
            Mode::Unrestricted => build_proof_dag_for_with_control(board, attacker, max_plies, ctl),
            Mode::ForcedFirst(mv) => {
                // The unrestricted builder charges its root internally.
                ctl.step()?;
                if !checking_moves(board).contains(&mv) {
                    return Err(Unknown::IllegalSource);
                }
                let remaining = max_plies.checked_sub(1).ok_or(Unknown::NoCompleteProof)?;
                let defender = board.apply(mv);
                build_proof_dag_for_with_control(&defender, attacker, remaining, ctl)
            }
        };
        metrics.builder = outcome.stats;
        ctl.check_now()?;
        let mut dag = outcome.dag.ok_or(Unknown::NoCompleteProof)?;
        if let Mode::ForcedFirst(mv) = mode {
            let root = dag.add_attack(mv, dag.root);
            dag.set_root(root);
        }
        Ok::<_, Unknown>(dag)
    })?;
    metrics.dag_nodes = dag.len();

    // Strict replay starts at the original root on both arms. A second
    // verified walk derives the longest certified defence line's length.
    let strict = metrics.strict.measure(ctl, |ctl| {
        check_proof_dag_for_controlled(board, &dag, attacker, ctl)
    })?;
    ctl.check_now()?;
    if !strict {
        return Err(Unknown::StrictCheckRejected);
    }
    let checked = metrics.bound.measure(ctl, |ctl| {
        verify_proof_dag_covering(board, &dag, attacker, ctl)
    })?;
    ctl.check_now()?;
    let checked = checked.ok_or(Unknown::BoundCheckRejected)?;
    if checked.upper_bound > max_plies {
        return Err(Unknown::BoundCheckRejected);
    }
    let repetition_free = metrics.repetition.measure(ctl, |ctl| {
        check_repetition_free(board, &dag, dag.root, &mut Vec::new(), ctl)
    })?;
    ctl.check_now()?;
    if !repetition_free {
        return Err(Unknown::ExactPathRepetition);
    }
    Ok(Certificate {
        dag,
        checked_upper_bound: checked.upper_bound,
    })
}

fn run(
    board: &Board,
    mode: Mode,
    max_plies: usize,
    nodes: u64,
    limit: Duration,
) -> Result<(Result<Certificate, Unknown>, Metrics), String> {
    let start = Instant::now();
    let deadline = start.checked_add(limit).ok_or("deadline is out of range")?;
    let mut ctl = Control::new(None, Some(deadline), Some(nodes));
    let mut metrics = Metrics::default();
    let result = certify(board, mode, max_plies, &mut ctl, &mut metrics);
    metrics.total = start.elapsed();
    Ok((result, metrics))
}

struct Inventory {
    root_checks: usize,
    source_rank: Option<usize>,
    replies: Option<(usize, usize)>,
}

fn inventory(board: &Board, source: Option<Move>) -> Inventory {
    let checks = checking_moves(board);
    let source_rank = source.and_then(|mv| checks.iter().position(|&check| check == mv));
    let replies = source.zip(source_rank).map(|(mv, _)| {
        let defender = board.apply(mv);
        let legal = legal_moves(&defender);
        let interpositions = legal
            .iter()
            .filter(|&&reply| is_interposition(&defender, reply))
            .count();
        (legal.len(), interpositions)
    });
    Inventory {
        root_checks: checks.len(),
        source_rank: source_rank.map(|rank| rank + 1),
        replies,
    }
}

fn format_optional<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| value.to_string())
}

fn diagnose(mode: Mode, node_limit: u64, ms: u64, board: &Board) -> Result<(), String> {
    let (result, metrics) = run(
        board,
        mode,
        MAX_PLIES,
        node_limit,
        Duration::from_millis(ms),
    )?;
    let source_move = match mode {
        Mode::Unrestricted => None,
        Mode::ForcedFirst(mv) => Some(mv),
    };
    // Descriptive move inventories are collected after the measured attempt.
    let inventory = inventory(board, source_move);
    let (status, reason, bound, certified_move) = match result {
        Ok(cert) => {
            let ProofDagNode::Attack { mv, .. } = cert.dag.nodes[cert.dag.root.0 as usize] else {
                return Err("verified root had no attacking move".to_owned());
            };
            ("mate", "-", Some(cert.checked_upper_bound), Some(mv))
        }
        Err(why) => ("unknown", why.label(), None, None),
    };
    println!(
        concat!(
            "FRONTIER_DIAGNOSTIC\tmode={}\tstatus={}\treason={}\tdepth={}\tnode_limit={}\ttime_limit_ms={}",
            "\troot_checks={}\tsource_move={}\tsource_generated_rank={}",
            "\tlegal_evasions={}\tlegal_interpositions={}\tchecked_upper_bound={}\tcertified_move={}",
            "\tcontrol_steps={}\tbuild_steps={}\tstrict_steps={}\tbound_steps={}\trepetition_steps={}",
            "\telapsed_us={}\tbuild_us={}\tstrict_us={}\tbound_us={}\trepetition_us={}",
            "\tbuild_calls={}\tmemo_hits={}\tbuild_movegen_us={}\tbuild_key_us={}\tdag_arena_nodes={}"
        ),
        mode.label(),
        status,
        reason,
        MAX_PLIES,
        node_limit,
        ms,
        inventory.root_checks,
        format_optional(source_move.map(|mv| mv.to_usi())),
        format_optional(inventory.source_rank),
        format_optional(inventory.replies.map(|(legal, _)| legal)),
        format_optional(inventory.replies.map(|(_, interpositions)| interpositions)),
        format_optional(bound),
        format_optional(certified_move.map(|mv| mv.to_usi())),
        metrics.build.steps + metrics.strict.steps + metrics.bound.steps + metrics.repetition.steps,
        metrics.build.steps,
        metrics.strict.steps,
        metrics.bound.steps,
        metrics.repetition.steps,
        metrics.total.as_micros(),
        metrics.build.elapsed.as_micros(),
        metrics.strict.elapsed.as_micros(),
        metrics.bound.elapsed.as_micros(),
        metrics.repetition.elapsed.as_micros(),
        metrics.builder.build_calls,
        metrics.builder.memo_hits,
        metrics.builder.movegen_us,
        metrics.builder.sfen_key_us,
        metrics.dag_nodes,
    );
    Ok(())
}

fn published_prefix(
    mut board: Board,
    path: &str,
    remaining: usize,
    limit: usize,
) -> Result<(), String> {
    let kif = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let line = sakui_line_from_kif(&kif).map_err(|error| error.to_string())?;
    let start = line
        .len()
        .checked_sub(remaining)
        .filter(|start| start % 2 == 0 && remaining > 0)
        .ok_or("remaining plies must identify an attacking turn in the KIF")?;
    let suffix = &line[start..];
    for (offset, &mv) in suffix.iter().enumerate() {
        let legal = if offset % 2 == 0 {
            checking_moves(&board)
        } else {
            legal_moves(&board)
        };
        if !legal.contains(&mv) {
            return Err(format!(
                "published move fails replay at ply {}",
                start + offset + 1
            ));
        }
        board = board.apply(mv);
    }
    if suffix.len() % 2 == 0 || !in_check(&board, board.turn) {
        return Err("published line must end on a checked defender turn".to_owned());
    }
    for mv in suffix.iter().take(limit) {
        println!("{}", mv.to_usi());
    }
    Ok(())
}

fn parse_move(usi: &str) -> Result<Move, String> {
    Move::from_usi(usi)
        .filter(|mv| mv.to_usi() == usi)
        .ok_or_else(|| "source move must be canonical USI".to_owned())
}

fn source_replies(board: &Board, source: Move) -> Result<(), String> {
    if !checking_moves(board).contains(&source) {
        return Err("source move must be a legal check".to_owned());
    }
    let defender = board.apply(source);
    for (idx, reply) in legal_moves(&defender).into_iter().enumerate() {
        println!(
            "{}\t{}\t{}\t{}",
            idx + 1,
            reply.to_usi(),
            u8::from(is_interposition(&defender, reply)),
            defender.apply(reply).to_sfen()
        );
    }
    Ok(())
}

fn cli(args: &[String]) -> Result<(), String> {
    match args {
        [cmd, nodes, ms, sfen] if cmd == "unrestricted" => diagnose(
            Mode::Unrestricted,
            nodes.parse().map_err(|_| "invalid node limit")?,
            ms.parse().map_err(|_| "invalid time limit")?,
            &Board::from_sfen(sfen)?,
        ),
        [cmd, nodes, ms, sfen, usi] if cmd == "forced-first" => diagnose(
            Mode::ForcedFirst(parse_move(usi)?),
            nodes.parse().map_err(|_| "invalid node limit")?,
            ms.parse().map_err(|_| "invalid time limit")?,
            &Board::from_sfen(sfen)?,
        ),
        [cmd, sfen, usi] if cmd == "source-replies" => {
            source_replies(&Board::from_sfen(sfen)?, parse_move(usi)?)
        }
        [cmd, sfen, path, remaining, limit @ ..]
            if cmd == "published-prefix" && limit.len() <= 1 =>
        {
            let limit = limit
                .first()
                .map(|n| n.parse::<usize>())
                .transpose()
                .map_err(|_| "invalid prefix limit")?
                .unwrap_or(usize::MAX);
            published_prefix(
                Board::from_sfen(sfen)?,
                path,
                remaining.parse().map_err(|_| "invalid remaining length")?,
                limit,
            )
        }
        _ => Err(USAGE.to_owned()),
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match cli(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATE_IN_ONE: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
    const BRANCHING: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";

    #[test]
    fn both_arms_must_fit_build_and_checks_in_the_same_budget() {
        let board = Board::from_sfen(MATE_IN_ONE).unwrap();
        let unrestricted = certify(
            &board,
            Mode::Unrestricted,
            1,
            &mut Control::unlimited(),
            &mut Metrics::default(),
        )
        .unwrap();
        let ProofDagNode::Attack { mv, .. } =
            unrestricted.dag.nodes[unrestricted.dag.root.0 as usize]
        else {
            panic!("certificate must start with a checking attack");
        };
        assert_eq!(unrestricted.checked_upper_bound, 1);
        let (forced, metrics) =
            run(&board, Mode::ForcedFirst(mv), 1, 8, Duration::from_secs(1)).unwrap();
        assert_eq!(forced.unwrap().checked_upper_bound, 1);
        assert_eq!(
            (
                metrics.build.steps,
                metrics.strict.steps,
                metrics.bound.steps,
                metrics.repetition.steps,
            ),
            (2, 2, 2, 2)
        );

        let (forced, _) = run(&board, Mode::ForcedFirst(mv), 1, 7, Duration::from_secs(1)).unwrap();
        assert_eq!(
            forced.unwrap_err(),
            Unknown::Stopped(StopReason::NodeBudget)
        );
    }

    #[test]
    fn repeated_boards_under_distinct_dag_ids_are_rejected() {
        let root = Board::from_sfen("9/9/9/9/4k4/9/9/9/5R3 b - 1").unwrap();
        let [a1, d1, a2, d2] = ["4i5i", "5e4e", "5i4i", "4e5e"].map(|mv| parse_move(mv).unwrap());
        let mut board = root.clone();
        for (ply, mv) in [a1, d1, a2, d2].into_iter().enumerate() {
            let legal = if ply % 2 == 0 {
                checking_moves(&board)
            } else {
                legal_moves(&board)
            };
            assert!(legal.contains(&mv));
            board = board.apply(mv);
        }
        assert_eq!(board, root);

        // An abbreviated legal path tests the repetition guard itself.
        // The final board uses a separate ID from the DAG root.
        let mut dag = ProofDag::new();
        let d2_id = dag.add_defend(vec![(d2, ProofDag::MATED_ID)]);
        let a2_id = dag.add_attack(a2, d2_id);
        let d1_id = dag.add_defend(vec![(d1, a2_id)]);
        let a1_id = dag.add_attack(a1, d1_id);
        dag.set_root(a1_id);
        assert_eq!(
            check_repetition_free(
                &root,
                &dag,
                dag.root,
                &mut Vec::new(),
                &mut Control::unlimited()
            ),
            Ok(false)
        );
    }

    #[test]
    fn source_must_be_a_legal_check() {
        let board = Board::from_sfen(MATE_IN_ONE).unwrap();
        let quiet = parse_move("G*5e").unwrap();
        assert!(legal_moves(&board).contains(&quiet));
        let illegal = parse_move("R*1b").unwrap();
        assert!(!legal_moves(&board).contains(&illegal));
        for mv in [quiet, illegal] {
            let (result, metrics) = run(
                &board,
                Mode::ForcedFirst(mv),
                1,
                100,
                Duration::from_secs(1),
            )
            .unwrap();
            assert_eq!(result.unwrap_err(), Unknown::IllegalSource);
            assert_eq!(metrics.builder.build_calls, 0);
            assert_eq!(metrics.strict.steps, 0);
            assert_eq!(inventory(&board, Some(mv)).source_rank, None);
        }
    }

    #[test]
    fn forced_first_covers_every_evasion_and_rejects_a_removed_reply() {
        let board = Board::from_sfen(BRANCHING).unwrap();
        let cert = certify(
            &board,
            Mode::Unrestricted,
            9,
            &mut Control::unlimited(),
            &mut Metrics::default(),
        )
        .unwrap();
        let ProofDagNode::Attack { mv, .. } = cert.dag.nodes[cert.dag.root.0 as usize] else {
            panic!("certificate must start with a checking attack");
        };
        let mut forced = certify(
            &board,
            Mode::ForcedFirst(mv),
            9,
            &mut Control::unlimited(),
            &mut Metrics::default(),
        )
        .unwrap();
        assert_eq!(forced.checked_upper_bound, 9);
        let ProofDagNode::Attack { mv: actual, child } =
            forced.dag.nodes[forced.dag.root.0 as usize]
        else {
            panic!("forced certificate must reinstate the attacking root");
        };
        assert_eq!(actual, mv);
        let ProofDagNode::Defend { replies } = &mut forced.dag.nodes[child.0 as usize] else {
            panic!("fixture must have a branching defence");
        };
        let legal = legal_moves(&board.apply(mv));
        assert!(legal.len() > 1);
        assert_eq!(replies.len(), legal.len());
        assert!(legal
            .iter()
            .all(|mv| replies.iter().any(|(reply, _)| reply == mv)));
        replies.pop();
        let checked = check_proof_dag_for_controlled(
            &board,
            &forced.dag,
            board.turn,
            &mut Control::unlimited(),
        );
        assert_eq!(checked, Ok(false));

        let incomplete = certify(
            &board,
            Mode::ForcedFirst(mv),
            7,
            &mut Control::unlimited(),
            &mut Metrics::default(),
        );
        assert_eq!(incomplete.unwrap_err(), Unknown::NoCompleteProof);
    }
}
