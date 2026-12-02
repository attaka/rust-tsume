# Frontier corpus

`suffixes.csv` contains only positions: the solver must receive an SFEN and no line or source-move metadata. Remaining is the count of plies along the source line, not a proof of shortest forced mate. The KIF parser stops at the first `詰み`, so trailing variations are intentionally excluded and not validated. The source files are fetched to a temporary directory, SHA-256 recorded in `sources.tsv`, and not redistributed. `generate.py` requires Python 3, network access, Cargo, and the repository checkout containing this directory. It converts each source diagram, replays the published main line, checks every move against `legal_moves`, checks every attacker ply for check, and reports final strict mate and modulo status. The test is a single line, not a proof against all defenses.

- cho024: 451-ply Ran (田島秀男), strict mate.
- cho023: 463-ply 七條兼三, strict mate. KIF gives January 1990, while the site's list says February 1990.
- cho022a: 501-ply Symmetry (井上徹也), final has three legal defenses; `verify_pv_excl` accepts mate modulo futile interpositions. Do not treat any listed remaining length as a strict mate bound. Its KIF notes author revisions dated 2023-10-20 to plies 414, 436, and 468. It also contains trailing variations (some 503-ply) which the main-line parser does not validate.

Metadata files are separate, for research inspection only; `generated_order_rank` is 1-based position in `checking_moves`, not a search score or preferred move. `defenses` counts all legal moves after the source attack, including interpositions. Source-specific moves must not be used by normal solver.

Reserved holdout: 梅田亮, 逡巡の恋 (447 plies; 1997), `+sS5+P1/+P4+p2p/PP4l2/4+sS3/B1prl2P1/3Bp1k1+P/5P2+p/p2+n1L3/L+p5+RG b 3N3g4p 1`. Only the header and diagram of https://www.ne.jp/asahi/tetsu/toybox/kenkyu/kif/cho025.kif were read; no solution examined or solver run. The source warns the original intended line was incorrectly set at publication. Confirm diagram and eligibility independently before use.

Use `--remaining N` to add a chosen suffix and `--annotate-ply N` to privately inspect a single source move in addition to the coarse samples. These overwrite local generated files; do not commit additional complete lines or use move metadata in ordinary solving.
