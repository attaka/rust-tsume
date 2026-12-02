# Reserved holdout: 将棋図巧 99

伊藤看寿, 将棋図巧第99番, reference line 117 plies. SFEN and line-length metadata are transcribed from [the public record pinned at 24aca494](https://github.com/tokoroten/edo_era_tsume_shogi/blob/24aca494e0d19273080b9e03b001081a6de92222/collections/edo/zukou/problems/099.json). Its maintainers report continuous-check line and final-mate validation, but explicitly say the reference KIF source is withheld, original NDL scan has not been collated, manual review is needed, and uniqueness is unverified. The linked [NDL catalog](https://ndlsearch.ndl.go.jp/books/R100000002-I000000493927) identifies the historical source, not an independent verification of this SFEN. Therefore this is a provisional reproducible holdout, not an independently confirmed original diagram or strict shortest length. No solution moves or stated length enter the solver. Search of local research files found no prior use of zukou-099; this is not proof of absence elsewhere. If the provenance bar requires an independently collated diagram, replace before performance conclusions.

## Modern reserved holdout: 田島秀男「乱」

The initial position in `problems.tsv` is independently transcribed twice from
[長手数024](https://www.ne.jp/asahi/tetsu/toybox/kenkyu/kif/cho024.kif),
a Kakinoki KIF file (CP932; downloaded 2026-12-02, SHA-256
`a218e3321de9c77a7ebdb5c34db51a46a4c1bdf0cf4d8631597c673a1c619755`).
The source identifies the author, 詰パラ October 1999, 451 moves, 完全,
and 看寿賞長編賞. This describes the source's claims, not an independent
verification of shortest length, uniqueness, or sakui. Only the initial SFEN
is passed to the solver; the nominal length is fixture metadata. No previous
use was found in the two local preceding cycle holdouts; this does not prove
it was never used elsewhere. The z099 fixture remains provisional and optional.

The `bare-king-gold` and `lone-rook-cycle` controls are from
`tests/oracle_tests.rs`. The independent finite-graph oracle determines NoMate
for both; the current GHI stopgap may correctly return Unknown for the cyclic
rook case. The other fixtures are copied from the preceding cycle-order and
cycle-selective holdouts.
