//! Regression: the foundation benchmark corpus must stay parseable by the
//! dump/bench harnesses (`foundation_dump.rs` / `foundation_dump_mu.rs`).
//!
//! Those harnesses parse the trusted corpus with `Board::from_sfen_unchecked`
//! because the corpus intentionally includes edge cases with impossible
//! material (e.g. `edge_crowded` has three bishops) that the strict
//! `from_sfen` material check rejects. A regression to `from_sfen` makes the
//! dump/perft/bench runs abort midway on `edge_crowded`.

use rust_tsume::board::Board;

fn corpus_rows() -> Vec<(String, String)> {
    let text = std::fs::read_to_string("bench/foundation/corpus.tsv")
        .expect("read bench/foundation/corpus.tsv");
    text.lines()
        .skip(1) // header
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let cols: Vec<&str> = l.split('\t').collect();
            assert!(cols.len() >= 3, "malformed corpus row: {l}");
            (cols[0].to_string(), cols[2].to_string())
        })
        .collect()
}

#[test]
fn every_corpus_sfen_parses_unchecked() {
    let rows = corpus_rows();
    assert!(!rows.is_empty(), "corpus must not be empty");
    for (name, sfen) in rows {
        assert!(
            Board::from_sfen_unchecked(&sfen).is_ok(),
            "corpus entry {name} must parse via from_sfen_unchecked: {sfen}"
        );
    }
}

#[test]
fn edge_crowded_is_intentionally_impossible_material() {
    // `edge_crowded` has three bishops (two white + one black), which cannot
    // occur in shogi. This documents why the harness must use the unchecked
    // parser: the strict `from_sfen` rejects it, while `from_sfen_unchecked`
    // accepts it.
    let (_, sfen) = corpus_rows()
        .into_iter()
        .find(|(name, _)| name == "edge_crowded")
        .expect("edge_crowded must be in the corpus");
    assert!(
        Board::from_sfen(&sfen).is_err(),
        "edge_crowded should be rejected by strict material check"
    );
    assert!(Board::from_sfen_unchecked(&sfen).is_ok());
}
