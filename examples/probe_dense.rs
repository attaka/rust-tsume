use rust_tsume::soundness::{
    gen_graph, reference_solve, DfpnConfig, GMode, GenConfig, GraphDfpn,
};
fn main() {
    let dense_cfg = GenConfig {
        nodes: 30,
        alternating: true,
        forward_edge_permille: 250,
        back_edge_permille: 900,
        mate_leaf_permille: 150,
        duplicate_edges: false,
    };
    let mut sum = 0usize;
    for seed in 0..30u64 {
        let g = gen_graph(seed, &dense_cfg);
        let _truth = reference_solve(&g)[0];
        let cfg = DfpnConfig { budget: 50_000, stopgap: false, share: true };
        let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
        s.set_cert_dag(true);
        let (v, visits) = s.solve_root();
        sum += s.arena_len();
        if s.arena_len() > 200 {
            println!("seed {seed}: verdict={v:?} visits={visits} arena={}", s.arena_len());
        }
    }
    println!("arena_sum over 30 seeds = {sum}");
}
