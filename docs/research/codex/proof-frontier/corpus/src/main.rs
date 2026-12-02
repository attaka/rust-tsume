use rust_tsume::{
    board::Board,
    kif::sakui_line_from_kif,
    movegen::{checking_moves, in_check, is_mated, legal_moves},
    solver::{verify_pv, verify_pv_excl},
};
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&args[1]).unwrap();
    let line = sakui_line_from_kif(&text).unwrap();
    let mut b = Board::from_sfen(&args[2]).unwrap();
    let start = b.clone();
    let attacker = b.turn;
    let total = line.len();
    let extra_remaining: usize = args.get(3).and_then(|x| x.parse().ok()).unwrap_or(0);
    let annotate_ply: usize = args.get(4).and_then(|x| x.parse().ok()).unwrap_or(0);
    for (i, m) in line.iter().enumerate() {
        let rem = total - i;
        if [1, 9, 25, 65, 129, 257, total, extra_remaining].contains(&rem) || i + 1 == annotate_ply
        {
            let checks = checking_moves(&b);
            let rank = checks
                .iter()
                .position(|x| x == m)
                .map(|x| x + 1)
                .unwrap_or(0);
            let next = b.apply(*m);
            eprintln!("metadata remaining={} generated_order_rank={} checking_moves={} defenses={} source_move={}",rem,rank,checks.len(),legal_moves(&next).len(),m.to_usi());
            println!("{},{}", rem, b.to_sfen());
        }
        assert!(
            legal_moves(&b).contains(m),
            "illegal ply {} {} {}",
            i + 1,
            m.to_usi(),
            b.to_sfen()
        );
        b = b.apply(*m);
        if i % 2 == 0 {
            assert!(in_check(&b, attacker.opp()), "no check ply {}", i + 1);
        }
    }
    assert_eq!(b.turn, attacker.opp());
    eprintln!(
        "validated {} plies; strict_mate={} modulo={} terminal_defenses={}",
        total,
        is_mated(&b),
        verify_pv_excl(&start, &line),
        legal_moves(&b).len()
    );
    assert_eq!(verify_pv(&start, &line), is_mated(&b));
}
