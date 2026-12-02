//! C11-5 causal trace: run the three E19 completeness-
//! loss reproducers under incl_dec with blame tracing on
//! (no bans applied) and print every attributed failure:
//! which ancestor entry failed certification, through
//! which inclusion-linked child, on which repetition
//! leaf target, at which validation round.
//!
//! Usage: c115_trace [enc ...]   (default: the 3 pinned cases)

use rust_tsume::soundness::{
    decode, reference_solve, DfpnConfig, GMode, GVerdict, GraphDfpn,
};

const CASES: [&str; 3] = [
    "O>1,2;O>3,4,5;A>6,7;O>7;O>7,8;A>9;A>9;O>10;O>11;A>12;A>0;O>2;A>8,5",
    "O>1,2,3;A>4;O>4,5,6;O>0;O>0,5,7;A>2,6,8;O>9;A>4,6;A>5;O>8",
    "O>1,2,3;O>4;O>0;A>5,4;O>0,6,3;A>7,3;O>7;A>7,3",
];

fn cfg(budget: u64) -> DfpnConfig {
    DfpnConfig { budget, stopgap: false, share: true }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cases: Vec<&str> = if args.is_empty() {
        CASES.to_vec()
    } else {
        args.iter().map(|s| s.as_str()).collect()
    };
    for enc in cases {
        let g = decode(enc);
        let truth = reference_solve(&g)[0];
        // Baseline (exact match + dag): must decide.
        let mut base = GraphDfpn::with_mode(&g, cfg(50_000), GMode::SccIncrCertified);
        base.set_cert_dag(true);
        let (vb, nb) = base.solve_root();
        // incl_dec + blame trace (observation only).
        let mut s = GraphDfpn::with_mode(&g, cfg(50_000), GMode::SccIncrCertified);
        s.set_cert_dag(true);
        s.set_cert_incl_reuse(true);
        s.set_cert_incl_decided_only(true);
        s.set_cert_blame_trace(true);
        let (v, n) = s.solve_root();
        println!("case: {enc}");
        println!(
            "  truth={truth:?} baseline={vb:?}({nb} visits) incl_dec+trace={v:?}({n} visits) arena={}",
            s.arena_len()
        );
        assert_eq!(vb, GVerdict::NoMate);
        assert_eq!(v, GVerdict::Unknown, "trace must not change behaviour");
        let mut seen: Vec<(usize, usize, usize)> = Vec::new();
        for ev in &s.blame_events {
            let ag = s.entry_gid(ev.ancestor);
            let cg = s.entry_gid(ev.child);
            let key = (ag, cg, ev.leaf_gid);
            let dup = seen.contains(&key);
            if !dup {
                seen.push(key);
            }
            println!(
                "  blame round={} ancestor=arena[{}] gid={} sig={:?} -> child=arena[{}] gid={} sig={:?} leaf_target={}{}",
                ev.round,
                ev.ancestor,
                ag,
                s.entry_sig(ev.ancestor),
                ev.child,
                cg,
                s.entry_sig(ev.child),
                ev.leaf_gid,
                if dup { " (repeat)" } else { "" }
            );
        }
        println!(
            "  blame_events total={} distinct={} incl_hits={} validations={}",
            s.blame_events.len(),
            seen.len(),
            s.incl_hits,
            s.validations
        );
        let mut useen: Vec<(usize, Option<usize>)> = Vec::new();
        for (round, anc, leaf, apath) in &s.unblamed_failures {
            let key = (s.entry_gid(*anc), *leaf);
            if !useen.contains(&key) {
                useen.push(key);
                let pathdesc: Vec<String> = apath
                    .iter()
                    .map(|&i| {
                        format!(
                            "arena[{}] gid={} sig={:?} term={}",
                            i,
                            s.entry_gid(i),
                            s.entry_sig(i),
                            s.entry_terminal(i)
                        )
                    })
                    .collect();
                println!(
                    "  UNBLAMED round={} ancestor=arena[{}] gid={} sig={:?} leaf={:?} path=[{}]",
                    round,
                    anc,
                    s.entry_gid(*anc),
                    s.entry_sig(*anc),
                    leaf,
                    pathdesc.join(" -> ")
                );
            }
        }
        println!("  unblamed total={}", s.unblamed_failures.len());
        for (p, c) in s.incl_links_snapshot() {
            println!(
                "  incl_link: arena[{}] gid={} -> arena[{}] gid={} sig={:?}",
                p,
                s.entry_gid(p),
                c,
                s.entry_gid(c),
                s.entry_sig(c)
            );
        }
    }
}
