//! REQ-008 Phase 1 & Phase 3 regression and soundness-audit tests,
//! anchored on z086 (若島正作・平成5年9月号『詰将棋パラダイス』・15手詰).

use rust_tsume::board::{usi_to_sq, Board, Move};
use rust_tsume::causal::{
    compare_alternative, verify_piece_relocation_counterfactual, CausalFactorKind, ClaimStatus,
};
use rust_tsume::piece::Color;
use rust_tsume::sakui::{verify_sakui_budgeted, AltBudgetPlan, DiscrepancyKind};
use rust_tsume::solver::{SolveResult, Solver};
use rust_tsume::structure::{analyze_structure, SwitchbackRole};

const Z086_SFEN: &str = "8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1";
const Z086_SAKUI: &str =
    "3f2f N*3g 3h3g 3d2d N*1f 2d1d 3g3d 3b3d 1f2d 1d2d N*3f 3d3f 2f3f 2d3d L*3e";

fn usi_line(s: &str) -> Vec<Move> {
    s.split_whitespace()
        .map(|t| Move::from_usi(t).unwrap())
        .collect()
}

fn z086() -> (Board, Vec<Move>) {
    (Board::from_sfen(Z086_SFEN).unwrap(), usi_line(Z086_SAKUI))
}

#[test]
fn phase1a_persistent_solver_config_change_clears_cache_and_preserves_soundness() {
    let (b, line) = z086();
    // Replay to ply 11 (5 plies left: fast and deterministic)
    let mut pos = b.clone();
    for &mv in &line[..10] {
        pos = pos.apply(mv);
    }
    let mut s = Solver::new(500_000);
    let r1 = s.solve_persistent(&pos, 5, 500_000);
    assert!(matches!(r1, SolveResult::Mate { plies: 5, .. }));
    let stats1 = s.cache_stats();
    assert_eq!(stats1.persistent_calls, 1);

    // Second call on same position reuses cache cleanly.
    let r2 = s.solve_persistent(&pos, 5, 500_000);
    assert!(matches!(r2, SolveResult::Mate { plies: 5, .. }));
    let stats2 = s.cache_stats();
    assert_eq!(stats2.persistent_calls, 2);
    assert!(stats2.mate_hits > 0 || stats2.fail_hits > 0);

    // Changing exclude_mudaai invalidates caches automatically.
    s.set_exclude_mudaai(false);
    let stats3 = s.cache_stats();
    assert!(stats3.cache_clears >= 1);
}

#[test]
fn phase1a_persistent_solver_is_order_independent_on_z086_tail() {
    let (b, line) = z086();
    // Replay to ply 13 (defender ply 14 has 18 interposition alternatives)
    let mut pos = b.clone();
    for &mv in &line[..13] {
        pos = pos.apply(mv);
    }
    let alts = rust_tsume::movegen::legal_moves(&pos);
    assert_eq!(alts.len(), 19); // 2d3d + 18 interpositions

    let mut forward_verdicts = Vec::new();
    let mut s_fwd = Solver::new(0);
    for &mv in &alts {
        let child = pos.apply(mv);
        let v = matches!(
            s_fwd.solve_persistent(&child, 3, 200_000),
            SolveResult::Mate { .. }
        );
        forward_verdicts.push((mv, v));
    }

    let mut rev_verdicts = Vec::new();
    let mut s_rev = Solver::new(0);
    for &mv in alts.iter().rev() {
        let child = pos.apply(mv);
        let v = matches!(
            s_rev.solve_persistent(&child, 3, 200_000),
            SolveResult::Mate { .. }
        );
        rev_verdicts.push((mv, v));
    }
    rev_verdicts.reverse();

    assert_eq!(
        forward_verdicts, rev_verdicts,
        "persistent solver verdicts must be independent of candidate evaluation order"
    );
}

#[test]
fn phase1b_1c_z086_ply14_separates_req002_futile_interpositions_and_classifies_discrepancies() {
    let (b, line) = z086();
    // Measure ply 14 defence branches directly via REQ-002 contract.
    let mut atk_pos = b.clone();
    for &mv in &line[..12] {
        atk_pos = atk_pos.apply(mv);
    }
    let (detail, equal_pvs) =
        rust_tsume::analysis_gen::measure_defence_branches(&atk_pos, &line[12..], 200_000, 6);
    assert_eq!(detail.chosen_total, 2);
    assert_eq!(detail.branches.len(), 18);
    assert_eq!(
        detail.futile_interpositions, 18,
        "all 18 interpositions on file 2 at ply 14 are REQ-002 futile interpositions"
    );
    assert_eq!(
        detail.equal_length,
        Some(0),
        "futile interpositions must be excluded from equal_length_variations"
    );
    assert!(equal_pvs.is_empty());

    // Verify fast-vs-decider discrepancy classification on ply 14 via verify_sakui_budgeted
    // with minimal budget on earlier plies so the test completes quickly.
    let mut plan = AltBudgetPlan::uniform(0);
    plan.per_ply.push((
        14,
        rust_tsume::sakui::PlyBudget {
            fast_nodes: 2_000,
            decider_multiplier: 64,
        },
    ));
    let report = verify_sakui_budgeted(&b, &line, &plan);
    assert!(report.line_valid);
    let ply14 = &report.plies[13];
    assert_eq!(ply14.ply, 14);
    assert_eq!(ply14.alternatives, 18);
    assert_eq!(ply14.mating_alternatives, 18);
    assert_eq!(ply14.unknown_alternatives, 0);
    assert_eq!(ply14.discrepancies.len(), 18);
    assert!(
        ply14
            .discrepancies
            .iter()
            .all(|d| d.kind == DiscrepancyKind::FutileInterpositionFold),
        "all 18 ply-14 discrepancies must be classified as FutileInterpositionFold"
    );
}

#[test]
fn phase1d_z086_detects_dual_king_switchback() {
    let (b, line) = z086();
    let st = analyze_structure(&b, &line);
    st.validate(line.len())
        .expect("z086 structure must validate");
    assert!(
        st.dual_king_switchback,
        "z086 must detect composite dual_king_switchback"
    );

    let atk_sb = st
        .switchbacks
        .iter()
        .find(|s| s.role == SwitchbackRole::AttackerKing)
        .expect("z086 must detect attacker king switchback");
    assert_eq!(atk_sb.origin, "3f");
    assert_eq!(atk_sb.ply_start, 1);
    assert_eq!(atk_sb.ply_end, 13);
    assert_eq!(atk_sb.steps, 2);
    assert_eq!(atk_sb.visited, vec!["3f", "2f", "3f"]);

    let def_sb = st
        .switchbacks
        .iter()
        .find(|s| s.role == SwitchbackRole::DefenderKing)
        .expect("z086 must detect defender king switchback");
    assert_eq!(def_sb.origin, "3d");
    assert_eq!(def_sb.ply_start, 4);
    assert_eq!(def_sb.ply_end, 14);
    assert_eq!(def_sb.steps, 4);
    assert_eq!(def_sb.max_chebyshev_dist, 2);
    assert_eq!(def_sb.visited, vec!["3d", "2d", "1d", "2d", "3d"]);

    // Non-switchback control (z076)
    let z076_b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let z076_line = usi_line("7e7b+ 9d9g 7f7c");
    let z076_st = analyze_structure(&z076_b, &z076_line);
    assert!(!z076_st.dual_king_switchback);
    assert!(z076_st.switchbacks.is_empty());
}

#[test]
fn phase3_causal_z086_ply2_comparisons_and_epistemic_discipline() {
    let (b, line) = z086();

    // 1. N*3g (15p) vs N*3f (13p): 3f Rook vs 3g Rook lateral reach (2f!)
    let alt_3f = Move::from_usi("N*3f").unwrap();
    let pv_3f = usi_line("3h3f 3d2d 2f1f N*2f 3f2f 2d3d 2f2c+ 3d3e 2c2f 3e3d 2f2d");
    // Epistemic discipline: with cf_node_limit = 0, ZERO claims may be Verified!
    let cmp_3f_zero = compare_alternative(&b, &line, 2, alt_3f, Some(&pv_3f), 0).unwrap();
    assert_eq!(cmp_3f_zero.count_by_status(ClaimStatus::Verified), 0);
    assert!(cmp_3f_zero.count_by_status(ClaimStatus::ObservedFact) >= 2);
    assert!(cmp_3f_zero.count_by_status(ClaimStatus::CausalHypothesis) >= 1);
    assert_eq!(cmp_3f_zero.ray_diffs.len(), 1);
    assert_eq!(cmp_3f_zero.ray_diffs[0].sakui_sq, usi_to_sq("3g").unwrap());
    assert_eq!(cmp_3f_zero.ray_diffs[0].alt_sq, usi_to_sq("3f").unwrap());
    // 3f Rook gains lateral reach on rank f (including 2f, blocked by 2f King in alt_board)
    // Wait: 2f has Black King, so 2f is in `alt_blockers`!
    assert!(
        cmp_3f_zero.ray_diffs[0]
            .alt_blockers
            .iter()
            .any(|(sq, _)| *sq == usi_to_sq("2f").unwrap()),
        "3f Rook horizontal ray reaches 2f (adjacent to attacker king)"
    );

    // 2. N*3g (15p) vs P*3g (11p): same square 3g, Knight vs Pawn (hand diff!)
    let alt_p3g = Move::from_usi("P*3g").unwrap();
    let pv_p3g = usi_line("3h3g 3d2d 3g3d 3b3d N*3f 3d3f 2f3f 2d3d L*3e");
    let cmp_p3g = compare_alternative(&b, &line, 2, alt_p3g, Some(&pv_p3g), 0).unwrap();
    assert_eq!(cmp_p3g.count_by_status(ClaimStatus::Verified), 0);
    assert!(cmp_p3g
        .findings
        .iter()
        .any(|f| f.factor == CausalFactorKind::InterpositionSquareAndKind));
    assert!(cmp_p3g
        .findings
        .iter()
        .any(|f| f.factor == CausalFactorKind::HandAcquisitionAndReuse));
    assert!(
        cmp_p3g.ray_diffs.is_empty(),
        "board is identical after 3h3g"
    );

    // 3. N*3g (15p) vs 3d2d (13p): interposition vs king move, 3g Rook vs 3h Rook
    let alt_2d = Move::from_usi("3d2d").unwrap();
    let pv_2d = usi_line("2f1f 2d1d 3h3d 3b3d 1f2f 1d2d N*3f 3d3f 2f3f 2d3d L*3e");
    let cmp_2d = compare_alternative(&b, &line, 2, alt_2d, Some(&pv_2d), 0).unwrap();
    assert_eq!(cmp_2d.count_by_status(ClaimStatus::Verified), 0);
    assert_eq!(cmp_2d.ray_diffs.len(), 1);
    assert_eq!(cmp_2d.ray_diffs[0].sakui_sq, usi_to_sq("3g").unwrap());
    assert_eq!(cmp_2d.ray_diffs[0].alt_sq, usi_to_sq("3h").unwrap());
    assert!(cmp_2d
        .findings
        .iter()
        .any(|f| f.factor == CausalFactorKind::KingMovement));
    assert!(cmp_2d
        .findings
        .iter()
        .any(|f| f.factor == CausalFactorKind::AttackLinePivot));
}

#[test]
fn phase3_counterfactual_verifies_3g_vs_3h_rook_blocking_after_5_16king() {
    // After 1.26K 2.N*3g 3.3h3g 4.3d2d 5.16K 6.N*2f 7.2h2f 8.2d1d 9.1f2g:
    // White plays 10.N*1e 11.1h1e 12.1d1e and escapes because 3g Rook is blocked
    // by 2g King from swinging to 1h!
    // Counterfactual: relocate ONLY the Rook from 3g -> 3h on the board after 9.1f2g
    // (after 10.N*1e 11.1h1e 12.1d1e, 13.3h1h mates!).
    let (b, _) = z086();
    let prefix = usi_line("3f2f N*3g 3h3g 3d2d 2f1f N*2f 2h2f 2d1d 1f2g N*1e 1h1e 1d1e");
    let mut pos = b.clone();
    for &mv in &prefix {
        pos = pos.apply(mv);
    }
    let finding = verify_piece_relocation_counterfactual(
        &pos,
        Color::Black,
        usi_to_sq("3g").unwrap(),
        usi_to_sq("3h").unwrap(),
        1,
        200_000,
    );
    assert_eq!(
        finding.status,
        ClaimStatus::Verified,
        "relocating Rook 3g -> 3h must be causally Verified to flip 1-ply mate: {finding:?}"
    );
    assert_eq!(
        finding.scope,
        rust_tsume::causal::VerificationScope::LocalCounterfactualFlip,
        "single-position relocation must be tagged LocalCounterfactualFlip, not GlobalNecessity"
    );
}

#[test]
fn phase2_cascade_soundness_audit_and_double_king_exact_invariant() {
    use rust_tsume::control::Control;
    use rust_tsume::sakui::DeciderMode;
    use rust_tsume::shortest::{BoundedStrictProver, StrictBoundedVerdict};

    let (b, line) = z086();

    // 1. Double-king exact-hand invariant in Stage 1 BoundedStrictProver:
    // z086 has Black King -> use_dominance MUST be false.
    let mut prover = BoundedStrictProver::new(1 << 10);
    let mut ctl = Control::new(None, None, Some(10_000));
    let _ = prover.prove_within(&b, Color::Black, 3, &mut ctl);
    assert!(
        !prover.use_dominance(),
        "double-king position (z086) must disable hand dominance (exact constraint)"
    );
    // Single-king position (z076) enables hand dominance safely.
    let z076_b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let mut ctl2 = Control::new(None, None, Some(10_000));
    let (v76, _) = prover.prove_within(&z076_b, Color::Black, 9, &mut ctl2);
    assert!(prover.use_dominance());
    assert!(matches!(v76, StrictBoundedVerdict::Proven { .. }));

    // 2. Stage 1 bounded strict disproof MUST NEVER be converted to nominal No:
    // On z086 ply 14, all 18 interpositions are futile (strict 4p, nominal 2p).
    // Every DeciderMode must prove all 18 alternatives mate within nominal 2p!
    for mode in [
        DeciderMode::SolverOnly,
        DeciderMode::KhPlusSolver,
        DeciderMode::ShPlusSolver,
        DeciderMode::CooperativePlusSolver,
        DeciderMode::ThreeStageCascade,
    ] {
        let mut plan = AltBudgetPlan::uniform(0);
        plan.cascade.mode = mode;
        plan.per_ply.push((
            14,
            rust_tsume::sakui::PlyBudget {
                fast_nodes: 2_000,
                decider_multiplier: 64,
            },
        ));
        let report = verify_sakui_budgeted(&b, &line, &plan);
        let ply14 = &report.plies[13];
        assert_eq!(
            ply14.mating_alternatives, 18,
            "mode {mode:?} must prove all 18 futile interpositions mate nominally"
        );
        assert_eq!(ply14.unknown_alternatives, 0);
    }
}

#[test]
fn phase3_z086_switchback_necessity_and_japanese_explanation() {
    use rust_tsume::causal::{
        analyze_switchback_necessity, render_japanese_explanation, VerificationScope,
    };

    let (b, line) = z086();
    let st = analyze_structure(&b, &line);
    assert!(st.dual_king_switchback);

    let mut sb_findings = Vec::new();
    for sb in &st.switchbacks {
        sb_findings.extend(analyze_switchback_necessity(&b, &line, sb, 200_000));
    }
    let verified_global: Vec<_> = sb_findings
        .iter()
        .filter(|f| {
            f.status == ClaimStatus::Verified && f.scope == VerificationScope::GlobalNecessity
        })
        .collect();
    assert_eq!(
        verified_global.len(),
        2,
        "both attacker-king (ply 13) and defender-king (ply 14) switchback returns must be Verified GlobalNecessity: {sb_findings:?}"
    );

    let alt_3f = Move::from_usi("N*3f").unwrap();
    let pv_3f = usi_line("3h3f 3d2d 2f1f N*2f 3f2f 2d3d 2f2c+ 3d3e 2c2f 3e3d 2f2d");
    let cmp_3f = compare_alternative(&b, &line, 2, alt_3f, Some(&pv_3f), 0).unwrap();

    let report_ja = render_japanese_explanation("z086", &line, Some(&st), &[cmp_3f], &sb_findings);
    assert!(
        report_ja.contains("作意手数"),
        "Japanese report must use unified term 作意手数"
    );
    assert!(
        !report_ja.contains("公称手数"),
        "Japanese report must not use deprecated term 公称手数"
    );
    assert!(report_ja.contains("双玉スイッチバック"));
    assert!(report_ja.contains("検証済みの因果関係（Verified）"));
    assert!(report_ja.contains("観測事実（ObservedFact）"));
}

#[test]
fn phase3_generality_across_z010_z123_and_z076() {
    use rust_tsume::causal::render_japanese_explanation;

    // 1. z010 (19p: sacrifice, clearance, meaningful interposition, single-king)
    let z010_b =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let z010_line = usi_line(
        "3h4g 4f4g 6i5h 4g4f 5g6e S*5g 6h5g 5f5g+ S*4g 5g4g 5h5e 4f5e 5i7g 7h7g R*5f 5e6e 8i7g 6e7e G*7f",
    );
    let z010_st = analyze_structure(&z010_b, &z010_line);
    assert!(
        !z010_st.dual_king_switchback,
        "z010 is single-king, must not claim dual_king_switchback"
    );
    assert!(
        z010_st
            .switchbacks
            .iter()
            .any(|s| s.role == SwitchbackRole::DefenderKing && s.origin == "4f"),
        "z010 must detect defender king switchback 4f->4g->4f"
    );
    let mut z010_p5 = z010_b.clone();
    for &mv in &z010_line[..5] {
        z010_p5 = z010_p5.apply(mv);
    }
    let z010_alt6 = rust_tsume::movegen::legal_moves(&z010_p5)
        .into_iter()
        .find(|&m| m != z010_line[5])
        .unwrap();
    let z010_cmp = compare_alternative(&z010_b, &z010_line, 6, z010_alt6, None, 0).unwrap();
    assert_eq!(z010_cmp.count_by_status(ClaimStatus::Verified), 0);
    assert!(z010_cmp.count_by_status(ClaimStatus::ObservedFact) >= 1);
    let z010_ja = render_japanese_explanation("z010", &z010_line, Some(&z010_st), &[z010_cmp], &[]);
    assert!(z010_ja.contains("作意手数 19手"));

    // 2. z123 (9p: meaningful Gold interposition G*8e at ply 2)
    let z123_b =
        Board::from_sfen("9/9/1R7/4+r4/2+B2+p3/9/3knN3/5p3/1LP+p2N2 b BG3g4sn3l14p 1").unwrap();
    let z123_line = usi_line("B*9d G*8e G*5h 6g7g 7e7f 8e7f 8c8f+ 7f8f 5h6g");
    let z123_st = analyze_structure(&z123_b, &z123_line);
    assert!(!z123_st.dual_king_switchback);
    let z123_alt2 = Move::from_usi("S*8e").unwrap();
    let z123_cmp = compare_alternative(&z123_b, &z123_line, 2, z123_alt2, None, 0).unwrap();
    assert!(z123_cmp
        .findings
        .iter()
        .any(|f| f.factor == CausalFactorKind::InterpositionSquareAndKind));
    assert_eq!(z123_cmp.count_by_status(ClaimStatus::Verified), 0);

    // 3. z076 (3p: short control work)
    let z076_b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let z076_line = usi_line("7e7b+ 9d9g 7f7c");
    let z076_st = analyze_structure(&z076_b, &z076_line);
    assert!(!z076_st.dual_king_switchback);
    let z076_p1 = z076_b.apply(z076_line[0]);
    let z076_alt2 = rust_tsume::movegen::legal_moves(&z076_p1)
        .into_iter()
        .find(|&m| m != z076_line[1])
        .unwrap();
    let z076_cmp = compare_alternative(&z076_b, &z076_line, 2, z076_alt2, None, 0).unwrap();
    assert!(z076_cmp.count_by_status(ClaimStatus::ObservedFact) >= 1);
}
