use rust_tsume::board::{Board, Move};
use rust_tsume::check::MateStatus;
use rust_tsume::completeness::{
    verify_completeness, verify_completeness_with_ruleset, CompletedCheck, CompletenessConfig,
    CompletenessCounterexample, CompletenessVerdict, PendingCheck,
};
use rust_tsume::control::StopReason;
use rust_tsume::convention::{
    AuthorIntentPolicy, CertificationStatus, ConventionRuleset, LengthKind,
    SameLengthSurplusPolicy, VariableLengthPolicy,
};
use rust_tsume::fast_solve::{solve_fast, FastSolveOutcome};
use rust_tsume::sakui::CountingModel;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

fn decided_strict_ruleset() -> ConventionRuleset {
    ConventionRuleset {
        id: "tsume-convention-strict-decided",
        version: "0.1.0",
        same_length_surplus_hand: SameLengthSurplusPolicy::Defect,
        variable_length_defence: VariableLengthPolicy::Defect,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
    }
}

fn decided_surplus_allowed_ruleset() -> ConventionRuleset {
    ConventionRuleset {
        id: "tsume-convention-surplus-allowed-decided",
        version: "0.1.0",
        same_length_surplus_hand: SameLengthSurplusPolicy::AllowedNote,
        variable_length_defence: VariableLengthPolicy::AllowedNote,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
    }
}

#[test]
fn completeness_default_ruleset_never_claims_complete_due_to_undetermined_policy() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let cfg = CompletenessConfig::new(100_000, 100_000);
    let r = verify_completeness(&board, &cfg);
    match r.verdict {
        CompletenessVerdict::Unknown(u) => {
            assert_eq!(u.mate_status, MateStatus::ProvenMate);
            assert_eq!(
                u.candidate_line,
                Some(vec![Move::from_usi("G*5b").unwrap()])
            );
            assert!(u
                .pending_checks
                .contains(&PendingCheck::ConventionPolicyUndetermined {
                    policy: "variable_length_defence",
                }));
        }
        other => panic!("DEFAULT ruleset must yield Unknown, got {other:?}"),
    }
}

#[test]
fn completeness_proves_complete_with_evidence_under_decided_ruleset() {
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let cfg = CompletenessConfig::new(100_000, 100_000);
    let ruleset = decided_strict_ruleset();
    let r = verify_completeness_with_ruleset(&board, &cfg, &ruleset);
    match r.verdict {
        CompletenessVerdict::Complete(proof) => {
            assert_eq!(proof.ruleset, ruleset);
            assert_eq!(proof.counting_model, CountingModel::BasicAllLegal);
            assert_eq!(proof.length, 1);
            assert_eq!(proof.line, vec![Move::from_usi("G*5b").unwrap()]);
            assert_eq!(proof.value.plies, 1);
            assert!(proof.value.no_surplus);
            assert!(proof.certificate_ref.proof_dag_nodes > 0);
            assert_eq!(proof.lengths.strict.kind, LengthKind::StrictRedundant);
            assert_eq!(
                proof.lengths.strict.certification,
                CertificationStatus::CertifiedExact
            );
            assert!(!proof.author_intent_asserted);
            assert!(proof.verified_checks.contains(&CompletedCheck::ValidInit));
            assert!(proof
                .verified_checks
                .contains(&CompletedCheck::ConventionPolicyDecided));
        }
        other => panic!("expected Complete under decided ruleset, got {other:?}"),
    }
}

#[test]
fn completeness_proves_complete_on_3ply_work_with_short_variation() {
    // Valid-init 3-ply complete mate (`9/7sl/6P1k/9/6G1P/6L2/9/9/9 b B 1`):
    // `B*2d 1c2c 3e3d` (no surplus, no side solution, no equal-length or
    // variable-length variation).
    let board = Board::from_sfen("9/7sl/6P1k/9/6G1P/6L2/9/9/9 b B 1").unwrap();
    let cfg = CompletenessConfig::new(200_000, 500_000);
    let ruleset = decided_strict_ruleset();
    let r = verify_completeness_with_ruleset(&board, &cfg, &ruleset);
    match r.verdict {
        CompletenessVerdict::Complete(proof) => {
            assert_eq!(proof.length, 3);
            assert!(proof.value.no_surplus);
            assert!(proof
                .verified_checks
                .iter()
                .any(|c| matches!(c, CompletedCheck::AttackerUniqueness { .. })));
            assert!(proof
                .verified_checks
                .iter()
                .any(|c| matches!(c, CompletedCheck::DefenderBranches { .. })));
        }
        other => panic!("expected Complete under strict decided ruleset, got {other:?}"),
    }
}

#[test]
fn completeness_refutes_same_length_side_solution() {
    // G*1b and G*2b both mate in 1 (余詰).
    let board = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b 2G 1").unwrap();
    // Note: 2G here has both SurplusHand and SideSolution; use 1G? Wait: with 1G,
    // `8k/9/7PP/9/9/9/9/9/4K4 b G 1` has G*1b and G*2b without surplus hand!
    let board_no_surplus = Board::from_sfen("8k/9/7PP/9/9/9/9/9/4K4 b G 1").unwrap();
    let cfg = CompletenessConfig::new(100_000, 100_000);
    let r = verify_completeness(&board_no_surplus, &cfg);
    match r.verdict {
        CompletenessVerdict::Incomplete(refut) => {
            assert!(refut.early_terminated);
            assert_eq!(refut.mate_status, MateStatus::ProvenMate);
            match refut.primary_counterexample {
                CompletenessCounterexample::SideSolution {
                    ply,
                    longer_than_composed,
                    ..
                } => {
                    assert_eq!(ply, 1);
                    assert_eq!(longer_than_composed, Some(false));
                }
                other => panic!("expected SideSolution, got {other:?}"),
            }
        }
        other => panic!("expected Incomplete(SideSolution), got {other:?}"),
    }
    let _ = board;
}

#[test]
fn completeness_refutes_longer_side_solution_beyond_nominal_length() {
    // 11-ply main line (`9a8b+`) with a 19-ply side solution (`9b8a+`).
    let board = Board::from_sfen("B1k6/S7R/ppppppppp/9/9/9/9/9/9 b - 1").unwrap();
    let cfg = CompletenessConfig::new(1_000_000, 2_000_000).with_per_alt_node_limit(500_000);
    let r = verify_completeness(&board, &cfg);
    match r.verdict {
        CompletenessVerdict::Incomplete(refut) => {
            assert!(refut.early_terminated);
            assert_eq!(refut.mate_status, MateStatus::ProvenMate);
            match refut.primary_counterexample {
                CompletenessCounterexample::SideSolution { .. }
                | CompletenessCounterexample::SurplusHand { .. } => {
                    // Either SurplusHand (Stage 3 early termination on (11, 0))
                    // or SideSolution (Stage 4) is a proven refutation.
                }
                other => panic!("expected SideSolution or SurplusHand, got {other:?}"),
            }
        }
        other => panic!("expected Incomplete, got {other:?}"),
    }

    // A longer side solution at ply 3 has its own witness and certificate.
    let longer_alt_board = Board::from_sfen("8k/9/9/6B2/6L2/9/9/9/7R1 b p 1").unwrap();
    let r2 = verify_completeness(&longer_alt_board, &cfg);
    match r2.verdict {
        CompletenessVerdict::Incomplete(refut) => {
            assert!(refut.early_terminated);
            assert_eq!(refut.mate_status, MateStatus::ProvenMate);
            match refut.primary_counterexample {
                CompletenessCounterexample::SideSolution {
                    ply,
                    longer_than_composed,
                    strict_bound,
                    witness_line,
                    certificate_ref,
                    ..
                } => {
                    assert_eq!(ply, 3);
                    assert_eq!(
                        longer_than_composed,
                        Some(true),
                        "3-ply side solution > 0 nominal remaining"
                    );
                    assert_eq!(strict_bound, Some(3));
                    assert!(witness_line.is_some());
                    assert!(certificate_ref.is_some());
                }
                other => panic!("expected longer SideSolution, got {other:?}"),
            }
        }
        other => panic!("expected Incomplete(longer SideSolution), got {other:?}"),
    }
}

#[test]
fn completeness_refutes_invalid_init_nomate_and_surplus_hand() {
    let cfg = CompletenessConfig::new(100_000, 100_000);

    // 1. InvalidInit: defender king already in check at root.
    let invalid = Board::from_sfen("4k4/4G4/4P4/9/9/9/9/9/4K4 b - 1").unwrap();
    match verify_completeness(&invalid, &cfg).verdict {
        CompletenessVerdict::Incomplete(refut) => {
            assert!(refut.early_terminated);
            assert!(matches!(
                refut.primary_counterexample,
                CompletenessCounterexample::InvalidInit { .. }
            ));
        }
        other => panic!("expected Incomplete(InvalidInit), got {other:?}"),
    }

    // 2. NoMate (history-independent).
    let nomate = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    match verify_completeness(&nomate, &cfg).verdict {
        CompletenessVerdict::Incomplete(refut) => {
            assert_eq!(refut.mate_status, MateStatus::NoMate);
            assert!(matches!(
                refut.primary_counterexample,
                CompletenessCounterexample::NoMate {
                    history_independent: true,
                    ..
                }
            ));
        }
        other => panic!("expected Incomplete(NoMate), got {other:?}"),
    }

    // 3. SurplusHand (本手順駒余り).
    let surplus = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b 2G 1").unwrap();
    match verify_completeness(&surplus, &cfg).verdict {
        CompletenessVerdict::Incomplete(refut) => {
            assert!(refut.early_terminated);
            assert!(matches!(
                refut.primary_counterexample,
                CompletenessCounterexample::SurplusHand { .. }
            ));
        }
        other => panic!("expected Incomplete(SurplusHand), got {other:?}"),
    }
}

#[test]
fn completeness_refutes_non_limited_same_length_surplus_and_variable_length_by_ruleset() {
    let cfg = CompletenessConfig::new(200_000, 500_000);
    let strict_rules = decided_strict_ruleset();
    let allowed_rules = decided_surplus_allowed_ruleset();

    // 1. NonLimitedDefence (Hendo): `L*5f` has two equal-length no-surplus
    //    defender replies (`5d6d -> G*7d` and `5d4d -> G*3d`).
    let hendo_board = Board::from_sfen("9/9/2npppn2/4k4/2Pn1nP2/9/4P4/9/9 b LG 1").unwrap();
    match verify_completeness_with_ruleset(&hendo_board, &cfg, &strict_rules).verdict {
        CompletenessVerdict::Incomplete(refut) => {
            assert!(
                matches!(
                    refut.primary_counterexample,
                    CompletenessCounterexample::NonLimitedDefence { .. }
                ),
                "unexpected counterexample: {:?}",
                refut.primary_counterexample
            );
        }
        other => panic!("expected NonLimitedDefence on Hendo board, got {other:?}"),
    }

    // 2. Same-length surplus: `L*5f 5d4d G*3d` mates cleanly, while `5d6d -> 8d7d`
    //    mates in 3 with `G + P` surplus in hand (`SameLengthSurplus`).
    let surplus_branch_board =
        Board::from_sfen("9/9/2npppn2/1Gp1k4/2Pn1nP2/9/4P4/9/9 b LG 1").unwrap();
    match verify_completeness_with_ruleset(&surplus_branch_board, &cfg, &strict_rules).verdict {
        CompletenessVerdict::Incomplete(refut) => {
            assert!(
                matches!(
                    refut.primary_counterexample,
                    CompletenessCounterexample::SameLengthSurplus { .. }
                ),
                "unexpected counterexample: {:?}",
                refut.primary_counterexample
            );
        }
        other => panic!("expected SameLengthSurplus under Defect policy, got {other:?}"),
    }
    assert!(matches!(
        verify_completeness_with_ruleset(&surplus_branch_board, &cfg, &allowed_rules).verdict,
        CompletenessVerdict::Complete(_)
    ));

    // 3. VariableLengthPolicy::Defect vs AllowedNote on ruleset policies
    //    (DEFAULT leaves variable_length_defence Undetermined -> Unknown).
    let mate1 = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    assert!(matches!(
        verify_completeness_with_ruleset(&mate1, &cfg, &ConventionRuleset::DEFAULT).verdict,
        CompletenessVerdict::Unknown(_)
    ));
    assert!(matches!(
        verify_completeness_with_ruleset(&mate1, &cfg, &strict_rules).verdict,
        CompletenessVerdict::Complete(_)
    ));
    assert!(matches!(
        verify_completeness_with_ruleset(&mate1, &cfg, &allowed_rules).verdict,
        CompletenessVerdict::Complete(_)
    ));
}

#[test]
fn completeness_respects_r0_same_solution_equivalence() {
    // T18: `4c1c` and `4c1c+` are R0-equivalent final promote/unpromote moves.
    let board = Board::from_sfen("6Bpk/9/5R3/9/9/9/9/9/9 b - 1").unwrap();
    let cfg = CompletenessConfig::new(50_000, 100_000);
    let r = verify_completeness_with_ruleset(&board, &cfg, &decided_strict_ruleset());
    assert!(
        matches!(r.verdict, CompletenessVerdict::Complete(_)),
        "R0-equivalent twin must yield Complete, got {:?}",
        r.verdict
    );
}

#[test]
fn completeness_returns_unknown_with_pending_checks_on_limits_and_mudaai() {
    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();

    // 1. Tight solve_node_limit -> Unknown(ForcedMateSearch).
    let tight_solve = CompletenessConfig::new(1, 100_000);
    match verify_completeness_with_ruleset(&z076, &tight_solve, &decided_strict_ruleset()).verdict {
        CompletenessVerdict::Unknown(u) => {
            assert_eq!(u.mate_status, MateStatus::Unknown);
            assert_eq!(u.stop_reason, Some(StopReason::NodeBudget));
            assert!(u.pending_checks.contains(&PendingCheck::ForcedMateSearch));
        }
        other => panic!("expected Unknown on tight solve limit, got {other:?}"),
    }

    // 2. Zero time limit -> Unknown(ForcedMateSearch, Deadline).
    let mate1 = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    let timeout_cfg = CompletenessConfig::new(100_000, 100_000).with_time_limit(Duration::ZERO);
    match verify_completeness_with_ruleset(&mate1, &timeout_cfg, &decided_strict_ruleset()).verdict
    {
        CompletenessVerdict::Unknown(u) => {
            assert_eq!(u.stop_reason, Some(StopReason::Deadline));
            assert!(u.pending_checks.contains(&PendingCheck::ForcedMateSearch));
        }
        other => panic!("expected Unknown on timeout, got {other:?}"),
    }

    // 3. Cancelled stop flag -> Unknown(ForcedMateSearch, Cancelled).
    let stop = Arc::new(AtomicBool::new(true));
    let cancel_cfg = CompletenessConfig::new(100_000, 100_000).with_stop(stop);
    match verify_completeness_with_ruleset(&mate1, &cancel_cfg, &decided_strict_ruleset()).verdict {
        CompletenessVerdict::Unknown(u) => {
            assert_eq!(u.stop_reason, Some(StopReason::Cancelled));
            assert!(u.pending_checks.contains(&PendingCheck::ForcedMateSearch));
        }
        other => panic!("expected Unknown on cancellation, got {other:?}"),
    }

    // 4. Tight verify_node_limit on a multi-alternative position -> Unknown with pending checks.
    let multi_alt_board = Board::from_sfen("9/7sl/6P1k/9/6G1P/6L2/9/9/9 b B 1").unwrap();
    let tight_verify = CompletenessConfig::new(100_000, 0);
    match verify_completeness_with_ruleset(
        &multi_alt_board,
        &tight_verify,
        &decided_strict_ruleset(),
    )
    .verdict
    {
        CompletenessVerdict::Unknown(u) => {
            assert_eq!(u.mate_status, MateStatus::ProvenMate);
            assert!(!u.pending_checks.is_empty());
        }
        other => panic!("expected Unknown on zero verify budget, got {other:?}"),
    }

    // 5. Mudaai-filtered line (`dropped > 0`): must keep MudaaiNominalCertification
    //    and VariationClassificationIncomplete pending, never Complete.
    let mudaai_board = Board::from_sfen("7lk/7l1/7G1/9/9/9/9/9/7R1 b p 1").unwrap();
    let cfg = CompletenessConfig::new(200_000, 500_000);
    match verify_completeness_with_ruleset(&mudaai_board, &cfg, &decided_strict_ruleset()).verdict {
        CompletenessVerdict::Unknown(u) => {
            assert_eq!(u.mate_status, MateStatus::ProvenMate);
            assert!(u
                .pending_checks
                .iter()
                .any(|p| matches!(p, PendingCheck::MudaaiNominalCertification { dropped_pairs } if *dropped_pairs > 0)));
            assert!(u
                .pending_checks
                .iter()
                .any(|p| matches!(p, PendingCheck::VariationClassificationIncomplete { .. })));
        }
        other => panic!("expected Unknown with MudaaiNominalCertification, got {other:?}"),
    }
}

#[test]
fn entry1_skips_verification_search_compared_to_entry2() {
    let board = Board::from_sfen("9/7sl/6P1k/9/6G1P/6L2/9/9/9 b B 1").unwrap();
    let fast = solve_fast(&board, 200_000);
    let comp = verify_completeness_with_ruleset(
        &board,
        &CompletenessConfig::new(200_000, 500_000),
        &decided_strict_ruleset(),
    );
    assert_eq!(fast.stats.verification_nodes, 0);
    assert!(
        comp.stats.verification_nodes > 0,
        "Entry 2 must perform verification searches, got verification_nodes={}",
        comp.stats.verification_nodes
    );
    match (&fast.outcome, &comp.verdict) {
        (FastSolveOutcome::Mate { pv, .. }, CompletenessVerdict::Complete(proof)) => {
            assert_eq!(pv, &proof.line);
        }
        other => panic!("unexpected outcomes: {other:?}"),
    }
}
