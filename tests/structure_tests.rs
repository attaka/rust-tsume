//! Tests for REQ-008 stage 3: structural abstraction (state
//! transformations, periodic repetition motifs, substructure
//! segmentation) and extended tesuji recognition (`捨駒`, `不成`,
//! `限定打`, `邪魔駒消去`, `打歩詰回避`).

use rust_tsume::analysis::BackingKind;
use rust_tsume::board::{Board, Move};
use rust_tsume::piece::HandKind;
use rust_tsume::structure::analyze_structure;

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

#[test]
fn detects_sacrifice_and_clearance_and_segments_on_z010() {
    let b =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let line = usi_line(
        "3h4g 4f4g 6i5h 4g4f 5g6e S*5g 6h5g 5f5g+ S*4g 5g4g 5h5e 4f5e 5i7g 7h7g R*5f 5e6e \
         8i7g 6e7e G*7f",
    );
    let st = analyze_structure(&b, &line);
    st.validate(line.len()).expect("structure must validate");

    // Total state transformation: king moves from 4f to 7e.
    assert_eq!(st.total_transform.ply_start, 1);
    assert_eq!(st.total_transform.ply_end, 19);
    assert_eq!(st.total_transform.king_start.as_deref(), Some("4f"));
    assert_eq!(st.total_transform.king_end.as_deref(), Some("7e"));
    assert!(st.total_transform.captures > 0);
    assert!(st.total_transform.drops > 0);

    // Ply 1 (`3h4g`) is immediately captured by `4f4g` -> 捨駒.
    assert!(
        st.tesuji
            .iter()
            .any(|t| t.ply == 1 && t.kind == "sacrifice" && t.name == "捨駒"),
        "expected sacrifice at ply 1, got {:?}",
        st.tesuji
    );

    // Forced skeleton and capture-reuse chains and mating net must be present.
    assert!(
        st.segments
            .iter()
            .any(|s| s.kind == "forced_skeleton" && s.backing == BackingKind::FullEnumeration),
        "expected forced_skeleton segment"
    );
    assert!(
        st.segments
            .iter()
            .any(|s| s.kind == "capture_reuse_chain" && s.ply_start == 7 && s.ply_end == 9),
        "expected capture_reuse_chain 7..=9"
    );
    assert!(
        st.segments
            .iter()
            .any(|s| s.kind == "mating_net" && s.ply_end == 19),
        "expected mating_net ending at ply 19"
    );
}

#[test]
fn detects_non_promotion_tesuji() {
    // Silver at 2c moves to 1b unpromoted (`2c1b`) when `2c1b+` is also a legal check.
    let b = Board::from_sfen("8k/9/7S1/7G1/9/9/9/9/4K4 b - 1").unwrap();
    let line = usi_line("2c1b");
    let st = analyze_structure(&b, &line);
    st.validate(line.len()).expect("structure must validate");
    assert!(
        st.tesuji
            .iter()
            .any(|t| t.ply == 1 && t.kind == "non_promotion" && t.name == "不成"),
        "expected non_promotion at ply 1, got {:?}",
        st.tesuji
    );
}

#[test]
fn detects_limited_drop_tesuji() {
    // z123 ply 1: B*9d drops on a diagonal where 8e and 7f are also legal bishop checks.
    let b = Board::from_sfen("9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1").unwrap();
    let line = usi_line("B*9d G*8e G*5h 6g7g 7e7f 8e7f 8c8f+ 7f8f 5h6g");
    let st = analyze_structure(&b, &line);
    st.validate(line.len()).expect("structure must validate");
    assert!(
        st.tesuji
            .iter()
            .any(|t| t.ply == 1 && t.kind == "limited_drop" && t.name == "限定打"),
        "expected limited_drop at ply 1, got {:?}",
        st.tesuji
    );
}

#[test]
fn detects_clearance_tesuji() {
    // Ply 1: 5b6a+ vacates 5b (checking 5a? No, 5b6a+ checks 5a), 5a4a, then G*5b lands on 5b!
    let b = Board::from_sfen("4k4/4S4/4G4/9/9/9/9/9/4K4 b G 1").unwrap();
    let line = usi_line("5b6a+ 5a4a G*5b");
    let st = analyze_structure(&b, &line);
    st.validate(line.len()).expect("structure must validate");
    assert!(
        st.tesuji
            .iter()
            .any(|t| t.ply == 1 && t.kind == "clearance" && t.name == "邪魔駒消去"),
        "expected clearance at ply 1, got {:?}",
        st.tesuji
    );
}

#[test]
fn detects_uchifuzume_avoidance_tesuji() {
    // At root, 4a and 6a are occupied by White lances and 5c Gold covers 4b/5b/6b,
    // so P*5b would be illegal uchifuzume. Playing G*5b instead triggers `打歩詰回避`.
    let b = Board::from_sfen("3lkl3/9/4G4/9/9/9/9/9/4K4 b GP 1").unwrap();
    let line = usi_line("G*5b");
    let st = analyze_structure(&b, &line);
    st.validate(line.len()).expect("structure must validate");
    assert!(
        st.tesuji
            .iter()
            .any(|t| t.ply == 1 && t.kind == "uchifuzume_avoidance" && t.name == "打歩詰回避"),
        "expected uchifuzume_avoidance at ply 1, got {:?}",
        st.tesuji
    );
    // Verify attacker hand delta reflects spending 1 Gold.
    assert_eq!(
        st.total_transform.attacker_hand_delta[HandKind::Gold as usize],
        -1
    );
}

#[test]
fn detects_cyclic_and_translated_repetition_motifs() {
    // 1. Exact 4-ply cycle repeated twice (8 plies) on the Issue #124 position.
    let b_cyc = Board::from_sfen("9/9/9/9/6ppp/6l1k/6lR1/7KP/9 b - 1").unwrap();
    let line_cyc = usi_line("2g1g 1f2f 1g2g 2f1f 2g1g 1f2f 1g2g 2f1f 1h1g");
    let st_cyc = analyze_structure(&b_cyc, &line_cyc);
    st_cyc
        .validate(line_cyc.len())
        .expect("structure must validate");
    assert!(
        st_cyc.repetitions.iter().any(|r| {
            r.ply_start == 1
                && r.ply_end == 8
                && r.period_plies == 4
                && r.repetitions == 2
                && r.king_step_delta == (0, 0)
        }),
        "expected 4-ply exact cycle motif, got {:?}",
        st_cyc.repetitions
    );
    assert!(
        st_cyc.segments.iter().any(|s| s.kind == "repetition_block"),
        "expected repetition_block segment"
    );

    // 2. Translated 2-ply horizontal chase: Rook at 3e chases King across rank d (2d -> 3d -> 4d -> 5d).
    let b_shift = Board::from_sfen("9/9/9/7k1/6R2/9/9/9/4K4 b - 1").unwrap();
    let line_shift = usi_line("3e2e 2d3d 2e3e 3d4d 3e4e 4d5d");
    let st_shift = analyze_structure(&b_shift, &line_shift);
    st_shift
        .validate(line_shift.len())
        .expect("structure must validate");
    assert!(
        st_shift
            .repetitions
            .iter()
            .any(|r| { r.period_plies == 2 && r.repetitions >= 2 && r.king_step_delta == (-1, 0) }),
        "expected translated 2-ply chase motif, got {:?}",
        st_shift.repetitions
    );
}

#[test]
fn adversarial_swarm_regressions() {
    use rust_tsume::structure::try_analyze_structure;

    // 1. Illegal line must return None (no panic).
    let b = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    assert!(try_analyze_structure(&b, &usi_line("9i9a")).is_none());

    // 2. Canonical 銀不成 where promotion does NOT give check must still be detected.
    let b_gin = Board::from_sfen("7S1/9/7k1/9/9/9/9/9/4K4 b - 1").unwrap();
    let st_gin = analyze_structure(&b_gin, &usi_line("2a3b"));
    assert!(
        st_gin
            .tesuji
            .iter()
            .any(|t| t.ply == 1 && t.kind == "non_promotion"),
        "canonical 銀不成 must be detected: {:?}",
        st_gin.tesuji
    );

    // 3. Adjacent sliding drop (1二飛) must NOT false-positive as 限定打.
    let b_adj = Board::from_sfen("8k/9/9/9/9/9/9/9/4K4 b R 1").unwrap();
    let st_adj = analyze_structure(&b_adj, &usi_line("R*1b"));
    assert!(
        !st_adj.tesuji.iter().any(|t| t.kind == "limited_drop"),
        "adjacent drop R*1b must not trigger limited_drop: {:?}",
        st_adj.tesuji
    );

    // 4. Non-mating even-ply line must NOT emit mating_net.
    let b_ev = Board::from_sfen("4k4/9/9/9/9/9/9/9/4K4 b R 1").unwrap();
    let st_ev = analyze_structure(&b_ev, &usi_line("R*5b 5a5b"));
    assert!(
        !st_ev.segments.iter().any(|s| s.kind == "mating_net"),
        "non-mating line must not emit mating_net: {:?}",
        st_ev.segments
    );

    // 5. Switchback (2g1g 1f2f 1g2g) must NOT false-positive as clearance.
    let b_sw = Board::from_sfen("9/9/9/9/6ppp/6l1k/6lR1/7KP/9 b - 1").unwrap();
    let st_sw = analyze_structure(&b_sw, &usi_line("2g1g 1f2f 1g2g"));
    assert!(
        !st_sw.tesuji.iter().any(|t| t.kind == "clearance"),
        "immediate switchback must not trigger clearance: {:?}",
        st_sw.tesuji
    );

    // 6. Movement-path clearance (通り道開け): Silver vacates 3b, Rook slides 5b->1b through 3b.
    let b_clr = Board::from_sfen("8k/4R1S2/9/9/9/9/9/9/4K4 b - 1").unwrap();
    let st_clr = analyze_structure(&b_clr, &usi_line("3b2a 1a2a 5b1b"));
    assert!(
        st_clr
            .tesuji
            .iter()
            .any(|t| t.ply == 1 && t.kind == "clearance"),
        "movement-path clearance must be detected: {:?}",
        st_clr.tesuji
    );
}
