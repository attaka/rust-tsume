//! Regression tests for the defender-uniqueness defect found by the
//! Unknown full-path audit (Issue #36, comment 7369462771):
//! `derive_sakui` treated an empty `equal_length_variations` list as
//! proof of defender uniqueness, but `equal_length_variations` silently
//! skips defender plies whose chosen continuation length could not be
//! determined within budget. A budget-starved analysis therefore
//! reported `defender_unique = true` with nothing measured.
//!
//! Defender uniqueness is now three-valued
//! ([`DefenderUniqueness`]): `Unique` is claimed only when every
//! defender ply was fully determined and no equal-length variation
//! exists; anything unmeasured yields `Undetermined`, never `Unique`.

use rust_tsume::board::{Board, Move};
use rust_tsume::derive::{derive_sakui, SakuiOutcome};
use rust_tsume::sakui::{
    defender_uniqueness, AlternativeVerdict, DefenderUniqueness, LineAnalysis, PlyAnalysis, Verdict,
};

fn alt(usi: &str, verdict: Verdict, mate_in: Option<usize>) -> AlternativeVerdict {
    AlternativeVerdict {
        mv: Move::from_usi(usi).unwrap(),
        verdict,
        mate_in,
        futile_interposition: false,
        futile_undetermined: false,
    }
}

fn defender_ply(
    chosen_mate_in: Option<usize>,
    alternatives: Vec<AlternativeVerdict>,
) -> PlyAnalysis {
    PlyAnalysis {
        ply: 2,
        attacker: false,
        chosen: Move::from_usi("P*1e").unwrap(),
        chosen_mate_in,
        alternatives,
    }
}

fn analysis(plies: Vec<PlyAnalysis>) -> LineAnalysis {
    LineAnalysis {
        line_valid: true,
        plies,
    }
}

#[test]
fn proven_equal_length_variation_refutes_uniqueness() {
    let a = analysis(vec![defender_ply(
        Some(2),
        vec![alt("P*2e", Verdict::Yes, Some(2))],
    )]);
    assert_eq!(defender_uniqueness(&a), DefenderUniqueness::NotUnique);
}

#[test]
fn fully_determined_without_equal_length_variation_is_unique() {
    let a = analysis(vec![defender_ply(
        Some(2),
        vec![
            alt("P*2e", Verdict::Yes, Some(4)),
            alt("P*3e", Verdict::No, None),
        ],
    )]);
    assert_eq!(defender_uniqueness(&a), DefenderUniqueness::Unique);
}

#[test]
fn undetermined_chosen_length_is_not_uniqueness() {
    // The audit's flip: chosen_mate_in is None at every defender ply,
    // so no comparison is possible at all.
    let a = analysis(vec![defender_ply(
        None,
        vec![alt("P*2e", Verdict::No, None)],
    )]);
    assert_eq!(defender_uniqueness(&a), DefenderUniqueness::Undetermined);
}

#[test]
fn mating_alternative_with_unknown_length_is_not_uniqueness() {
    // The alternative provably mates, but its length was not measured:
    // it might be exactly the chosen length.
    let a = analysis(vec![defender_ply(
        Some(2),
        vec![alt("P*2e", Verdict::Yes, None)],
    )]);
    assert_eq!(defender_uniqueness(&a), DefenderUniqueness::Undetermined);
}

#[test]
fn unknown_alternative_verdict_is_not_uniqueness() {
    let a = analysis(vec![defender_ply(
        Some(2),
        vec![alt("P*2e", Verdict::Unknown, None)],
    )]);
    assert_eq!(defender_uniqueness(&a), DefenderUniqueness::Undetermined);
}

#[test]
fn invalid_line_is_undetermined() {
    let a = LineAnalysis {
        line_valid: false,
        plies: Vec::new(),
    };
    assert_eq!(defender_uniqueness(&a), DefenderUniqueness::Undetermined);
}

#[test]
fn attacker_plies_do_not_gate_defender_uniqueness() {
    let attacker_ply = PlyAnalysis {
        ply: 1,
        attacker: true,
        chosen: Move::from_usi("G*1b").unwrap(),
        chosen_mate_in: None,
        alternatives: Vec::new(),
    };
    let a = analysis(vec![
        attacker_ply,
        defender_ply(Some(0), vec![alt("P*2e", Verdict::No, None)]),
    ]);
    assert_eq!(defender_uniqueness(&a), DefenderUniqueness::Unique);
}

#[test]
fn futile_interposition_is_never_classified_as_not_unique() {
    let futile_same_len = AlternativeVerdict {
        mv: Move::from_usi("P*2e").unwrap(),
        verdict: Verdict::Yes,
        mate_in: Some(1),
        futile_interposition: true,
        futile_undetermined: false,
    };
    let futile_no_len = AlternativeVerdict {
        mv: Move::from_usi("P*3e").unwrap(),
        verdict: Verdict::Yes,
        mate_in: None,
        futile_interposition: true,
        futile_undetermined: false,
    };
    let a = analysis(vec![defender_ply(
        Some(1),
        vec![futile_same_len, futile_no_len],
    )]);
    assert_eq!(defender_uniqueness(&a), DefenderUniqueness::Unique);
}

/// End-to-end regression on the audit's reproduction position
/// (synthetic, not a composed work): a rook-and-gold tsume where an
/// equal-length variation provably exists. With a full alternative
/// budget the derivation must say `NotUnique`; with the alternative
/// budget starved to 1 node — the exact configuration that used to
/// flip `defender_unique` to `true` — it must say `Undetermined`.
#[test]
fn budget_starved_derivation_never_claims_defender_uniqueness() {
    let board = Board::from_sfen("8k/9/9/9/9/9/9/9/4R1L2 b G 1").unwrap();
    // `alt_budget` is shared cumulatively across Stages 4–7, so give a
    // full cumulative budget (3_000_000) ensuring Stage 6 retains enough
    // nodes after Stages 4, 5, and 7 to reach the equal-length variation.
    match derive_sakui(&board, 200_000, 3_000_000) {
        SakuiOutcome::Derived(d) => {
            assert_eq!(
                d.flags.defender_uniqueness,
                DefenderUniqueness::NotUnique,
                "full budget must find the equal-length variation: {d:?}"
            );
        }
        other => panic!("expected Derived at full budget, got {other:?}"),
    }
    match derive_sakui(&board, 200_000, 1) {
        SakuiOutcome::Derived(d) => {
            assert_eq!(
                d.flags.defender_uniqueness,
                DefenderUniqueness::Undetermined,
                "starved budget must not claim uniqueness: {d:?}"
            );
            assert!(
                !d.flags.strict_unique,
                "strict uniqueness must not be claimed either: {d:?}"
            );
        }
        other => panic!("expected Derived at starved budget, got {other:?}"),
    }
}
