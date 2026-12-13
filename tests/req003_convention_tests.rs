//! REQ-003 acceptance and regression tests:
//! - Separation of strict redundant length (`D_strict`), mudaai-excluded
//!   length, and composition-evaluated length.
//! - Versioned `ConventionRuleset` decoupled from search, keeping main-line
//!   surplus hand (`本手順駒余り`) distinct from same-length alternative
//!   surplus hand (`同手数駒余り`).
//! - Explicit claim kinds, bounds, certification status, applied rule, and
//!   certificate references on every length.
//! - Variable-length defence (`変長`) criteria explicitly undetermined by
//!   default.
//! - Composer intent (`作者の意図`) never asserted from the board alone.
//! - Distinction between `MateStatus::NoMate` and `MateStatus::Unknown`.

use rust_tsume::board::Board;
use rust_tsume::check::{
    check_composition, check_composition_with_ruleset, Completeness, Defect, MateStatus,
};
use rust_tsume::convention::{
    AuthorIntentPolicy, CertificationStatus, ClaimKind, ConventionNote, ConventionRuleset,
    LengthBounds, LengthKind, SameLengthSurplusPolicy, VariableLengthPolicy,
    MUDAAI_OPERATIONAL_RULE, STRICT_SEMANTICS_RULE,
};

#[test]
fn req003_z076_separates_strict_and_composition_evaluated_lengths_and_certifications() {
    // REQ-003 acceptance criterion: on a work where strict redundant length
    // and composition-evaluated length differ (z076: strict 9 vs nominal 3),
    // report both meanings and certification statuses separately.
    let board = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let r = check_composition(&board, 2_000_000, 2_000_000);
    assert_eq!(r.mate_status, MateStatus::ProvenMate);
    let sol = r.solution.expect("z076 must solve");

    assert_eq!(r.ruleset, ConventionRuleset::DEFAULT);
    assert_eq!(
        r.ruleset.variable_length_defence,
        VariableLengthPolicy::Undetermined
    );
    assert_eq!(
        r.ruleset.author_intent,
        AuthorIntentPolicy::BoardOnlyNeverAssertsIntent
    );
    assert!(!sol.author_intent_asserted);
    assert!(r.unverified.convention_policy_undetermined);

    // 1. Strict redundant length (all legal evasions).
    let strict = &sol.lengths.strict;
    assert_eq!(strict.kind, LengthKind::StrictRedundant);
    assert_eq!(strict.claim_kind, ClaimKind::StrictMateUpperBound);
    assert_eq!(strict.observed, Some(9));
    assert_eq!(strict.bounds, LengthBounds::upper_only(9));
    assert_eq!(
        strict.certification,
        CertificationStatus::CertifiedUpperBound
    );
    assert!(strict.certification.is_certified());
    let cert_ref = strict.certificate_ref.expect("must have certificate ref");
    assert_eq!(cert_ref.verifier, "verify_proof_dag_covering");
    assert!(cert_ref.proof_dag_nodes > 0);
    assert_eq!(strict.applied_rule, STRICT_SEMANTICS_RULE);

    // 2. Mudaai-excluded operational length.
    let mudaai = &sol.lengths.mudaai_excluded;
    assert_eq!(mudaai.kind, LengthKind::MudaaiExcluded);
    assert_eq!(mudaai.claim_kind, ClaimKind::OperationalMudaaiLength);
    assert_eq!(mudaai.observed, Some(3));
    assert_eq!(mudaai.bounds, LengthBounds::unknown());
    assert_eq!(mudaai.certification, CertificationStatus::Uncertified);
    assert!(!mudaai.certification.is_certified());
    assert_eq!(mudaai.certificate_ref, None);
    assert_eq!(mudaai.applied_rule, MUDAAI_OPERATIONAL_RULE);

    // 3. Composition-evaluated length under versioned convention ruleset.
    let eval = &sol.lengths.composition_evaluated;
    assert_eq!(eval.kind, LengthKind::CompositionEvaluated);
    assert_eq!(eval.claim_kind, ClaimKind::CompositionEvaluatedCandidate);
    assert_eq!(eval.observed, Some(3));
    assert_eq!(eval.bounds, LengthBounds::unknown());
    assert_eq!(eval.certification, CertificationStatus::Uncertified);
    assert!(!eval.certification.is_certified());
    assert_eq!(eval.certificate_ref, None);
    assert_eq!(eval.applied_rule, r.ruleset.label());

    assert_ne!(strict.observed, eval.observed);
    assert_ne!(strict.certification, eval.certification);
    assert_eq!(sol.nominal_certified, eval.certification.is_certified());
    // z076's 3-ply nominal line ends only in mate-modulo-mudaai (not strict
    // checkmate), so under BasicAllLegal (P1-1) it is rejected as a basic-model
    // baseline (`line_valid == false`) and `SameLengthSurplusNotChecked` is
    // conservatively retained rather than cleared against a shorter nominal N.
    let vc = r
        .variation_classification
        .as_ref()
        .expect("variation classification must be populated on ProvenMate");
    assert!(!vc.line_valid);
    assert!(!vc.all_defender_branches_determined());
    assert!(r
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));
    assert!(r
        .convention_notes
        .contains(&ConventionNote::VariableLengthPolicyUndetermined));
    assert!(r
        .convention_notes
        .contains(&ConventionNote::AuthorIntentNotAssertedFromBoard));

    // When budget-starved (`alt_budget == 0`), `SameLengthSurplusNotChecked`
    // must also remain present.
    let r_starved = check_composition(&board, 2_000_000, 0);
    assert!(r_starved
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));
}

#[test]
fn req003_mainline_surplus_stays_defect_and_ruleset_metadata_stays_decoupled_from_search() {
    // G*5b mates in 1 with 1 extra gold in hand (本手順駒余り).
    let board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b 2G 1").unwrap();

    let r_default = check_composition(&board, 100_000, 2_000_000);
    let r_note = check_composition_with_ruleset(
        &board,
        100_000,
        2_000_000,
        &ConventionRuleset::SURPLUS_ALLOWED_NOTE,
    );
    let undetermined_surplus = ConventionRuleset {
        id: "tsume-convention-surplus-undetermined",
        version: "0.1.0-draft",
        same_length_surplus_hand: SameLengthSurplusPolicy::Undetermined,
        variable_length_defence: VariableLengthPolicy::Undetermined,
        author_intent: AuthorIntentPolicy::BoardOnlyNeverAssertsIntent,
        ..ConventionRuleset::DEFAULT
    };
    let r_und = check_composition_with_ruleset(&board, 100_000, 2_000_000, &undetermined_surplus);

    // Search result (line and strict proof) is identical across all rulesets.
    let sol_def = r_default.solution.as_ref().expect("solved");
    let sol_note = r_note.solution.as_ref().expect("solved");
    let sol_und = r_und.solution.as_ref().expect("solved");
    assert_eq!(sol_def.line, sol_note.line);
    assert_eq!(sol_def.line, sol_und.line);
    assert_eq!(sol_def.lengths.strict, sol_note.lengths.strict);
    assert_eq!(sol_def.lengths.strict, sol_und.lengths.strict);
    assert_eq!(
        sol_def.lengths.strict.certification,
        CertificationStatus::CertifiedExact
    );
    assert_eq!(
        sol_def.lengths.strict.claim_kind,
        ClaimKind::StrictMateExact
    );
    assert_eq!(sol_def.lengths.strict.bounds, LengthBounds::exact(1));
    assert_eq!(
        sol_def.lengths.composition_evaluated.certification,
        CertificationStatus::Uncertified
    );
    assert_eq!(
        sol_def.lengths.composition_evaluated.applied_rule,
        ConventionRuleset::DEFAULT.label()
    );
    assert_eq!(
        sol_note.lengths.composition_evaluated.applied_rule,
        ConventionRuleset::SURPLUS_ALLOWED_NOTE.label()
    );

    // Main-line surplus hand (本手順駒余り) is ALWAYS Defect::SurplusHand;
    // SURPLUS_ALLOWED_NOTE governs 同手数駒余り, never main-line surplus.
    for r in [&r_default, &r_note, &r_und] {
        assert_eq!(r.completeness, Completeness::Incomplete);
        assert_eq!(r.defects, vec![Defect::SurplusHand]);
    }
    // 1-ply mate has no defender branches left undetermined, so
    // `SameLengthSurplusNotChecked` is cleared under SURPLUS_ALLOWED_NOTE.
    assert!(!r_note
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusNotChecked));
    assert!(r_und
        .convention_notes
        .contains(&ConventionNote::SameLengthSurplusPolicyUndetermined));
}

#[test]
fn req003_nomate_and_budget_unknown_are_distinguished() {
    // Proven unmateable position -> MateStatus::NoMate.
    let nomate_board = Board::from_sfen("9/9/9/9/4k4/9/9/9/9 b G 1").unwrap();
    let r_nomate = check_composition(&nomate_board, 100_000, 2_000_000);
    assert_eq!(r_nomate.mate_status, MateStatus::NoMate);
    assert_eq!(r_nomate.completeness, Completeness::Unknown);
    assert!(r_nomate.solution.is_none());
    assert_eq!(r_nomate.ruleset, ConventionRuleset::DEFAULT);
    assert!(r_nomate.unverified.convention_policy_undetermined);

    // Budget-starved search on a mating position -> MateStatus::Unknown (never NoMate).
    let z076 = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();
    let r_unknown = check_composition(&z076, 1, 0);
    assert_eq!(r_unknown.mate_status, MateStatus::Unknown);
    assert_eq!(r_unknown.completeness, Completeness::Unknown);
    assert!(r_unknown.solution.is_none());
    assert!(r_unknown.unverified.convention_policy_undetermined);
}
