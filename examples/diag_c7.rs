use rust_tsume::soundness::{
    encode, gen_ghi_biased, reference_solve, DfpnConfig, GMode, GraphDfpn,
};

fn main() {
    let g = gen_ghi_biased(0, 0);
    println!("graph: {}", encode(&g));
    println!("reference: {:?}", reference_solve(&g));
    let cfg = DfpnConfig {
        budget: 50_000,
        stopgap: false,
        share: true,
    };
    let mut s = GraphDfpn::with_mode(&g, cfg, GMode::SccIncrCertified);
    let (v, visits) = s.solve_root();
    println!("certified: verdict={v:?} visits={visits}");
    print!("{}", s.arena_dump());
    for i in 0..s.arena_len() {
        println!("certify[{i}]: {}", s.debug_certify(i));
    }
}
