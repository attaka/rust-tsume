//! Issue #223 Stage 0/1 regression & conformance tests:
//! - T06 (#217): defender `(n, r)` tie-break prefers no surplus (`r = 1`) over surplus (`r = 0`).
//! - T09 (#218): attacker `(n, r)` tie-break prefers surplus (`r = 0`) over no surplus (`r = 1`).
//! - T18 (#219): Stage 0 reproduction pin (resolved in Stage 2).
//! - #223 item 5: twin-king `is_uchifuzume` conformance vs normal single-king position.
//! - `StrictHandEnvelope::for_mated_with_surplus`: attacker hand empty vs non-empty does not alias `r`.

use rust_tsume::board::{Board, Move};
use rust_tsume::check::{check_composition, Completeness, Defect, MateStatus};
use rust_tsume::control::Control;
use rust_tsume::derive::{derive_sakui, SakuiOutcome};
use rust_tsume::movegen::{checking_moves, evasion_moves, in_check, is_uchifuzume, legal_moves};
use rust_tsume::piece::Color;
use rust_tsume::proof::{
    verify_proof_covering, verify_proof_dag_covering, verify_proof_dag_strict, MateValue, Proof,
    ProofDag,
};

fn mv(usi: &str) -> Move {
    Move::from_usi(usi).expect("valid USI move")
}

#[test]
fn mate_value_lexicographic_order_matches_issue222_sec2() {
    let v1_surplus = MateValue {
        plies: 1,
        no_surplus: false,
    };
    let v1_clean = MateValue {
        plies: 1,
        no_surplus: true,
    };
    let v3_surplus = MateValue {
        plies: 3,
        no_surplus: false,
    };
    let v3_clean = MateValue {
        plies: 3,
        no_surplus: true,
    };
    assert!(v1_surplus < v1_clean);
    assert!(v1_clean < v3_surplus);
    assert!(v3_surplus < v3_clean);
    assert!(v1_surplus.has_surplus());
    assert!(!v1_clean.has_surplus());
}

#[test]
fn stage1_t06_issue217_defender_prefers_no_surplus_on_equal_plies() {
    // Issue #217 (T06): after 4b3c+, defender has two 3-ply replies:
    // - 2a2b -> 3c2b / 2d2b+ (attacker captures pawn -> surplus, r=0)
    // - 1a1b -> 2d1d / 2d2c+ (attacker hand empty -> no surplus, r=1)
    // Per #222 §2, defender maximizes (n, r) and selects 1a1b with r=1 (no SurplusHand).
    let board = Board::from_sfen("7pk/5B3/9/7R1/9/9/9/9/9 b - 1").unwrap();

    // 1. Direct Proof / ProofDag covering and strict aggregation.
    let tree = Proof::Attack {
        mv: mv("4b3c+"),
        child: Box::new(Proof::Defend {
            replies: vec![
                (
                    mv("2a2b"),
                    Proof::Attack {
                        mv: mv("3c2b"),
                        child: Box::new(Proof::Mated),
                    },
                ),
                (
                    mv("1a1b"),
                    Proof::Attack {
                        mv: mv("2d1d"),
                        child: Box::new(Proof::Mated),
                    },
                ),
            ],
        }),
    };
    let dag = ProofDag::from_proof(&tree);
    let expected_val = MateValue {
        plies: 3,
        no_surplus: true,
    };

    let vp_tree = verify_proof_covering(&board, &tree, Color::Black, &mut Control::unlimited())
        .unwrap()
        .expect("tree covering");
    assert_eq!(vp_tree.value, expected_val);
    assert_eq!(vp_tree.upper_bound, 3);
    assert_eq!(vp_tree.pv[1], mv("1a1b"));

    let vp_cov = verify_proof_dag_covering(&board, &dag, Color::Black, &mut Control::unlimited())
        .unwrap()
        .expect("dag covering");
    assert_eq!(vp_cov.value, expected_val);
    assert_eq!(vp_cov.upper_bound, 3);
    assert_eq!(vp_cov.pv[1], mv("1a1b"));

    let vp_strict = verify_proof_dag_strict(&board, &dag, Color::Black, &mut Control::unlimited())
        .unwrap()
        .expect("dag strict");
    assert_eq!(vp_strict.value, expected_val);
    assert_eq!(vp_strict.upper_bound, 3);
    assert_eq!(vp_strict.pv[1], mv("1a1b"));

    // 2. End-to-end derive_sakui and check_composition.
    match derive_sakui(&board, 20_000, 2_000_000) {
        SakuiOutcome::Derived(d) => {
            assert!(d.value_refined);
            assert_eq!(d.value, expected_val);
            assert_eq!(d.line[0], mv("4b3c+"));
            assert_eq!(d.line[1], mv("1a1b"));
            assert!(!d.flags.surplus);
            assert!(!d.flags.surplus_undetermined);
        }
        other => panic!("expected Derived, got {other:?}"),
    }

    let r = check_composition(&board, 20_000, 2_000_000);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    let sol = r.solution.expect("proven mate solution");
    assert_eq!(sol.line[0], mv("4b3c+"));
    assert_eq!(sol.line[1], mv("1a1b"));
    assert_eq!(sol.proven_bound_strict, 3);
    assert!(!r.defects.contains(&Defect::SurplusHand));
    assert!(!r.unverified.surplus_undetermined);
}

#[test]
fn stage1_t09_issue218_attacker_prefers_surplus_on_equal_plies() {
    // Issue #218 (T09): two 1-ply mates:
    // - 2c1c+ (attacker hand empty -> r=1)
    // - 2c2a+ (attacker captures pawn -> surplus, r=0)
    // Per #222 §2, attacker minimizes (n, r) and selects 2c2a+ while keeping
    // strict exact bound 1 and SideSolution detection.
    let board = Board::from_sfen("6Gpk/9/7R1/9/9/9/9/9/9 b - 1").unwrap();

    match derive_sakui(&board, 20_000, 2_000_000) {
        SakuiOutcome::Derived(d) => {
            assert!(d.value_refined);
            assert_eq!(
                d.value,
                MateValue {
                    plies: 1,
                    no_surplus: false,
                }
            );
            assert_eq!(d.line, vec![mv("2c2a+")]);
            assert!(d.flags.surplus);
            assert!(!d.flags.surplus_undetermined);
            assert!(d.flags.tsumekawari);
        }
        other => panic!("expected Derived, got {other:?}"),
    }

    let r = check_composition(&board, 20_000, 2_000_000);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    let sol = r.solution.expect("proven mate solution");
    assert_eq!(sol.line, vec![mv("2c2a+")]);
    assert_eq!(sol.proven_bound_strict, 1);
    assert!(r.defects.contains(&Defect::SideSolution));
    assert!(r.defects.contains(&Defect::SurplusHand));
    assert!(!r.unverified.surplus_undetermined);
}

#[test]
fn stage1_unrefined_fallback_leaves_surplus_undetermined_without_false_classification() {
    // PR #226 P1 regression (#222 §5 proof boundary):
    // When bounded `(n, r)` refinement cannot complete (alt_budget == 0 or
    // exhausted after 1 step), the covering-proof fallback still proves mate
    // and the strict upper bound, but must NOT certify surplus or
    // surplus-freeness on positions where equal-length lines split on r.
    let t09 = Board::from_sfen("6Gpk/9/7R1/9/9/9/9/9/9 b - 1").unwrap();
    let t06 = Board::from_sfen("7pk/5B3/9/7R1/9/9/9/9/9 b - 1").unwrap();

    for (name, board, expected_bound) in [("T09", &t09, 1usize), ("T06", &t06, 3usize)] {
        for tiny_budget in [0u64, 1u64] {
            match derive_sakui(board, 20_000, tiny_budget) {
                SakuiOutcome::Derived(d) => {
                    assert!(
                        !d.value_refined,
                        "{name} (budget={tiny_budget}): refinement must not claim exactness"
                    );
                    assert_eq!(d.bound, expected_bound);
                    assert!(
                        !d.flags.surplus,
                        "{name} (budget={tiny_budget}): fallback must not assert SurplusHand"
                    );
                    assert!(
                        d.flags.surplus_undetermined,
                        "{name} (budget={tiny_budget}): fallback must mark surplus_undetermined"
                    );
                }
                other => panic!("{name} (budget={tiny_budget}): expected Derived, got {other:?}"),
            }

            let r = check_composition(board, 20_000, tiny_budget);
            assert_eq!(r.mate_status, MateStatus::ProvenMate);
            let sol = r.solution.expect("fallback must preserve proven mate");
            assert_eq!(sol.proven_bound_strict, expected_bound);
            assert!(
                !r.defects.contains(&Defect::SurplusHand),
                "{name} (budget={tiny_budget}): unrefined fallback must not emit Defect::SurplusHand"
            );
            assert!(
                r.unverified.surplus_undetermined,
                "{name} (budget={tiny_budget}): unrefined fallback must surface unverified.surplus_undetermined"
            );
        }
    }
}

#[test]
fn stage2_t18_issue219_final_promote_unpromote_pair_is_same_solution() {
    // Issue #219 (T18): under #222 §3 default convention R_0, the final-move
    // promote/unpromote pair `4c1c` / `4c1c+` is equivalent (`~_x`), so it
    // must not trigger `Defect::SideSolution` or `Completeness::Incomplete`.
    let board = Board::from_sfen("6Bpk/9/5R3/9/9/9/9/9/9 b - 1").unwrap();
    let r = check_composition(&board, 20_000, 2_000_000);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    let sol = r.solution.expect("proven mate solution");
    let usi_line: Vec<String> = sol.line.iter().map(|m| m.to_usi()).collect();
    assert!(
        usi_line == vec!["4c1c"] || usi_line == vec!["4c1c+"],
        "expected 4c1c or 4c1c+, got {usi_line:?}"
    );
    assert_eq!(sol.proven_bound_strict, 1);
    assert_eq!(r.completeness, Completeness::CompleteWithNotes);
    assert!(!r.defects.contains(&Defect::SideSolution));
    assert!(r.defects.is_empty());
}

#[test]
fn stage1_dag_envelope_does_not_alias_empty_and_surplus_attacker_hands() {
    // Same ProofDag (1-ply mate G*5b) verified on two boards that differ only in
    // whether Black has 1 gold (r=1, no surplus) vs 2 golds (r=0, surplus).
    let clean = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
    let surplus = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b 2G 1").unwrap();
    let mut dag = ProofDag::new();
    let root = dag.add_attack(mv("G*5b"), ProofDag::MATED_ID);
    dag.set_root(root);

    let vp_clean = verify_proof_dag_covering(&clean, &dag, Color::Black, &mut Control::unlimited())
        .unwrap()
        .expect("clean covering");
    let vp_surplus =
        verify_proof_dag_covering(&surplus, &dag, Color::Black, &mut Control::unlimited())
            .unwrap()
            .expect("surplus covering");
    assert_eq!(
        vp_clean.value,
        MateValue {
            plies: 1,
            no_surplus: true,
        }
    );
    assert_eq!(
        vp_surplus.value,
        MateValue {
            plies: 1,
            no_surplus: false,
        }
    );

    let vp_clean_s = verify_proof_dag_strict(&clean, &dag, Color::Black, &mut Control::unlimited())
        .unwrap()
        .expect("clean strict");
    let vp_surplus_s =
        verify_proof_dag_strict(&surplus, &dag, Color::Black, &mut Control::unlimited())
            .unwrap()
            .expect("surplus strict");
    assert_eq!(vp_clean_s.value, vp_clean.value);
    assert_eq!(vp_surplus_s.value, vp_surplus.value);
}

#[test]
fn stage0_uchifuzume_normal_vs_sougyoku_behavior() {
    // 1. Normal single-king: attacker pawn-drop mate P*1b is uchifuzume.
    let normal = Board::from_sfen("7pk/9/7G1/9/9/9/9/9/9 b P 1").unwrap();
    assert!(is_uchifuzume(&normal, mv("P*1b")));
    assert!(!checking_moves(&normal).contains(&mv("P*1b")));
    assert!(!legal_moves(&normal).contains(&mv("P*1b")));

    // 2. Twin-king (attacker drop): identical to normal + Black king on 9i.
    let sougyoku_atk = Board::from_sfen("7pk/9/7G1/9/9/9/9/9/K8 b P 1").unwrap();
    assert!(is_uchifuzume(&sougyoku_atk, mv("P*1b")));
    assert!(!checking_moves(&sougyoku_atk).contains(&mv("P*1b")));
    assert!(!legal_moves(&sougyoku_atk).contains(&mv("P*1b")));

    // 3. Twin-king (defender reverse-check interposition pawn drop, L_basic(x_m) == empty):
    let sougyoku_def_mate = Board::from_sfen("7k1/5g3/7g1/3rBK3/8r/9/9/9/9 w p 1").unwrap();
    assert!(in_check(&sougyoku_def_mate, Color::White));
    assert!(!in_check(&sougyoku_def_mate, Color::Black));
    assert!(is_uchifuzume(&sougyoku_def_mate, mv("P*4c")));
    let (real_m, inter_m) = evasion_moves(&sougyoku_def_mate);
    assert!(!real_m.contains(&mv("P*4c")));
    assert!(!inter_m.contains(&mv("P*4c")));
    assert!(!legal_moves(&sougyoku_def_mate).contains(&mv("P*4c")));

    // 4. Twin-king (defender reverse-check interposition pawn drop, L_basic != empty, L_0 == empty):
    let sougyoku_def_escape = Board::from_sfen("7k1/5g3/7g1/3rBK3/9/9/9/9/9 w p 1").unwrap();
    assert!(in_check(&sougyoku_def_escape, Color::White));
    assert!(!in_check(&sougyoku_def_escape, Color::Black));
    assert!(!is_uchifuzume(&sougyoku_def_escape, mv("P*4c")));
    let (_real_e, inter_e) = evasion_moves(&sougyoku_def_escape);
    assert!(inter_e.contains(&mv("P*4c")));
    assert!(legal_moves(&sougyoku_def_escape).contains(&mv("P*4c")));
    let after_drop = sougyoku_def_escape.apply(mv("P*4c"));
    assert!(checking_moves(&after_drop).is_empty());
    assert!(!legal_moves(&after_drop).is_empty());
}
