//! Issue #223 Stage 4 / #222 §1 `ValidInit(x_0)` conformance tests.
//!
//! Verifies all 8 admissibility conditions for initial tsume positions:
//! 1. Side to move is the attacker (`t(s_0) = A`).
//! 2. Defender's king is not in check (`!Check_D(x_0)`).
//! 3. Exactly one defender king on the board.
//! 4. At most one attacker king on the board.
//! 5. Total piece counts across board (promoted demoted to base) and both
//!    hands do not exceed `T = (18, 4, 4, 4, 4, 2, 2)`.
//! 6. Standard-diagram defender-hand complement `H_D = T - B_count - H_A` when
//!    defender hand is omitted, vs explicit specification when provided.
//! 7. At most one unpromoted pawn per file for each side (no nifu).
//! 8. No immobile unpromoted pieces on dead ranks (pawn/lance on farthest
//!    rank, knight on two farthest ranks).

use rust_tsume::board::{Board, DefenderHandMode, InitValidationError, STANDARD_PIECE_TOTALS};
use rust_tsume::piece::{Color, HandKind, PieceKind};

// ---- Condition 1: t(s_0) = A ----

#[test]
fn cond1_rejects_wrong_turn() {
    // Attacker is Black, but SFEN says White to move.
    let b = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 w G 1").unwrap();
    assert_eq!(
        b.validate_init(Color::Black),
        Err(InitValidationError::WrongTurn {
            expected: Color::Black,
            actual: Color::White,
        })
    );
    assert!(Board::from_sfen_init(
        "4k4/9/4P4/9/9/9/9/9/4K4 w G 1",
        Color::Black,
        DefenderHandMode::Explicit
    )
    .is_err());

    // Attacker is White, but SFEN says Black to move.
    let w = Board::from_sfen("4K4/9/4p4/9/9/9/9/9/4k4 b g 1").unwrap();
    assert_eq!(
        w.validate_init(Color::White),
        Err(InitValidationError::WrongTurn {
            expected: Color::White,
            actual: Color::Black,
        })
    );

    // Matching turn passes.
    let ok_b = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    assert_eq!(ok_b.validate_init(Color::Black), Ok(()));
    let ok_w = Board::from_sfen("9/9/9/9/9/9/4p4/9/4K4 w g 1").unwrap();
    assert_eq!(ok_w.validate_init(Color::White), Ok(()));
}

// ---- Condition 2: !Check_D(x_0) ----

#[test]
fn cond2_rejects_defender_king_initially_in_check() {
    // Black rook on 5i directly checks White king on 5a.
    let rook_check = Board::from_sfen("4k4/9/9/9/9/9/9/9/4R4 b G 1").unwrap();
    assert_eq!(
        rook_check.validate_init(Color::Black),
        Err(InitValidationError::DefenderInCheck {
            defender: Color::White,
        })
    );

    // Black pawn on 5b checks White king on 5a.
    let pawn_check = Board::from_sfen("4k4/4P4/9/9/9/9/9/9/9 b G 1").unwrap();
    assert_eq!(
        pawn_check.validate_init(Color::Black),
        Err(InitValidationError::DefenderInCheck {
            defender: Color::White,
        })
    );

    // White attacker: White rook on 5a checks Black king on 5i.
    let white_atk_check = Board::from_sfen("4r4/9/9/9/9/9/9/9/4K4 w g 1").unwrap();
    assert_eq!(
        white_atk_check.validate_init(Color::White),
        Err(InitValidationError::DefenderInCheck {
            defender: Color::Black,
        })
    );

    // Blocked ray is NOT check -> valid.
    let blocked = Board::from_sfen("4k4/9/4p4/9/9/9/9/9/4R4 b G 1").unwrap();
    assert_eq!(blocked.validate_init(Color::Black), Ok(()));

    // Twin-king position where attacker king is in check, but defender king
    // is NOT in check -> satisfies Condition 2 (!Check_D).
    let attacker_in_check = Board::from_sfen("8k/9/9/9/9/9/9/4r4/4K4 b G 1").unwrap();
    assert_eq!(attacker_in_check.validate_init(Color::Black), Ok(()));
}

// ---- Condition 3: exactly one defender king ----

#[test]
fn cond3_requires_exactly_one_defender_king() {
    // Zero defender kings.
    let no_def_king = Board::from_sfen_unchecked("9/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    assert_eq!(
        no_def_king.validate_init(Color::Black),
        Err(InitValidationError::DefenderKingCount {
            defender: Color::White,
            count: 0,
        })
    );

    // Two defender kings.
    let two_def_kings = Board::from_sfen_unchecked("3k1k3/9/9/9/9/9/9/9/4K4 b G 1").unwrap();
    assert_eq!(
        two_def_kings.validate_init(Color::Black),
        Err(InitValidationError::DefenderKingCount {
            defender: Color::White,
            count: 2,
        })
    );

    assert!(Board::from_sfen_init(
        "9/9/4P4/9/9/9/9/9/4K4 b G 1",
        Color::Black,
        DefenderHandMode::Explicit
    )
    .is_err());
}

// ---- Condition 4: at most one attacker king ----

#[test]
fn cond4_requires_at_most_one_attacker_king() {
    // Zero attacker kings (single-king tsume) is valid.
    let zero_atk = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
    assert_eq!(zero_atk.validate_init(Color::Black), Ok(()));

    // One attacker king (twin-king tsume) is valid.
    let one_atk = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/4K4 b G 1").unwrap();
    assert_eq!(one_atk.validate_init(Color::Black), Ok(()));

    // Two attacker kings must be rejected.
    let two_atk = Board::from_sfen_unchecked("4k4/9/9/9/9/9/9/3K1K3/9 b G 1").unwrap();
    assert_eq!(
        two_atk.validate_init(Color::Black),
        Err(InitValidationError::AttackerKingCount {
            attacker: Color::Black,
            count: 2,
        })
    );
}

// ---- Condition 5: B_count(s_0) + H_A(s_0) + H_D(s_0) <= T ----

#[test]
fn cond5_rejects_piece_count_overflow_including_promoted_pieces() {
    // 1 Dragon (+R) + 1 Rook (r) on board + 1 Rook (R) in hand = 3 > 2.
    let three_rooks = Board::from_sfen_unchecked("4k4/9/9/9/9/9/1+R7/1r7/9 b R 1").unwrap();
    assert_eq!(
        three_rooks.validate_init(Color::Black),
        Err(InitValidationError::PieceCountExceeded {
            kind: HandKind::Rook,
            total: 3,
            max: 2,
        })
    );

    // 1 Tokin (+P) + 1 Pawn (p) on board + 17 Pawns in hand = 19 > 18.
    let nineteen_pawns = Board::from_sfen_unchecked("4k4/9/1+P7/1p7/9/9/9/9/9 b 17P 1").unwrap();
    assert_eq!(
        nineteen_pawns.validate_init(Color::Black),
        Err(InitValidationError::PieceCountExceeded {
            kind: HandKind::Pawn,
            total: 19,
            max: 18,
        })
    );

    // 5 Golds (3 on board + 1 Black hand + 1 White hand) > 4.
    let five_golds = Board::from_sfen_unchecked("4k4/9/1G1G1G3/9/9/9/9/9/9 b Gg 1").unwrap();
    assert_eq!(
        five_golds.validate_init(Color::Black),
        Err(InitValidationError::PieceCountExceeded {
            kind: HandKind::Gold,
            total: 5,
            max: 4,
        })
    );

    // Exact standard total T across board + both hands is valid.
    let exact = Board::from_sfen("4k4/9/9/9/9/9/9/9/9 b 18P4L4N4S4G2B2R 1").unwrap();
    assert_eq!(exact.validate_init(Color::Black), Ok(()));
}

// ---- Condition 6: defender hand complement vs explicit specification ----

#[test]
fn cond6_complements_omitted_defender_hand_and_respects_explicit_hand() {
    // Standard diagram with defender hand omitted:
    // Board: 1 Tokin (+P -> Pawn), 1 Horse (+B -> Bishop), 1 White King (excluded)
    // Attacker hand: 1 Gold, 2 Pawns.
    // Expected H_D = T - B_count - H_A:
    //   Pawn:   18 - 1 - 2 = 15
    //   Lance:   4 - 0 - 0 = 4
    //   Knight:  4 - 0 - 0 = 4
    //   Silver:  4 - 0 - 0 = 4
    //   Gold:    4 - 0 - 1 = 3
    //   Bishop:  2 - 1 - 0 = 1
    //   Rook:    2 - 0 - 0 = 2
    let sfen_omitted = "4k4/9/1+P7/9/9/9/1+B7/9/9 b G2P 1";
    let b = Board::from_sfen_init(
        sfen_omitted,
        Color::Black,
        DefenderHandMode::ComplementIfOmitted,
    )
    .unwrap();
    assert_eq!(b.hand(Color::Black), &[2, 0, 0, 0, 1, 0, 0]);
    assert_eq!(b.hand(Color::White), &[15, 4, 4, 4, 3, 1, 2]);
    assert_eq!(b.hash, b.compute_hash());
    // Componentwise sum equals T.
    let bc = b.board_piece_counts();
    for hk in HandKind::ALL {
        let i = hk as usize;
        assert_eq!(
            bc[i] + b.hand(Color::Black)[i] + b.hand(Color::White)[i],
            STANDARD_PIECE_TOTALS[i]
        );
    }

    // Standard diagram whose B_count + H_A > T must fail complement.
    let overflow_sfen = "4k4/9/1+R7/1R7/9/9/9/9/9 b R 1";
    assert!(Board::from_sfen_init(
        overflow_sfen,
        Color::Black,
        DefenderHandMode::ComplementIfOmitted
    )
    .is_err());
    let overflow_raw = Board::from_sfen_unchecked(overflow_sfen).unwrap();
    assert_eq!(
        overflow_raw.with_complemented_defender_hand(Color::Black),
        Err(InitValidationError::PieceCountExceeded {
            kind: HandKind::Rook,
            total: 3,
            max: 2,
        })
    );

    // Explicit defender hand in SFEN replaces complement even under ComplementIfOmitted.
    let sfen_explicit_def = "4k4/9/1+P7/9/9/9/1+B7/9/9 b G2Pp 1";
    let b_exp = Board::from_sfen_init(
        sfen_explicit_def,
        Color::Black,
        DefenderHandMode::ComplementIfOmitted,
    )
    .unwrap();
    assert_eq!(b_exp.hand(Color::Black), &[2, 0, 0, 0, 1, 0, 0]);
    assert_eq!(b_exp.hand(Color::White), &[1, 0, 0, 0, 0, 0, 0]);

    // Explicit defender hand that causes total > T is rejected.
    let sfen_explicit_overflow = "4k4/9/1+R7/9/9/9/9/9/9 b Rr 1";
    assert!(Board::from_sfen_init(
        sfen_explicit_overflow,
        Color::Black,
        DefenderHandMode::ComplementIfOmitted
    )
    .is_err());

    // Explicit mode keeps omitted defender hand at zero.
    let b_no_comp =
        Board::from_sfen_init(sfen_omitted, Color::Black, DefenderHandMode::Explicit).unwrap();
    assert_eq!(b_no_comp.hand(Color::White), &[0; 7]);
}

// ---- Condition 7: no nifu (at most one unpromoted pawn per file, both sides) ----

#[test]
fn cond7_rejects_nifu_for_both_sides_and_allows_tokin() {
    // Black nifu on file 8 (index 1).
    let black_nifu = Board::from_sfen("4k4/9/9/9/9/9/1P7/1P7/9 b - 1").unwrap();
    assert_eq!(
        black_nifu.validate_init(Color::Black),
        Err(InitValidationError::DoublePawn {
            color: Color::Black,
            file: 8,
        })
    );

    // White nifu on file 3 (index 6).
    let white_nifu = Board::from_sfen("4k4/6p2/6p2/9/9/9/9/9/9 b - 1").unwrap();
    assert_eq!(
        white_nifu.validate_init(Color::Black),
        Err(InitValidationError::DoublePawn {
            color: Color::White,
            file: 3,
        })
    );

    // Unpromoted pawn + Tokin of the same side on the same file is legal.
    let pawn_and_tokin = Board::from_sfen("4k4/9/1+P7/9/9/9/1P7/9/9 b - 1").unwrap();
    assert_eq!(pawn_and_tokin.validate_init(Color::Black), Ok(()));

    // One Black pawn and one White pawn on the same file is legal.
    let opposing_pawns = Board::from_sfen("4k4/9/1p7/9/9/9/1P7/9/9 b - 1").unwrap();
    assert_eq!(opposing_pawns.validate_init(Color::Black), Ok(()));
}

// ---- Condition 8: no immobile unpromoted pieces on dead ranks ----

#[test]
fn cond8_rejects_immobile_unpromoted_pieces_and_allows_promoted_or_mobile() {
    let illegal_cases = [
        // Black pawn on rank 1 (a)
        ("P3k4/9/9/9/9/9/9/9/9 b - 1", Color::Black, PieceKind::Pawn),
        // Black lance on rank 1 (a)
        ("L3k4/9/9/9/9/9/9/9/9 b - 1", Color::Black, PieceKind::Lance),
        // Black knight on rank 1 (a)
        (
            "N3k4/9/9/9/9/9/9/9/9 b - 1",
            Color::Black,
            PieceKind::Knight,
        ),
        // Black knight on rank 2 (b)
        (
            "4k4/N8/9/9/9/9/9/9/9 b - 1",
            Color::Black,
            PieceKind::Knight,
        ),
        // White pawn on rank 9 (i)
        ("4k4/9/9/9/9/9/9/9/p8 b - 1", Color::White, PieceKind::Pawn),
        // White lance on rank 9 (i)
        ("4k4/9/9/9/9/9/9/9/l8 b - 1", Color::White, PieceKind::Lance),
        // White knight on rank 8 (h)
        (
            "4k4/9/9/9/9/9/9/n8/9 b - 1",
            Color::White,
            PieceKind::Knight,
        ),
        // White knight on rank 9 (i)
        (
            "4k4/9/9/9/9/9/9/9/n8 b - 1",
            Color::White,
            PieceKind::Knight,
        ),
    ];
    for (sfen, expected_color, expected_kind) in illegal_cases {
        let b = Board::from_sfen(sfen).unwrap();
        match b.validate_init(Color::Black) {
            Err(InitValidationError::ImmobilePiece { color, kind, .. }) => {
                assert_eq!(color, expected_color, "sfen={sfen}");
                assert_eq!(kind, expected_kind, "sfen={sfen}");
            }
            other => panic!("expected ImmobilePiece for {sfen}, got {other:?}"),
        }
    }

    // Promoted pieces on dead ranks are mobile and legal.
    let promoted_ok = [
        "+P3k4/9/9/9/9/9/9/9/9 b - 1",
        "+L3k4/9/9/9/9/9/9/9/9 b - 1",
        "+N3k4/9/9/9/9/9/9/9/9 b - 1",
        "4k4/+N8/9/9/9/9/9/9/9 b - 1",
        "4k4/9/9/9/9/9/9/9/+p8 b - 1",
        "4k4/9/9/9/9/9/9/9/+l8 b - 1",
        "4k4/9/9/9/9/9/9/+n8/9 b - 1",
        "4k4/9/9/9/9/9/9/9/+n8 b - 1",
    ];
    for sfen in promoted_ok {
        let b = Board::from_sfen(sfen).unwrap();
        assert_eq!(b.validate_init(Color::Black), Ok(()), "sfen={sfen}");
    }

    // Boundary mobile ranks are legal.
    let mobile_boundary = [
        "4k4/P8/9/9/9/9/9/9/9 b - 1", // Black pawn on rank 2
        "4k4/L8/9/9/9/9/9/9/9 b - 1", // Black lance on rank 2
        "4k4/9/N8/9/9/9/9/9/9 b - 1", // Black knight on rank 3
        "4k4/9/9/9/9/9/9/p8/9 b - 1", // White pawn on rank 8
        "4k4/9/9/9/9/9/9/l8/9 b - 1", // White lance on rank 8
        "4k4/9/9/9/9/9/n8/9/9 b - 1", // White knight on rank 7
    ];
    for sfen in mobile_boundary {
        let b = Board::from_sfen(sfen).unwrap();
        assert_eq!(b.validate_init(Color::Black), Ok(()), "sfen={sfen}");
    }
}

// ---- Legacy from_sfen error format compatibility ----

#[test]
fn from_sfen_preserves_legacy_piece_count_overflow_error_string() {
    // 3 Rooks (2 on board + 1 in hand) -> Rook has PieceKind::index() == 6.
    let err = Board::from_sfen("4k4/9/9/9/9/9/1+R7/1r7/9 b R 1").unwrap_err();
    assert_eq!(
        err,
        "too many pieces of kind index 6 across board and hands (3 > 2)"
    );
}

// ---- Corpus compatibility check ----

const CORPUS_PLACEHOLDER_SFEN: &str =
    "（利用条件未確認のため配布物に含めない。ローカル台帳に保管）";
const EXPECTED_CORPUS_TOTAL_ROWS: usize = 241;
const EXPECTED_CORPUS_PUBLIC_SFEN_ROWS: usize = 31;
const EXPECTED_CORPUS_PLACEHOLDER_ROWS: usize = 210;

fn verify_corpus_text(
    text: &str,
    expected_total: usize,
    expected_sfens: usize,
) -> Result<(usize, usize), String> {
    let mut lines = text.lines();
    let header_line = lines
        .next()
        .ok_or_else(|| "corpus CSV is empty (missing header)".to_string())?;
    let headers: Vec<&str> = header_line.split(',').collect();
    let expected_cols = headers.len();
    let sfen_col = headers
        .iter()
        .position(|h| h.trim() == "sfen")
        .ok_or_else(|| "corpus CSV header missing 'sfen' column".to_string())?;

    let mut total_rows = 0usize;
    let mut checked_sfens = 0usize;
    let mut placeholder_rows = 0usize;

    for (idx, line) in lines.enumerate() {
        let line_no = idx + 2;
        if line.trim().is_empty() {
            continue;
        }
        total_rows += 1;
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() != expected_cols {
            return Err(format!(
                "corpus row {line_no} has {} columns, expected {expected_cols}",
                cols.len()
            ));
        }
        let sfen = cols[sfen_col].trim().trim_matches('"');
        if sfen == CORPUS_PLACEHOLDER_SFEN {
            placeholder_rows += 1;
            continue;
        }
        if sfen.matches('/').count() != 8 {
            return Err(format!(
                "corpus row {line_no} has unextractable SFEN cell: {sfen:?}"
            ));
        }
        let parsed =
            Board::from_sfen(sfen).map_err(|e| format!("corpus row {line_no} from_sfen: {e}"))?;
        let attacker = parsed.turn;
        let b = Board::from_sfen_init(sfen, attacker, DefenderHandMode::Explicit)
            .map_err(|e| format!("corpus row {line_no} ValidInit: {e}"))?;
        if let Err(e) = b.validate_init(attacker) {
            return Err(format!("corpus row {line_no} validate_init: {e}"));
        }
        checked_sfens += 1;
    }

    if total_rows != expected_total {
        return Err(format!(
            "corpus row count mismatch: got {total_rows}, expected {expected_total}"
        ));
    }
    if checked_sfens != expected_sfens {
        return Err(format!(
            "corpus verified SFEN count mismatch: got {checked_sfens}, expected {expected_sfens}"
        ));
    }
    if checked_sfens + placeholder_rows != total_rows {
        return Err(format!(
            "corpus accounting mismatch: {checked_sfens} + {placeholder_rows} != {total_rows}"
        ));
    }
    Ok((checked_sfens, placeholder_rows))
}

fn verify_corpus_file(
    path: &std::path::Path,
    expected_total: usize,
    expected_sfens: usize,
) -> Result<(usize, usize), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read corpus at {}: {e}", path.display()))?;
    verify_corpus_text(&text, expected_total, expected_sfens)
}

#[test]
fn corpus_initial_positions_satisfy_valid_init() {
    let path = std::path::Path::new("bench/corpus/corpus.csv");
    let (checked, placeholders) = verify_corpus_file(
        path,
        EXPECTED_CORPUS_TOTAL_ROWS,
        EXPECTED_CORPUS_PUBLIC_SFEN_ROWS,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(checked, EXPECTED_CORPUS_PUBLIC_SFEN_ROWS);
    assert_eq!(placeholders, EXPECTED_CORPUS_PLACEHOLDER_ROWS);
    assert_eq!(checked + placeholders, EXPECTED_CORPUS_TOTAL_ROWS);
}

#[test]
fn corpus_check_fails_when_unreadable_malformed_or_short_count() {
    // 1. Unreadable corpus file must fail (never return Ok).
    let missing = verify_corpus_file(
        std::path::Path::new("bench/corpus/nonexistent_corpus.csv"),
        EXPECTED_CORPUS_TOTAL_ROWS,
        EXPECTED_CORPUS_PUBLIC_SFEN_ROWS,
    );
    assert!(missing.is_err(), "missing corpus file must fail");

    // 2. Row with unextractable SFEN must fail (never be silently skipped).
    let unextractable_csv = "id,sfen\n1,not_a_valid_sfen\n";
    let bad_sfen = verify_corpus_text(unextractable_csv, 1, 1);
    assert!(bad_sfen.is_err(), "unextractable SFEN row must fail");

    // 3. Short verified count must fail against expected corpus count.
    let short_csv = "id,sfen\n1,4k4/9/4P4/9/9/9/9/9/4K4 b G 1\n";
    let short = verify_corpus_text(short_csv, 2, 2);
    assert!(short.is_err(), "short corpus count must fail");
}
