//! Experiment A harness (Issue #21): move-set dump + microbenchmarks.
//! **make/unmake variant** — ported from PR #12 (phase-t-adaptive-estimation)
//! per the 2026-12-02 integration decision (Issue #36): the perft walk and the
//! `make_unmake` microbenchmark use `Board::make_move`/`unmake_move` instead of
//! `Board::apply` (clone). The apply/clone variant remains available as
//! `foundation_dump.rs`; this file is an independent addition and does not
//! modify it. Dump output is identical to the apply/clone variant.
//!
//! Modes:
//!   dump  --corpus <tsv>            : per-position sorted USI move sets + flags (for cross-engine agreement)
//!   bench --corpus <tsv> [--reps N] : per-position per-op median ns/op + allocation counts

use rust_tsume::board::Board;
use rust_tsume::movegen::{
    any_evasion, attackers_of, checking_moves, evasion_moves, in_check, is_mated, legal_moves,
};
use rust_tsume::piece::Color;
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

// ---- counting allocator (allocation counts per op) ----
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
struct CountingAlloc;
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        System.realloc(ptr, layout, new_size)
    }
}
#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn allocs_since(mark: u64) -> u64 {
    ALLOC_COUNT.load(Ordering::Relaxed) - mark
}
fn alloc_mark() -> u64 {
    ALLOC_COUNT.load(Ordering::Relaxed)
}

struct Pos {
    name: String,
    category: String,
    sfen: String,
}

/// Read a trusted benchmark corpus. Positions are parsed downstream with
/// [`Board::from_sfen_unchecked`] because the corpus intentionally includes
/// edge cases with impossible material (e.g. `edge_crowded` has three
/// bishops) that the strict `from_sfen` material check rejects. The corpus is
/// a curated local file, not untrusted input.
fn read_corpus(path: &str) -> Vec<Pos> {
    let text = std::fs::read_to_string(path).expect("read corpus");
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if i == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        out.push(Pos {
            name: cols[0].to_string(),
            category: cols[1].to_string(),
            sfen: cols[2].to_string(),
        });
    }
    out
}

fn sorted_usi(moves: &[rust_tsume::board::Move]) -> Vec<String> {
    let mut v: Vec<String> = moves.iter().map(|m| m.to_usi()).collect();
    v.sort();
    v.dedup();
    v
}

fn mate_in_1(board: &Board) -> bool {
    for mv in checking_moves(board) {
        let next = board.apply(mv);
        if is_mated(&next) {
            return true;
        }
    }
    false
}

fn do_dump(corpus: &[Pos]) {
    println!("board_size_bytes={}", std::mem::size_of::<Board>());
    for p in corpus {
        let board =
            Board::from_sfen_unchecked(&p.sfen).unwrap_or_else(|e| panic!("{}: {}", p.name, e));
        let checks = sorted_usi(&checking_moves(&board));
        let legal = sorted_usi(&legal_moves(&board));
        let in_chk = in_check(&board, board.turn);
        let evasions = if in_chk {
            let (real, inter) = evasion_moves(&board);
            let mut all: Vec<String> = real
                .iter()
                .chain(inter.iter())
                .map(|m| m.to_usi())
                .collect();
            all.sort();
            all.dedup();
            all.join(",")
        } else {
            "-".to_string()
        };
        println!(
            "POS\t{}\t{}\tin_check={}\tmated={}\tmate1={}\tchecks_n={}\tchecks={}\tevasions={}\tlegal_n={}\tlegal={}",
            p.name,
            p.category,
            in_chk as u8,
            is_mated(&board) as u8,
            mate_in_1(&board) as u8,
            checks.len(),
            checks.join(","),
            evasions,
            legal.len(),
            legal.join(",")
        );
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Time `f` adaptively: choose iteration count so one sample takes >= ~20ms,
/// repeat `reps` times, return median ns/op.
fn bench_op<F: FnMut() -> u64>(reps: usize, mut f: F) -> (f64, u64) {
    // calibration
    let mut iters: u64 = 1;
    loop {
        let t = Instant::now();
        let mut sink = 0u64;
        for _ in 0..iters {
            sink = sink.wrapping_add(f());
        }
        black_box(sink);
        let el = t.elapsed().as_nanos() as f64;
        if el >= 20_000_000.0 || iters >= 1_000_000 {
            break;
        }
        iters *= 4;
    }
    let mut samples = Vec::new();
    let mut last_allocs = 0u64;
    for _ in 0..reps {
        let mark = alloc_mark();
        let t = Instant::now();
        let mut sink = 0u64;
        for _ in 0..iters {
            sink = sink.wrapping_add(f());
        }
        black_box(sink);
        let el = t.elapsed().as_nanos() as f64;
        last_allocs = allocs_since(mark) / iters.max(1);
        samples.push(el / iters as f64);
    }
    (median(samples), last_allocs)
}

fn do_bench(corpus: &[Pos], reps: usize) {
    println!("board_size_bytes={}", std::mem::size_of::<Board>());
    println!("name\tcategory\top\tns_per_op\tallocs_per_op\tresult_n");
    for p in corpus {
        let board =
            Board::from_sfen_unchecked(&p.sfen).unwrap_or_else(|e| panic!("{}: {}", p.name, e));
        let b = board.clone();
        let (ns, al) = bench_op(reps, move || checking_moves(&b).len() as u64);
        println!(
            "{}\t{}\tchecking_moves\t{:.1}\t{}\t{}",
            p.name,
            p.category,
            ns,
            al,
            black_box(0)
        );
        let b = board.clone();
        let in_chk = in_check(&board, board.turn);
        if in_chk {
            let (ns, al) = bench_op(reps, move || {
                let (r, i) = evasion_moves(&b);
                (r.len() + i.len()) as u64
            });
            println!(
                "{}\t{}\tevasion_moves\t{:.1}\t{}\t0",
                p.name, p.category, ns, al
            );
        }
        let b = board.clone();
        let (ns, al) = bench_op(reps, move || legal_moves(&b).len() as u64);
        println!(
            "{}\t{}\tlegal_moves\t{:.1}\t{}\t0",
            p.name, p.category, ns, al
        );
        let b = board.clone();
        let (ns, al) = bench_op(reps, move || in_check(&b, b.turn) as u64);
        println!("{}\t{}\tin_check\t{:.1}\t{}\t0", p.name, p.category, ns, al);
        // attackers_of against the opponent king square (effect computation proxy)
        if let Some(ksq) = board.king_sq(board.turn.opp()) {
            let b = board.clone();
            let (ns, al) = bench_op(reps, move || attackers_of(&b, ksq, b.turn).len() as u64);
            println!(
                "{}\t{}\tattackers_of_oppking\t{:.1}\t{}\t0",
                p.name, p.category, ns, al
            );
        }
        // make/unmake: Phase T = make_move/unmake_move pair (FOUNDATION_MAKE_UNMAKE)
        let first = legal_moves(&board).into_iter().next();
        if let Some(mv) = first {
            let mut b = board.clone();
            let (ns, al) = bench_op(reps, move || {
                let undo = b.make_move(mv);
                let h = b.hash;
                b.unmake_move(mv, undo);
                h
            });
            println!(
                "{}\t{}\tmake_unmake\t{:.1}\t{}\t0",
                p.name, p.category, ns, al
            );
        }
        let b = board.clone();
        let (ns, al) = bench_op(reps, move || b.compute_hash());
        println!(
            "{}\t{}\tcompute_hash_full\t{:.1}\t{}\t0",
            p.name, p.category, ns, al
        );
        let b = board.clone();
        let (ns, al) = bench_op(reps, move || mate_in_1(&b) as u64);
        println!(
            "{}\t{}\tmate_in_1_scan\t{:.1}\t{}\t0",
            p.name, p.category, ns, al
        );
        let b = board.clone();
        let (ns, al) = bench_op(reps, move || any_evasion(&b) as u64);
        println!(
            "{}\t{}\tany_evasion\t{:.1}\t{}\t0",
            p.name, p.category, ns, al
        );
        let _ = Color::Black;
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("dump");
    let mut corpus_path = "bench/foundation/corpus.tsv".to_string();
    let mut reps = 5usize;
    let mut depth = 5usize;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--corpus" => {
                corpus_path = args[i + 1].clone();
                i += 2;
            }
            "--reps" => {
                reps = args[i + 1].parse().unwrap();
                i += 2;
            }
            "--depth" => {
                depth = args[i + 1].parse().unwrap();
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }
    let corpus = read_corpus(&corpus_path);
    match mode {
        "dump" => do_dump(&corpus),
        "bench" => do_bench(&corpus, reps),
        "perft" => do_perft(&corpus, depth, 3),
        other => panic!("unknown mode {other}"),
    }
}

// ---- Experiment B: tsume perft (identical fixed-depth AND/OR tree) ----
// Attacker nodes expand checking_moves; defender nodes (in check) expand
// evasion_moves (real + interpositions). A defender node with no evasions is
// a mate leaf; an attacker node with no checks is a dead leaf. Counts every
// visited node. The C++ harness implements the identical recursion over
// YaneuraOu Position; node counts must match exactly.
fn perft(board: &mut Board, depth: usize, attacker_turn: bool) -> u64 {
    if depth == 0 {
        return 1;
    }
    if attacker_turn {
        let checks = checking_moves(board);
        if checks.is_empty() {
            return 1;
        }
        let mut total = 0u64;
        for mv in checks {
            let undo = board.make_move(mv);
            total += perft(board, depth - 1, false);
            board.unmake_move(mv, undo);
        }
        total
    } else {
        let (real, inter) = evasion_moves(board);
        if real.is_empty() && inter.is_empty() {
            return 1;
        }
        let mut total = 0u64;
        for mv in real.iter().chain(inter.iter()) {
            let undo = board.make_move(*mv);
            total += perft(board, depth - 1, true);
            board.unmake_move(*mv, undo);
        }
        total
    }
}

fn do_perft(corpus: &[Pos], depth: usize, reps: usize) {
    println!("name\tdepth\tnodes\tns_per_node_median\tnodes_per_sec");
    for p in corpus {
        let board =
            Board::from_sfen_unchecked(&p.sfen).unwrap_or_else(|e| panic!("{}: {}", p.name, e));
        if in_check(&board, board.turn) {
            println!("{}\t{}\tSKIP_ROOT_IN_CHECK\t-\t-", p.name, depth);
            continue;
        }
        let mut bmut = board.clone();
        let nodes = perft(&mut bmut, depth, true);
        let mut samples = Vec::new();
        for _ in 0..reps {
            let t = Instant::now();
            let n = perft(&mut bmut, depth, true);
            assert_eq!(n, nodes);
            samples.push(t.elapsed().as_nanos() as f64);
        }
        let med = median(samples);
        println!(
            "{}\t{}\t{}\t{:.2}\t{:.0}",
            p.name,
            depth,
            nodes,
            med / nodes as f64,
            nodes as f64 / (med / 1e9)
        );
    }
}
