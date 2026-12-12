//! df-pn search (v2): proof-number / disproof-number search with
//! threshold control and a transposition table, developed along the
//! lines of KomoringHeights' df-pn+ design:
//!
//! * **Initial estimation** (KHO: `initial_estimation`): a newly created
//!   child is not initialised to pn = dn = 1 blindly. A bounded AND/OR
//!   search (depth [`EST_DEPTH`], node-capped) computes an initial
//!   (pn, dn) from the frontier shape; when it proves mate it also
//!   yields the mating line, and when it proves no-mate (exactly, i.e.
//!   not via a repetition leaf) the child is terminal.
//! * **Delayed expansion** (KHO: `delayed_move_list` /
//!   `local_expansion`): children are created in batches of [`BATCH`];
//!   uncreated children count as virtual pn = dn = 1 in the parent's
//!   aggregation. This stops the arena blow-up of v1's eager expansion
//!   on positions where the defender has many drops.
//! * **Dominance, disproof direction only** (KHO: superiority relations
//!   after Seo 1999): a transposition index keyed by the board alone
//!   (hands excluded). If a stored position with the same board is
//!   proven no-mate, and the new position gives the attacker no more
//!   hand pieces and the defender no fewer, the new position is also
//!   no-mate (the refutation strategy transfers move by move, and the
//!   hand inclusions are preserved under play). The proof direction is
//!   deliberately not transferred: a dominance-proven mate has no line
//!   to present, and stamping dn = INF on an unproven node can stall
//!   the parent's threshold loop.
//!
//! **Graph structure** (2026-12-01): the arena is a graph, not a
//! tree -- one node per distinct position (full Zobrist key, hands
//! and turn included). A child whose position already has a node
//! links to that node, so transpositions are searched once and their
//! values shared by every parent. Cycles can exist in the graph
//! (positions reachable from each other), so a node on the current
//! search path is never *descended into* again: it is skipped during
//! child selection (its stored values still feed the parent's
//! aggregation as an estimate). Path repetitions still materialise
//! as separate terminal leaves, exactly as in the tree version.
//!
//! Not yet ported from KHO: confluence double-count elimination
//! (proof/disproof footprints); repetition is still path-based
//! (see below).
//!
//! OR nodes are the attacker to move (a single mating child proves the
//! node), AND nodes are the defender to move (every defence must mate).
//!   OR:  pn = min(child pn), dn = sum(child dn)
//!   AND: pn = sum(child pn), dn = min(child dn)
//! Root pn = 0 proves mate, root dn = 0 proves no mate. A claimed mate
//! is always re-checked with the independent `verify_pv` replay, and the
//! PV is then refined by the exhaustive AND/OR search bounded by the
//! df-pn line's length, with futile interpositions filtered out at the
//! final confirmation step (verified modulo mudaai).
//!
//! Repetition: a child whose position already occurs on the current
//! path is a terminal "no mate" leaf (sennichite = attacker failure)
//! and marks its ancestors history-dependent; history-dependent results
//! are never written to the transposition table (a simple GHI
//! avoidance). Estimates that used a repetition leaf are likewise
//! marked history-dependent.

use crate::board::{file_of, make_sq, rank_of, Board, Move, Z_SQ, Z_TURN};
use crate::control::{Control, StopReason};
use crate::movegen::{checking_moves, evasion_moves, is_mated, piece_attacks_square};
use crate::piece::{Color, Piece, PieceKind};
use crate::proof::{
    build_proof_dag_for_with_control, check_proof_dag_for_controlled, copy_subdag_into,
    specialize_proof_dag_for_controlled, Proof, ProofDag, ProofId,
};
use crate::proofpieces::ProofPieces;
use crate::shortest::{
    minimize_strict_mate_with_bounds, DisproofSeedPolicy, MinimizationPolicy, SharedBounds,
    ShortestOutcome, ShortestStats,
};
use crate::solver::{verify_pv, verify_pv_for};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const INF: u32 = 1_000_000_000;

/// Children created per batch by delayed expansion.
const BATCH: usize = 6;
/// Depth (plies) and node budget of the initial-estimation search.
const EST_DEPTH: usize = 3;
const EST_BUDGET: u64 = 1200;
/// Default per-search sub-budget cap for `DisproofSeedPolicy::CertifiedAcyclic`
/// so certification never consumes enough budget to starve Phase S minimization.
const DEFAULT_CERTIFIED_SEED_MAX_BUDGET: u64 = 50_000;
/// Default size (MiB) of the fixed-memory TT used by the verified
/// engine. Overridable with `RT_TT_MB` and, for USI, `USI_Hash`.
pub const DEFAULT_TT_MB: usize = 64;
/// Estimates are guidance, not facts: clamp them far below INF so an
/// inconsistent estimate (large dn with pn > 0) can never stall or
/// fabricate a parent's threshold decision.
const EST_CLAMP: u32 = 1_000_000;

/// Default wall-clock cap (ms) for the post-deadline salvage step in
/// `refine_mate` (Issue #117). When minimization is cut by the deadline after
/// producing a verified improvement, the salvage finishes proof-cache
/// registration and mudaai filtering under this short, fixed cap instead of
/// the already-expired caller deadline. The actual work is normally
/// sub-millisecond, so 1 s is a generous but bounded "short" cap; exceeding it
/// only abandons the remaining filtering/cache work -- the verified line in
/// hand is still returned as a non-minimal `Mate` (never a nomate verdict,
/// and never `Unknown` while a verified proof exists). Overridable for tests
/// via [`DfpnSolver::set_salvage_deadline_ms`].
pub const SALVAGE_DEADLINE_MS: u64 = 1_000;

/// Method A: maximum number of certified disproof facts transferred
/// from the proof TT into Phase S `SharedBounds`, chosen
/// largest-certified-subtree first (`amount` descending). 16,384 is
/// 6.25% of the default `BoundedTt` capacity (1<<15 clusters x 8 ways
/// = 262,144 slots). The value was fixed by the mitigation experiment
/// (Issue #25 comment 7383868275): at this cap, z053's ExactMinimal
/// reach fully recovered to the transfer-off level while z211 kept
/// reaching ExactMinimal, and the independent review (Issue #25
/// comment 7384051693) approved merging Method A with this cap behind
/// a flag. The flag initially defaulted to off; the default was
/// switched on after the 50-problem benchmark (Issue #25 comment
/// 7391190509) confirmed verdict/bound parity with the transfer off.
pub const TT_DISPROOF_TRANSFER_CAP: usize = 16_384;

/// Cap on the time `finish_with_mudaai` reserves for the 駒余り
/// cleaning after the PV selection step, in milliseconds. The
/// reserve is half of the time remaining at the selection step,
/// capped at this value: the cleaning's bounded search needs only a
/// small share, and an uncapped half would leave too little for the
/// selection on long finishes (z070's selection needs ~82 s).
pub const SELECTION_CLEAN_RESERVE_MS: u64 = 20_000;

/// Cap on the time `refine_mate` reserves for the finish steps that
/// follow minimization, in milliseconds. The reserve is a sixth of
/// the time remaining when refinement starts, capped at this value:
/// enough for the selection to run meaningfully (it previously got
/// 2-3 ms on z182 / z038) and for the cleaning to run, small enough
/// that minimization keeps the bulk of the budget -- a larger
/// reserve (a quarter, capped at 30 s) measurably cost z038 its
/// ExactMinimal completion, whose refinement finishes only ~15 s
/// before the deadline.
pub const FINISH_RESERVE_MS: u64 = 20_000;

/// Time the PV selection step may use out of `remaining`: what is
/// left after the cleaning reserve (half of `remaining`, capped at
/// [`SELECTION_CLEAN_RESERVE_MS`]).
fn selection_budget(remaining: Duration) -> Duration {
    let reserve = (remaining / 2).min(Duration::from_millis(SELECTION_CLEAN_RESERVE_MS));
    remaining - reserve
}

/// Time reserved for the finish steps out of `remaining` when
/// minimization starts: a sixth of `remaining`, capped at
/// [`FINISH_RESERVE_MS`].
fn finish_reserve(remaining: Duration) -> Duration {
    (remaining / 6).min(Duration::from_millis(FINISH_RESERVE_MS))
}

/// `min` over two optional deadlines (either may be `None` = unbounded),
/// used to combine a shared control's deadline with the solver's own
/// (possibly pulled-back) refinement deadline.
fn min_deadline(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) => Some(x),
        (None, y) => y,
    }
}

/// How `DfpnSolver` computes initial `(pn, dn)` priors on newly created nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EstMode {
    /// Existing bounded recursive AND/OR estimation search (`estimate()`).
    #[default]
    Legacy,
    /// O(1) KomoringHeights-style static df-pn+ liberty/support heuristics plus
    /// fast short-circuit terminal `is_mated` check on AND children.
    Static,
    /// Adaptive: `Static` on open/high-hand positions (`>= 8` total hand pieces),
    /// shallow `(depth=1, budget=64)` estimation on tight low-hand positions.
    Adaptive,
}

/// Post-proof behaviour after df-pn finds a mate (PR #6 Review #2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SolveMode {
    /// Full verification, `ProofDag` extraction/caching, shortest-mate
    /// confirmation, and `mudaai` filtering.
    #[default]
    Full,
    /// Raw df-pn verdict and PV only (fast search-speed benchmark mode;
    /// skips `ProofDag` assembly/registration and refinement).
    ProofOnly,
    /// Complete `ProofDag` extraction, independent DAG verification, and
    /// `ProofPieces` caching without `refine_mate` shortest-mate or
    /// `mudaai` post-processing.
    ProofDagOnly,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DfpnResult {
    Mate {
        pv: Vec<Move>,
        visits: u64,
        nodes: usize,
        /// True when the PV length was confirmed minimal by re-running
        /// the exhaustive AND/OR search up to that length.
        pv_minimal: bool,
    },
    NoMate {
        visits: u64,
        nodes: usize,
    },
    Unknown {
        visits: u64,
        nodes: usize,
    },
}

#[derive(Clone, PartialEq)]
enum NodeState {
    Unexpanded,
    /// All legal moves are known; `children` holds the first
    /// `children.len()` of them, created so far (delayed expansion).
    Expanded {
        moves: Vec<Move>,
        children: Vec<(Move, usize)>,
    },
    Terminal,
}

#[derive(Clone)]
struct Node {
    board: Board,
    attacker: bool,
    pn: u32,
    dn: u32,
    state: NodeState,
    history_dependent: bool,
    /// Whether the initial estimation has been applied to this
    /// node. Always true in eager mode (estimation runs at child
    /// creation); in lazy mode it stays false until the node is
    /// first visited, so children that are created but never
    /// searched cost no estimation at all.
    estimated: bool,
}

/// One dominance-index entry: exact board squares, turn, attacker role,
/// and hands for a disproven (dn = 0) path-independent position, filed
/// under the board-only key.
#[derive(Clone)]
struct DomEntry {
    squares: [Option<Piece>; 81],
    turn: Color,
    attacker: Color,
    atk: [u8; 7],
    def: [u8; 7],
}

/// Witness data attached to an arena node settled without growing full
/// child nodes (via `estimate` or `ProofPieces`).
///
/// Five distinct plies concepts are kept separate across the solver
/// (Phase A-1):
/// 1. `pv`: one concrete legal mating witness (may follow a single
///    defence shorter than the position's full forced-mate bound).
/// 2. Longest defence line in a proof tree.
/// 3. `upper_bound`: proven forced-mate plies upper bound across all
///    defences of the proof behind this node; bounded re-searches
///    (`refine_mate` and proof-tree rebuilds) must use this bound,
///    never `pv.len()`.
/// 4. Strict shortest mate length (mudaai-allowing shortest forced mate).
/// 5. Nominal mate length (modulo mudaai, after `filter_pv`).
#[derive(Clone)]
enum LeafProof {
    Local(ProofId),
    Cached(Arc<ProofDag>),
}

#[derive(Clone)]
struct ProvenLeaf {
    pv: Vec<Move>,
    upper_bound: usize,
    proof: Option<LeafProof>,
}

/// Explicit forced-mate plies upper bound across all defences in a proven
/// subgraph (Phase A-1 / PR #1 P0). Never fall back to `pv.len()` when
/// `Unknown`: a single witness PV can be strictly shorter than the full
/// forced mate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvenBound {
    Known(usize),
    Unknown,
}

pub struct DfpnSolver {
    frontier: frontier_witness::FrontierHints,
    nodes: Vec<Node>,
    /// Graph index: full position hash -> arena index. Every created
    /// node is registered here except path-repetition leaves.
    index: HashMap<u64, usize>,
    /// On-path marks for arena indices on the current recursion
    /// stack; never selected for descent (cycle guard for the graph
    /// structure). A stamp vector replaces the former
    /// `HashSet<usize>` (L2 P3): entry sets the mark, exit clears it,
    /// which is exactly the set's insert/remove pairing here (a node
    /// on the path is never re-entered, and every entry is paired
    /// with an exit in `dfpn`).
    path_stamp: Vec<u32>,
    tt: HashMap<u64, (u32, u32)>,
    dom: HashMap<u64, Vec<DomEntry>>,
    /// Proven-leaf witnesses and their separate forced-mate upper bounds
    /// (Phase A-1).
    proven_leaves: HashMap<usize, ProvenLeaf>,
    path: Vec<u64>,
    visits: u64,
    visit_budget: u64,
    arena_cap: usize,
    aborted: bool,
    /// PR #229 fix6 item 1: set when the legacy raw search aborts on the
    /// *visit* budget (as opposed to the arena cap, external
    /// cancellation, or the deadline). Only a visit-budget abort rejects
    /// the current (already-counted) visit probe, so only then is the
    /// billable visit count `visits - 1`; every other abort bills the
    /// full `visits`.
    budget_aborted: bool,
    /// PR #229 fix6 item 1: set when the combined df-pn/estimate
    /// allowance is exhausted *before* the current visit probe. The
    /// rejected probe was not counted, so the billable visit count is
    /// `visits` (no `-1`), unlike the post-increment visit-budget abort.
    budget_aborted_pre: bool,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    /// Profiling accumulators (roadmap 1-1), active only when the
    /// RT_DFPN_PROFILE env var is set. Measurement only: no search
    /// behaviour depends on them.
    prof: bool,
    est_depth: usize,
    est_budget: u64,
    /// Lazy estimation (RT_EST_LAZY): children are created with
    /// pn = dn = 1 and the detailed estimation runs only when a
    /// node is first visited. Profiling showed estimation consumes
    /// over 99.5% of proof time while many created children are
    /// never visited at all.
    est_lazy: bool,
    /// Initial `(pn, dn)` mode (`Legacy`, `Static`, or `Adaptive`).
    est_mode: EstMode,
    /// Group and defer redundant AND-node drop interpositions behind one
    /// cheapest representative drop per blocking square (Phase T-2).
    delayed_interpositions: bool,
    /// For AND nodes under `delayed_interpositions`: index in `moves` where
    /// deferred redundant interpositions begin.
    and_inter_start: HashMap<usize, usize>,
    t_estimate_ns: u64,
    t_expand_ns: u64,
    t_apply_ns: u64,
    n_estimate: u64,
    n_links: u64,
    /// The attacker's colour for the current `solve` call (the side
    /// to move at the root). Dominance compares hands by role --
    /// attacker vs defender -- not by fixed colour (review round 2,
    /// P1-1: a white-to-move root inverted the relation).
    attacker_color: Color,
    /// Post-proof mode (`Full`, `ProofOnly`, or `ProofDagOnly`).
    solve_mode: SolveMode,
    /// Internal nodes consumed by the initial-estimation searches
    /// (sum of budget spent in `estimate` calls). Counted always:
    /// df-pn visit counts alone hide this cost (review round 2).
    est_nodes: u64,
    /// PR #229 fix6 item 1: while a `solve_controlled` legacy raw
    /// search runs under a *finite* shared budget, this is the fixed
    /// combined allowance (`min(saved_visit_budget, shared remainder)`)
    /// out of which both df-pn visits and estimation searches draw.
    /// Unlike fix5 it is *not* shrunk as work is billed: the remaining
    /// allowance is recomputed as `est_pool - visits - est_nodes`
    /// before each estimate call, and the df-pn visit allowance
    /// (`visit_budget`) is left at the full combined cap so a
    /// non-budget abort never under-counts executed visits. `None`
    /// outside that window and for unlimited/absent shared controls --
    /// the legacy `solve` path never touches it.
    est_pool: Option<u64>,
    /// Deepest path length reached during the last search.
    max_depth: usize,
    /// Wall time of the df-pn phase of the last `solve`, in
    /// milliseconds; the post-processing phases are excluded, so
    /// proof time and post time can be reported separately.
    last_proof_ms: u128,
    /// How often the GHI stopgap refused to share a
    /// history-dependent node during the last search.
    hd_unshared: u64,
    /// GHI instrumentation (A2): a definite disproof (`dn == 0`) that
    /// carries the `history_dependent` flag was offered for reuse on
    /// another path, and the stopgap refused it.
    hd_disproof_blocked: u64,
    /// GHI instrumentation (A2): such a path-dependent disproof was
    /// actually reused. Stays zero with the stopgap enabled; non-zero
    /// only through the test-only `ghi_unsafe` toggle.
    hd_disproof_reused: u64,
    /// GHI instrumentation (A2): a `dn == 0` transposition-table value
    /// was used while the arena node for the same board was flagged
    /// `history_dependent` and `dn == 0` -- the stale-flag exposure
    /// tracked in `GHI.md` §3. A tripwire, not a proof of unsoundness.
    hd_disproof_tt_stale: u64,
    /// Strict GHI path-dependence separation (A3, `RT_GHI_STRICT`). When
    /// on, a disproof value is trusted only if its whole contributing
    /// subgraph is history-free: TT `dn == 0` entries are not reused,
    /// hand-dominance disproofs are disabled, and a root `NoMate` needs
    /// the HD-free disproof-reachability audit, not just a clean root
    /// flag. Conservative: it can only turn a would-be `NoMate` into
    /// `Unknown`. Off by default; the legacy engine only (the TT engine
    /// already certifies every `NoMate`).
    ghi_strict: bool,
    /// Strict-mode instrumentation: `dn == 0` TT entries refused because
    /// a disproof may have been derived under another path.
    strict_tt_disproof_blocked: u64,
    /// Arena index of the last search's root. `None` before any search
    /// and when the verdict came from a cache without an arena.
    last_arena_root: Option<usize>,
    /// Testing only: disable the GHI stopgap (share
    /// history-dependent nodes, trust history-dependent disproofs)
    /// to reproduce the pre-stopgap behaviour when hunting for GHI
    /// counterexamples against the oracle. Never on in production.
    ghi_unsafe: bool,
    /// Disproof-direction hand-dominance pruning (Phase A-5).
    use_dominance: bool,
    /// Number of child prunings via `dom_disproven` during the last `solve()`.
    dominance_hits: u64,
    /// Proven forced-mate upper bound of the last `solve()` (None when
    /// unknown or not a mate).
    last_proven_bound: Option<usize>,
    /// Detailed per-phase wall-clock breakdown of the last `solve()`.
    last_timings: SolveTimings,
    /// Independent resource cap for root proof-tree fallback rebuilds (Phase B-2).
    root_rebuild_budget: RootRebuildBudget,
    /// Wall-clock cap (ms) for the post-deadline salvage step in `refine_mate`
    /// (Issue #117). See [`SALVAGE_DEADLINE_MS`]; overridable for tests via
    /// [`DfpnSolver::set_salvage_deadline_ms`].
    salvage_deadline_ms: u64,
    /// Per-search arena storing subproofs retained from `estimate()` (Phase C-1).
    proof_dag: ProofDag,
    /// Retain full subproofs from `estimate()` for zero-re-search root DAG extraction (Phase C-1).
    keep_proofs: bool,
    /// Independently strictly verified root `ProofDag` for the exact
    /// board of the last `solve()` (`check_proof_dag_for(board, dag, attacker) == true`).
    last_proof_dag: Option<Arc<ProofDag>>,
    /// Verified covering `ProofDag` from the last `solve()` (equal to
    /// `last_proof_dag` on fresh solves, or the original covering DAG
    /// on `ProofPieces` cache hits when the defender hand shrank).
    last_covering_proof_dag: Option<Arc<ProofDag>>,
    /// Strategy for post-proof shortest-mate confirmation (Phase S).
    minimization_policy: MinimizationPolicy,
    /// Policy for seeding certified acyclic disproofs into Phase S (Item 1).
    disproof_seed_policy: DisproofSeedPolicy,
    /// Optional explicit step budget override for `DisproofSeedPolicy::CertifiedAcyclic`.
    disproof_seed_budget: Option<u64>,
    /// Statistics from the most recent Phase S minimization call (if run).
    last_shortest_stats: Option<ShortestStats>,
    /// Proof-pieces cache (証明駒): persists across `solve` calls
    /// on this instance, unlike the per-search state above.
    ppt: ProofPieces,
    /// Opt-in fixed-memory compact TT stack-based df-pn+ engine (Phase T-3/T-4).
    use_tt_engine: bool,
    /// Transposition table size in MiB when `use_tt_engine` is enabled.
    tt_mb: usize,
    /// Method A (default on): transfer certified disproof facts from
    /// the proof TT into Phase S `SharedBounds` at the proof/refine
    /// boundary. When explicitly disabled via
    /// `set_tt_disproof_transfer(false)`, no facts are exported or
    /// recorded and behavior is unchanged.
    tt_disproof_transfer: bool,
    /// Facts exported by the most recent fresh TT proof on this
    /// instance, retained so a warm (proof-pieces cache-hit) refine of
    /// the same root board can reuse them. Guarded by
    /// `tt_disproof_facts_root` (the root board's hash) so facts are
    /// never applied to a different position's refine.
    tt_disproof_facts: Vec<crate::tt_dfpn::TtDisproofFact>,
    tt_disproof_facts_root: u64,
    /// Optional override of [`TT_DISPROOF_TRANSFER_CAP`]
    /// (`None` = compiled default).
    tt_disproof_transfer_cap: Option<usize>,
    /// Whether the PV presentation cleaning (`crate::pv_clean`) runs
    /// at the end of `finish_with_mudaai`: replacing a verified mate
    /// PV that leaves surplus pieces in the attacker's hand
    /// (駒余り) with a same-length line that ends with an empty hand,
    /// when one is found. Presentation only -- verdicts, proven
    /// bounds, and `pv_minimal` are never affected.
    pv_clean: bool,
    /// Whether the PV selection (`mudaai::select_nominal_pv`) runs in
    /// `finish_with_mudaai`, between the filter/truncate cleanup and
    /// the presentation cleaning: re-deriving the presented line
    /// under the nominal (mudaai exclusion) accounting when the
    /// exclusion search resolves one within its dedicated sub-budget.
    /// Presentation only -- verdicts, proven bounds, and
    /// `pv_minimal` are never affected.
    pv_select: bool,
}

/// Independent resource cap for root fallback `build_proof_for_with_control`
/// in `populate_proof_pieces()` (Phase B-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootRebuildBudget {
    /// Maximum nodes for root fallback `build_proof_for_with_control` (`0` disables fallback).
    pub max_nodes: u64,
    /// Optional wall-clock cap in milliseconds for root fallback (`None` = solver deadline only).
    pub max_ms: Option<u64>,
}

impl Default for RootRebuildBudget {
    fn default() -> Self {
        Self {
            // Deterministic node cap (50k nodes, no wall-clock cap): preserves
            // small/medium root cache wins even in debug/slower CPUs (e.g.
            // z076 needs ~21.3k nodes) while capping deep exhaustive fallbacks
            // (z010 drops from ~31.8s / 317 MB to ~3.0s / 17 MB in release).
            max_nodes: 50_000,
            max_ms: None,
        }
    }
}

/// Per-phase wall-clock breakdown (in microseconds) and counters of
/// the most recent `DfpnSolver::solve()` call (Phase B / B-2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SolveTimings {
    pub root_pp_lookup_us: u64,
    pub proof_search_us: u64,
    pub pp_harvest_extract_us: u64,
    pub pp_harvest_verify_us: u64,
    pub pp_root_rebuild_us: u64,
    pub pp_root_verify_us: u64,
    pub pp_harvested: usize,
    pub pp_root_rebuilt: bool,
    pub pp_root_extracted_direct: bool,
    pub proof_dag_nodes: usize,
    pub proof_dag_bytes: usize,
    pub est_proofs_stored: usize,
    pub pp_root_rebuild_nodes: u64,
    pub pp_root_rebuild_calls: u64,
    pub pp_root_rebuild_memo_hits: u64,
    pub pp_root_rebuild_clone_calls: u64,
    pub pp_root_rebuild_clone_nodes: u64,
    pub pp_root_rebuild_clone_us: u64,
    pub pp_root_rebuild_movegen_us: u64,
    pub pp_root_rebuild_sfen_us: u64,
    pub pp_root_rebuild_stop: Option<StopReason>,
    pub pv_extract_us: u64,
    pub refine_andor_us: u64,
    pub mudaai_filter_us: u64,
    pub pv_clean_us: u64,
    pub total_us: u64,
    pub tt_hits: u64,
    pub tt_misses: u64,
    pub tt_stores: u64,
    pub tt_replacements: u64,
    pub tt_depth_visits: Vec<u64>,
    pub tt_est_calls: u64,
    pub tt_est_ns: u64,
    pub tt_est_calls_by_depth: Vec<u64>,
    pub tt_est_ns_by_depth: Vec<u64>,
    pub tt_pn_trace: Vec<(u64, u32, u32)>,
}

pub(crate) fn sat_add(a: u32, b: u32) -> u32 {
    a.saturating_add(b).min(INF)
}

pub(crate) fn gen_moves(board: &Board, attacker: bool) -> Vec<Move> {
    if attacker {
        checking_moves(board)
    } else {
        // Defender is in check: direct evasion generation (same set as
        // legal_moves, far cheaper to build).
        let (mut real, inters) = evasion_moves(board);
        real.extend(inters);
        real
    }
}

pub(crate) fn count_attackers_on(board: &Board, target: u8, by: Color) -> u32 {
    let mut n = 0u32;
    let mut bb = board.occ(by);
    while bb != 0 {
        let sq = bb.trailing_zeros() as u8;
        bb &= bb - 1;
        if let Some(p) = board.squares[sq as usize] {
            if piece_attacks_square(board, sq, p, target) {
                n += 1;
            }
        }
    }
    n
}

fn total_hand_pieces(board: &Board) -> u32 {
    board.hand_black.iter().copied().map(u32::from).sum::<u32>()
        + board.hand_white.iter().copied().map(u32::from).sum::<u32>()
}

/// KomoringHeights-inspired O(1) df-pn+ initial `(pn, dn)` for a newly created
/// AND node (`child_board`, defender in check after attacker move `mv`).
pub(crate) fn static_eval_and(
    parent: &Board,
    mv: Move,
    child: &Board,
    def_color: Color,
) -> (u32, u32) {
    const UNIT: u32 = 2;
    let atk_color = def_color.opp();
    let mut pn = UNIT;
    let mut dn = UNIT;
    let to = mv.to;
    let atk_sup = count_attackers_on(parent, to, atk_color) + u32::from(mv.from.is_none());
    let def_sup = count_attackers_on(parent, to, def_color);
    if def_sup >= 2 {
        pn += UNIT;
    }
    if atk_sup > def_sup {
        dn += UNIT;
    } else if let Some(cap) = parent.squares[to as usize] {
        if matches!(
            cap.kind,
            PieceKind::Gold
                | PieceKind::Silver
                | PieceKind::Tokin
                | PieceKind::PromotedLance
                | PieceKind::PromotedKnight
                | PieceKind::PromotedSilver
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            dn += UNIT;
        } else {
            pn += UNIT;
        }
    } else {
        pn += UNIT;
    }
    if let Some(ksq) = child.king_sq(def_color) {
        let kf = file_of(ksq);
        let kr = rank_of(ksq);
        let moved_pc = child.squares[to as usize];
        let mut escapes = 0u32;
        for df in -1..=1 {
            for dr in -1..=1 {
                if df == 0 && dr == 0 {
                    continue;
                }
                let Some(nsq) = make_sq(kf + df, kr + dr) else {
                    continue;
                };
                if child.squares[nsq as usize].is_some_and(|p| p.color == def_color) {
                    continue;
                }
                if moved_pc.is_some_and(|mp| piece_attacks_square(child, to, mp, nsq)) {
                    continue;
                }
                escapes += 1;
            }
        }
        if escapes <= 1 {
            dn += UNIT;
        } else if escapes >= 4 {
            pn += UNIT;
        }
        let tf = file_of(to);
        let tr = rank_of(to);
        if ((tf - kf).abs() > 1 || (tr - kr).abs() > 1)
            && (mv.from.is_none()
                || moved_pc.is_some_and(|mp| piece_attacks_square(child, to, mp, ksq)))
        {
            pn += UNIT;
        }
    }
    (pn, dn)
}

/// O(1) df-pn+ initial `(pn, dn)` for a newly created OR node (`child_board`,
/// attacker to move after defender evasion `mv`).
pub(crate) fn static_eval_or(
    parent: &Board,
    mv: Move,
    child: &Board,
    def_color: Color,
) -> (u32, u32) {
    let atk_color = def_color.opp();
    if parent.squares[mv.to as usize].is_some() {
        return (4, 2);
    }
    if mv.from == parent.king_sq(def_color) {
        let tf = file_of(mv.to);
        let tr = rank_of(mv.to);
        let mut escapes = 0u32;
        for df in -1..=1 {
            for dr in -1..=1 {
                if df == 0 && dr == 0 {
                    continue;
                }
                let Some(nsq) = make_sq(tf + df, tr + dr) else {
                    continue;
                };
                if !child.squares[nsq as usize].is_some_and(|p| p.color == def_color) {
                    escapes += 1;
                }
            }
        }
        return if escapes >= 4 {
            (4, 2)
        } else if escapes <= 1 {
            (2, 4)
        } else {
            (2, 2)
        };
    }
    let atk_sup = count_attackers_on(parent, mv.to, atk_color);
    let def_sup = count_attackers_on(parent, mv.to, def_color) + u32::from(mv.from.is_none());
    if atk_sup < def_sup {
        (4, 2)
    } else {
        (2, 4)
    }
}

/// Order attacker checking moves so tight/high-pressure checks (adjacent,
/// captures, promotions, strong drops) appear in the earliest expansion batches.
pub(crate) fn order_checking_moves(board: &Board, moves: &mut [Move]) {
    let def_color = board.turn.opp();
    let Some(ksq) = board.king_sq(def_color) else {
        return;
    };
    let kf = file_of(ksq);
    let kr = rank_of(ksq);
    moves.sort_by_cached_key(|&mv| {
        let df = (file_of(mv.to) - kf).abs();
        let dr = (rank_of(mv.to) - kr).abs();
        let dist = df.max(dr);
        let not_capture = i32::from(board.squares[mv.to as usize].is_none());
        let not_prom = i32::from(!mv.promote);
        let drop_pen = match mv.drop_kind {
            None => 0,
            Some(PieceKind::Gold | PieceKind::Silver) => 1,
            Some(PieceKind::Rook | PieceKind::Bishop) => 2,
            Some(_) => 3,
        };
        (dist > 1, not_capture, dist, not_prom, drop_pen)
    });
}

fn interposition_piece_rank(mv: Move) -> u8 {
    match mv.drop_kind {
        Some(PieceKind::Pawn) => 0,
        Some(PieceKind::Lance) => 1,
        Some(PieceKind::Knight) => 2,
        Some(PieceKind::Silver) => 3,
        Some(PieceKind::Gold) => 4,
        Some(PieceKind::Bishop) => 5,
        Some(PieceKind::Rook) => 6,
        _ => 7,
    }
}

/// Partition AND-node evasions into eager moves (`real` + one cheapest
/// representative drop per blocking square + board interpositions) and
/// redundant deferred interpositions (Phase T-2). Returns `(ordered, defer_start)`.
pub(crate) fn build_delayed_evasions(
    board: &Board,
    mut real: Vec<Move>,
    mut inter: Vec<Move>,
) -> (Vec<Move>, usize) {
    if inter.len() <= 1 {
        real.extend(inter);
        let len = real.len();
        return (real, len);
    }
    let ksq = board.king_sq(board.turn);
    inter.sort_by_cached_key(|&mv| {
        let dist = ksq.map_or(0, |k| {
            (file_of(mv.to) - file_of(k))
                .abs()
                .max((rank_of(mv.to) - rank_of(k)).abs())
        });
        (
            mv.from.is_none(), // board interpositions before drop interpositions
            dist,
            mv.to,
            interposition_piece_rank(mv),
            u8::from(!mv.promote),
        )
    });
    let mut reps = Vec::with_capacity(inter.len());
    let mut deferred = Vec::new();
    let mut seen_drop_sq = [false; 81];
    let mut seen_board_pair: Vec<(u8, u8)> = Vec::new();
    for mv in inter {
        if let Some(from) = mv.from {
            let pair = (from, mv.to);
            if seen_board_pair.contains(&pair) {
                deferred.push(mv);
            } else {
                seen_board_pair.push(pair);
                reps.push(mv);
            }
        } else if !seen_drop_sq[mv.to as usize] {
            seen_drop_sq[mv.to as usize] = true;
            reps.push(mv);
        } else {
            deferred.push(mv);
        }
    }
    real.extend(reps);
    let defer_start = real.len();
    real.extend(deferred);
    (real, defer_start)
}

/// Board-only key (squares + turn, hands excluded) for the dominance
/// index. Independent of the full Zobrist hash; only needs to be
/// consistent within this module.
fn board_key(board: &Board) -> u64 {
    let mut h = 0u64;
    for (i, sq) in board.squares.iter().enumerate() {
        if let Some(p) = sq {
            h ^= Z_SQ[p.kind.index() * 2 + (p.color == Color::White) as usize][i];
        }
    }
    if board.turn == Color::White {
        h ^= Z_TURN;
    }
    h
}

struct EstWitness {
    pv: Vec<Move>,
    upper_bound: usize,
    proof: Option<Proof>,
}

// Stage 1 prototype (design: docs/research/muse/FRONTIER_ARENA_DESIGN.md):
// not yet wired into `DfpnSolver`; exercised by its identity tests.
#[allow(dead_code)]
pub(crate) mod frontier_arena;
pub(crate) mod frontier_witness;

/// Bounded AND/OR used for initial estimation under [`Control`].
/// Returns `(pn, dn, witness, path_dependent)`. `(0, INF, Some(w))`
/// is an exact mate proof within `depth` (preserving a full [`Proof`]
/// when `keep_proof` is true); `(INF, 0, None)` is exact no-mate unless
/// `path_dependent` (a repetition leaf contributed). Any other pair
/// (or interruption via `ctl`) is a frontier estimate, clamped to EST_CLAMP.
fn estimate(
    board: &Board,
    attacker: bool,
    depth: usize,
    keep_proof: bool,
    ctl: &mut Control,
    path: &mut Vec<u64>,
    hints: &mut frontier_witness::FrontierHints,
) -> (u32, u32, Option<EstWitness>, bool) {
    if ctl.step().is_err() {
        return (1, 1, None, false);
    }
    if path.contains(&board.hash) {
        return (INF, 0, None, true);
    }
    if cfg!(feature = "research-frontier-witness")
        && depth == 0
        && hints.has_witness(board, attacker)
    {
        return (1, 1, None, false);
    }
    let moves = gen_moves(board, attacker);
    hints.generated += 1;
    if cfg!(feature = "research-frontier-witness") && depth == 0 {
        hints.remember(board, attacker, &moves);
    }
    if moves.is_empty() {
        return if attacker {
            (INF, 0, None, false)
        } else if crate::movegen::in_check(board, board.turn) {
            (
                0,
                INF,
                Some(EstWitness {
                    pv: Vec::new(),
                    upper_bound: 0,
                    proof: if keep_proof { Some(Proof::Mated) } else { None },
                }),
                false,
            )
        } else {
            (INF, 0, None, false)
        };
    }
    if depth == 0 {
        return (1, 1, None, false);
    }
    path.push(board.hash);
    let mut path_dep = false;
    let result = if attacker {
        let mut pn = INF;
        let mut dn = 0u32;
        let mut proven: Option<EstWitness> = None;
        for mv in moves {
            if ctl.stop_reason().is_some() {
                break;
            }
            let cb = board.apply(mv);
            let (cpn, cdn, cw, cpd) = estimate(&cb, false, depth - 1, keep_proof, ctl, path, hints);
            path_dep |= cpd;
            if ctl.stop_reason().is_some() {
                break;
            }
            if cpn == 0 {
                let Some(mut w) = cw else {
                    continue;
                };
                let mut line = Vec::with_capacity(1 + w.pv.len());
                line.push(mv);
                line.append(&mut w.pv);
                let proof = if keep_proof {
                    w.proof.map(|child| Proof::Attack {
                        mv,
                        child: Box::new(child),
                    })
                } else {
                    None
                };
                proven = Some(EstWitness {
                    pv: line,
                    upper_bound: 1 + w.upper_bound,
                    proof,
                });
                break;
            }
            if cpn < pn {
                pn = cpn;
            }
            dn = sat_add(dn, cdn);
        }
        if ctl.stop_reason().is_some() {
            (1, 1, None, path_dep)
        } else {
            match proven {
                Some(w) => (0, INF, Some(w), path_dep),
                None => (
                    pn.clamp(1, EST_CLAMP),
                    dn.clamp(1, EST_CLAMP),
                    None,
                    path_dep,
                ),
            }
        }
    } else {
        let mut pn = 0u32;
        let mut dn = INF;
        let mut disproven = false;
        let mut all_proven = true;
        let mut longest: Option<Vec<Move>> = None;
        let mut max_ub = 0usize;
        let mut replies: Option<Vec<(Move, Proof)>> = if keep_proof {
            Some(Vec::with_capacity(moves.len()))
        } else {
            None
        };
        for mv in moves {
            if ctl.stop_reason().is_some() {
                break;
            }
            let cb = board.apply(mv);
            let (cpn, cdn, cw, cpd) = estimate(&cb, true, depth - 1, keep_proof, ctl, path, hints);
            path_dep |= cpd;
            if ctl.stop_reason().is_some() {
                all_proven = false;
                break;
            }
            if cdn == 0 {
                disproven = true;
                all_proven = false;
                break;
            }
            if cdn < dn {
                dn = cdn;
            }
            pn = sat_add(pn, cpn);
            if cpn == 0 {
                let Some(mut w) = cw else {
                    all_proven = false;
                    continue;
                };
                let mut line = Vec::with_capacity(1 + w.pv.len());
                line.push(mv);
                line.append(&mut w.pv);
                if longest.as_ref().is_none_or(|l| line.len() > l.len()) {
                    longest = Some(line);
                }
                if 1 + w.upper_bound > max_ub {
                    max_ub = 1 + w.upper_bound;
                }
                if let Some(ref mut rep_vec) = replies {
                    if let Some(sub_proof) = w.proof.take() {
                        rep_vec.push((mv, sub_proof));
                    } else {
                        replies = None;
                    }
                }
            } else {
                all_proven = false;
            }
        }
        if ctl.stop_reason().is_some() {
            (1, 1, None, path_dep)
        } else if disproven {
            (INF, 0, None, path_dep)
        } else if all_proven {
            let witness = longest.map(|pv| EstWitness {
                pv,
                upper_bound: max_ub,
                proof: replies.map(|r| Proof::Defend { replies: r }),
            });
            (0, INF, witness, path_dep)
        } else {
            (
                pn.clamp(1, EST_CLAMP),
                dn.clamp(1, EST_CLAMP),
                None,
                path_dep,
            )
        }
    };
    path.pop();
    result
}

impl DfpnSolver {
    pub fn new(visit_budget: u64) -> DfpnSolver {
        DfpnSolver {
            nodes: Vec::new(),
            index: HashMap::new(),
            path_stamp: Vec::new(),
            tt: HashMap::new(),
            dom: HashMap::new(),
            proven_leaves: HashMap::new(),
            path: Vec::new(),
            visits: 0,
            visit_budget,
            arena_cap: 3_000_000,
            aborted: false,
            budget_aborted: false,
            budget_aborted_pre: false,
            stop: None,
            deadline: None,
            prof: std::env::var_os("RT_DFPN_PROFILE").is_some(),
            frontier: Default::default(),
            est_depth: std::env::var("RT_EST_DEPTH")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(EST_DEPTH),
            est_budget: std::env::var("RT_EST_BUDGET")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(EST_BUDGET),
            est_lazy: std::env::var("RT_EST_LAZY")
                .map(|v| v == "1" || v == "true")
                .unwrap_or(false),
            est_mode: match std::env::var("RT_EST_MODE")
                .ok()
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("static") => EstMode::Static,
                Some("adaptive") => EstMode::Adaptive,
                _ => EstMode::Legacy,
            },
            // Delayed AND-interposition expansion is the default: the
            // 50-work bench (Issue #25, configurations D/DA) solved 50/50
            // cold and warm with no verdict regressions. `RT_DELAYED_INTER=0`
            // (or `false`) restores immediate expansion of every
            // interposition.
            delayed_interpositions: std::env::var("RT_DELAYED_INTER")
                .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
                .unwrap_or(true),
            and_inter_start: HashMap::new(),
            t_estimate_ns: 0,
            t_expand_ns: 0,
            t_apply_ns: 0,
            n_estimate: 0,
            n_links: 0,
            attacker_color: Color::Black,
            solve_mode: SolveMode::Full,
            est_nodes: 0,
            est_pool: None,
            max_depth: 0,
            last_proof_ms: 0,
            hd_unshared: 0,
            hd_disproof_blocked: 0,
            hd_disproof_reused: 0,
            hd_disproof_tt_stale: 0,
            ghi_strict: std::env::var("RT_GHI_STRICT")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            strict_tt_disproof_blocked: 0,
            last_arena_root: None,
            ghi_unsafe: false,
            use_dominance: true,
            dominance_hits: 0,
            last_proven_bound: None,
            last_timings: SolveTimings::default(),
            root_rebuild_budget: RootRebuildBudget {
                max_nodes: std::env::var("RT_ROOT_REBUILD_NODES")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| RootRebuildBudget::default().max_nodes),
                max_ms: match std::env::var("RT_ROOT_REBUILD_MS") {
                    Ok(v) if v.is_empty() || v.eq_ignore_ascii_case("none") => None,
                    Ok(v) => v.parse().ok(),
                    Err(_) => RootRebuildBudget::default().max_ms,
                },
            },
            salvage_deadline_ms: SALVAGE_DEADLINE_MS,
            proof_dag: ProofDag::new(),
            keep_proofs: std::env::var("RT_KEEP_PROOFS")
                .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
                .unwrap_or(true),
            last_proof_dag: None,
            last_covering_proof_dag: None,
            minimization_policy: MinimizationPolicy::ProofDagGuided,
            disproof_seed_policy: DisproofSeedPolicy::Off,
            disproof_seed_budget: None,
            last_shortest_stats: None,
            ppt: ProofPieces::new(),
            // The certificate-verified TT engine is the default: every
            // definite verdict it reports has passed the independent
            // replay verifiers in `solve_verified`. `RT_TT_ENGINE=0`
            // (or `false`) restores the legacy engine.
            use_tt_engine: std::env::var("RT_TT_ENGINE")
                .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
                .unwrap_or(true),
            tt_mb: std::env::var("RT_TT_MB")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(DEFAULT_TT_MB)
                .max(1),
            // Method A is on by default (50-problem benchmark,
            // Issue #25 comment 7391190509); opt out with
            // `set_tt_disproof_transfer(false)`.
            tt_disproof_transfer: true,
            tt_disproof_facts: Vec::new(),
            tt_disproof_facts_root: 0,
            tt_disproof_transfer_cap: None,
            // PV presentation cleaning is on by default (komagomari
            // audit, Issue #25); opt out with `RT_PV_CLEAN=0` (or
            // `false`) or `set_pv_clean(false)`.
            pv_clean: std::env::var("RT_PV_CLEAN")
                .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
                .unwrap_or(true),
            // PV selection is on by default; opt out with
            // `RT_PV_SELECT=0` (or `false`) or `set_pv_select(false)`.
            pv_select: std::env::var("RT_PV_SELECT")
                .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
                .unwrap_or(true),
        }
    }

    pub fn proof_pieces_hits(&self) -> u64 {
        self.ppt.hits()
    }

    pub fn proof_pieces_len(&self) -> usize {
        self.ppt.len()
    }

    pub fn clear_proof_pieces(&mut self) {
        self.ppt.clear();
    }

    pub fn hd_unshared(&self) -> u64 {
        self.hd_unshared
    }

    /// GHI instrumentation (A2): how often a `dn == 0` node carrying the
    /// `history_dependent` flag was offered for reuse on another path and
    /// the stopgap refused it.
    pub fn hd_disproof_blocked(&self) -> u64 {
        self.hd_disproof_blocked
    }

    /// GHI instrumentation (A2): how often a `dn == 0` node carrying the
    /// `history_dependent` flag was actually reused on another path.
    /// Must stay zero with the stopgap enabled.
    pub fn hd_disproof_reused(&self) -> u64 {
        self.hd_disproof_reused
    }

    /// GHI instrumentation (A2): how often a `dn == 0` transposition-table
    /// value was used while the arena node for the same board was
    /// `history_dependent` with `dn == 0` (stale-flag exposure,
    /// `GHI.md` §3).
    pub fn hd_disproof_tt_stale(&self) -> u64 {
        self.hd_disproof_tt_stale
    }

    /// GHI audit (A2): does the arena disproof behind the last search
    /// reach a `history_dependent` node?
    ///
    /// Walks only the children that contribute to a `dn == 0`
    /// (disproof) value: all `dn == 0` children of an OR node, any
    /// `dn == 0` child of an AND node. This is stronger than the root
    /// flag alone: it also exposes the stale-flag residual documented in
    /// `GHI.md` §3, where a finished node keeps a value computed before
    /// one of its children became history-dependent. A definite
    /// `NoMate` must never return `true` here.
    pub fn nomate_disproof_touches_history(&self) -> bool {
        self.last_arena_root
            .is_some_and(|root| self.disproof_touches_history(root))
    }

    /// Reachability core of [`Self::nomate_disproof_touches_history`],
    /// rooted at an explicit arena index so strict mode can gate the
    /// live root before `last_arena_root` is finalised.
    fn disproof_touches_history(&self, root: usize) -> bool {
        let Some(root_node) = self.nodes.get(root) else {
            return false;
        };
        if root_node.dn != 0 {
            return false;
        }
        let mut stack = vec![root];
        let mut seen = std::collections::HashSet::new();
        while let Some(i) = stack.pop() {
            if !seen.insert(i) {
                continue;
            }
            let node = &self.nodes[i];
            if node.history_dependent {
                return true;
            }
            if let NodeState::Expanded { children, .. } = &node.state {
                for &(_, c) in children {
                    if self.nodes[c].dn == 0 {
                        stack.push(c);
                    }
                }
            }
        }
        false
    }

    /// Enable strict GHI path-dependence separation (`RT_GHI_STRICT`).
    /// Off by default; affects the legacy engine only.
    pub fn set_ghi_strict(&mut self, on: bool) {
        self.ghi_strict = on;
    }

    pub fn ghi_strict(&self) -> bool {
        self.ghi_strict
    }

    /// Strict-mode instrumentation: how many `dn == 0` transposition-table
    /// entries were refused because a disproof may depend on another path.
    pub fn strict_tt_disproof_blocked(&self) -> u64 {
        self.strict_tt_disproof_blocked
    }

    pub fn set_ghi_unsafe_for_testing(&mut self, on: bool) {
        self.ghi_unsafe = on;
    }

    /// Enable or disable disproof-direction hand-dominance pruning.
    pub fn set_use_dominance(&mut self, on: bool) {
        self.use_dominance = on;
    }

    pub fn dominance_hits(&self) -> u64 {
        self.dominance_hits
    }

    /// Configure the initial estimation (depth in plies, node
    /// budget per estimation, lazy = estimate on first visit
    /// instead of at child creation).
    pub fn set_est_config(&mut self, depth: usize, budget: u64, lazy: bool) {
        self.est_depth = depth;
        self.est_budget = budget;
        self.est_lazy = lazy;
    }

    pub fn set_est_mode(&mut self, mode: EstMode) {
        self.est_mode = mode;
    }

    pub fn est_mode(&self) -> EstMode {
        self.est_mode
    }

    pub fn set_delayed_interpositions(&mut self, on: bool) {
        self.delayed_interpositions = on;
    }

    pub fn delayed_interpositions(&self) -> bool {
        self.delayed_interpositions
    }

    pub fn set_use_tt_engine(&mut self, on: bool) {
        self.use_tt_engine = on;
    }

    pub fn use_tt_engine(&self) -> bool {
        self.use_tt_engine
    }

    pub fn set_tt_mb(&mut self, mb: usize) {
        self.tt_mb = mb.max(1);
    }

    pub fn tt_mb(&self) -> usize {
        self.tt_mb
    }

    pub fn set_proof_only(&mut self, on: bool) {
        self.solve_mode = if on {
            SolveMode::ProofOnly
        } else {
            SolveMode::Full
        };
    }

    pub fn set_solve_mode(&mut self, mode: SolveMode) {
        self.solve_mode = mode;
    }

    pub fn solve_mode(&self) -> SolveMode {
        self.solve_mode
    }

    pub fn estimate_movegen_counts(&self) -> (u64, u64) {
        (self.frontier.generated, self.frontier.hits)
    }

    pub fn est_nodes(&self) -> u64 {
        self.est_nodes
    }

    pub fn max_depth(&self) -> usize {
        self.max_depth
    }

    pub fn last_proof_ms(&self) -> u128 {
        self.last_proof_ms
    }

    pub fn last_proven_upper_bound(&self) -> Option<usize> {
        self.last_proven_bound
    }

    pub fn last_timings(&self) -> &SolveTimings {
        &self.last_timings
    }

    pub fn set_root_rebuild_budget(&mut self, budget: RootRebuildBudget) {
        self.root_rebuild_budget = budget;
    }

    pub fn root_rebuild_budget(&self) -> RootRebuildBudget {
        self.root_rebuild_budget
    }

    /// Override the wall-clock cap (ms) for the post-deadline salvage step
    /// (`SALVAGE_DEADLINE_MS` by default). Tests use `0` to make the salvage
    /// deterministically exceed its cap and return `Unknown`.
    pub fn set_salvage_deadline_ms(&mut self, ms: u64) {
        self.salvage_deadline_ms = ms;
    }

    pub fn set_keep_proofs(&mut self, on: bool) {
        self.keep_proofs = on;
    }

    pub fn keep_proofs(&self) -> bool {
        self.keep_proofs
    }

    /// Independently strictly verified `ProofDag` for the exact board
    /// of the last `solve()` (`check_proof_dag_for(board, dag, attacker)`).
    pub fn last_proof_dag(&self) -> Option<&Arc<ProofDag>> {
        self.last_proof_dag.as_ref()
    }

    /// Verified covering `ProofDag` from the last `solve()` (equal to
    /// `last_proof_dag` when strict, or the covering DAG reused across
    /// hand dominance on cache hits).
    pub fn last_covering_proof_dag(&self) -> Option<&Arc<ProofDag>> {
        self.last_covering_proof_dag.as_ref()
    }

    pub fn set_arena_cap(&mut self, cap: usize) {
        self.arena_cap = cap;
    }

    pub fn set_visit_budget(&mut self, budget: u64) {
        self.visit_budget = budget;
    }

    pub fn set_minimization_policy(&mut self, policy: MinimizationPolicy) {
        self.minimization_policy = policy;
    }

    pub fn minimization_policy(&self) -> MinimizationPolicy {
        self.minimization_policy
    }

    /// Select how unbounded disproofs are seeded into Phase S
    /// minimization. `CertifiedAcyclic` certifies subgraphs of the
    /// *legacy* engine's arena; the verified TT engine has no such
    /// arena, so seeding is a no-op there and `seeded_disproofs`
    /// stays 0. Benchmark seeding with `RT_TT_ENGINE=0`.
    pub fn set_disproof_seed_policy(&mut self, policy: DisproofSeedPolicy) {
        self.disproof_seed_policy = policy;
    }

    pub fn disproof_seed_policy(&self) -> DisproofSeedPolicy {
        self.disproof_seed_policy
    }

    pub fn set_disproof_seed_budget(&mut self, budget: Option<u64>) {
        self.disproof_seed_budget = budget;
    }

    /// Method A: enable transferring certified disproof facts from
    /// the proof TT into Phase S minimization (see
    /// [`TT_DISPROOF_TRANSFER_CAP`]). Default on; passing `false`
    /// restores behavior identical to the unmodified solver.
    pub fn set_tt_disproof_transfer(&mut self, on: bool) {
        self.tt_disproof_transfer = on;
    }

    pub fn tt_disproof_transfer(&self) -> bool {
        self.tt_disproof_transfer
    }

    /// Override the transfer cap (number of retained facts, `amount`
    /// descending). `None` restores the compiled default
    /// [`TT_DISPROOF_TRANSFER_CAP`].
    pub fn set_tt_disproof_transfer_cap(&mut self, cap: Option<usize>) {
        self.tt_disproof_transfer_cap = cap;
    }

    /// Enable/disable the PV presentation cleaning (駒余り removal)
    /// applied at the end of `finish_with_mudaai`. On by default;
    /// `RT_PV_CLEAN=0` at construction has the same effect.
    pub fn set_pv_clean(&mut self, on: bool) {
        self.pv_clean = on;
    }

    pub fn pv_clean(&self) -> bool {
        self.pv_clean
    }

    /// Enable/disable the PV selection (nominal-accounting
    /// re-derivation) applied inside `finish_with_mudaai`. On by
    /// default; `RT_PV_SELECT=0` at construction has the same effect.
    pub fn set_pv_select(&mut self, on: bool) {
        self.pv_select = on;
    }

    pub fn pv_select(&self) -> bool {
        self.pv_select
    }

    /// Dedicated sub-deadline for the PV selection step inside
    /// `finish_with_mudaai`: the solve deadline minus the cleaning
    /// reserve computed by [`selection_budget`] -- half of the time
    /// remaining when the step starts, capped at
    /// [`SELECTION_CLEAN_RESERVE_MS`]. The reserve keeps the steps
    /// that follow selection (the 駒余り presentation cleaning)
    /// funded, so selection can never starve them of budget
    /// (PR #165 review: with the full shared deadline, selection
    /// consumed the whole finish budget on z019 / z045 and the
    /// cleaning's bounded search had no time left, regressing the
    /// clean-PV guarantee). The cap keeps long finishes from
    /// reserving far more than the cleaning can use: z070's
    /// selection needs ~82 s, which half of its ~118 s finish
    /// remainder could not cover. With no solver deadline, the
    /// selection is bounded by its node budget alone.
    fn selection_deadline(&self) -> Option<Instant> {
        self.deadline.map(|d| {
            let now = Instant::now();
            let remaining = d.saturating_duration_since(now);
            now + selection_budget(remaining)
        })
    }

    /// Deadline for the minimization stage of `refine_mate`: the
    /// solve deadline pulled back by [`finish_reserve`], so the
    /// finish steps (filtering, PV selection, 駒余り cleaning)
    /// keep a guaranteed share of the budget instead of whatever
    /// the minimization happened to leave. Before this, a
    /// minimization that ran to the deadline left the selection
    /// 2-3 ms (z182 / z038), so the selection never actually ran.
    fn refine_deadline(&self) -> Option<Instant> {
        self.deadline.map(|d| {
            let remaining = d.saturating_duration_since(Instant::now());
            d - finish_reserve(remaining)
        })
    }

    /// Number of disproof facts currently retained for transfer
    /// (0 until a fresh TT proof runs with the transfer enabled).
    pub fn tt_disproof_facts_len(&self) -> usize {
        self.tt_disproof_facts.len()
    }

    pub fn last_shortest_stats(&self) -> Option<&ShortestStats> {
        self.last_shortest_stats.as_ref()
    }

    /// Cooperative cancellation, same contract as `Solver`: aborting
    /// yields `Unknown`, never a false verdict.
    pub fn set_cancellation(&mut self, stop: Option<Arc<AtomicBool>>, deadline: Option<Instant>) {
        self.stop = stop;
        self.deadline = deadline;
    }

    fn cancelled(&self) -> bool {
        if let Some(s) = &self.stop {
            if s.load(Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(d) = self.deadline {
            if Instant::now() >= d {
                return true;
            }
        }
        false
    }

    pub fn solve(&mut self, board: &Board) -> DfpnResult {
        self.solve_impl(board, None)
    }

    /// [`DfpnSolver::solve`] bound to a shared [`Control`].
    ///
    /// The raw search keeps its own `visit_budget` cap as in [`DfpnSolver::solve`],
    /// and its executed nodes are charged into `shared` before certification.
    /// Every post-search certificate pass — proof-DAG extraction, strict
    /// covering verification, disproof-certificate extraction and its
    /// re-verification — then consumes `shared` directly, so the certificate
    /// work is billed as executed nodes against the caller's budget and an
    /// exhausted budget downgrades the verdict to `Unknown` instead of the
    /// certificate pass running unbudgeted (PR #229 fix4 item 1: tie Stage 7's
    /// certificate extraction/verification to the common budget and charge the
    /// control's actual consumption; never clamp reported usage after the fact).
    ///
    /// Scope note (PR #229 fix5 item 1): the shared control covers every
    /// path of the solve — the root ProofPieces cache lookup and its
    /// exact-DAG recovery (child controls capped at the shared remaining
    /// budget, consumption absorbed back into `shared`), the legacy
    /// engine's raw exploration (visit budget capped to the shared
    /// remaining budget, with executed visits and estimation steps
    /// billed to `shared`), the TT engine's raw search (visit budget
    /// capped to the shared remaining budget before `solve_raw`,
    /// executed visits billed before certification), and every
    /// certificate pass as in fix4. A shared budget that is exhausted,
    /// stopped, or past its deadline downgrades each path to `Unknown`
    /// instead of reporting an unbudgeted definite verdict. The legacy
    /// engine's subsequent `refine_mate` minimization still keeps its
    /// own internally bounded controls, as in [`DfpnSolver::solve`].
    pub fn solve_controlled(&mut self, board: &Board, shared: &mut Control) -> DfpnResult {
        self.solve_impl(board, Some(shared))
    }

    fn solve_impl(&mut self, board: &Board, shared: Option<&mut Control>) -> DfpnResult {
        let t_total = Instant::now();
        let res = self.solve_inner(board, shared);
        self.last_timings.total_us = t_total.elapsed().as_micros() as u64;
        let (final_dag_nodes, final_dag_bytes) = match (
            self.last_proof_dag.as_ref(),
            self.last_covering_proof_dag.as_ref(),
        ) {
            (Some(exact), Some(cov)) if Arc::ptr_eq(exact, cov) => {
                (exact.len(), exact.estimated_bytes())
            }
            (Some(exact), Some(cov)) => (
                exact.len() + cov.len(),
                exact.estimated_bytes() + cov.estimated_bytes(),
            ),
            (Some(d), None) | (None, Some(d)) => (d.len(), d.estimated_bytes()),
            (None, None) => (0, 0),
        };
        self.last_timings.proof_dag_nodes = self.proof_dag.len() + final_dag_nodes;
        self.last_timings.proof_dag_bytes = self.proof_dag.estimated_bytes() + final_dag_bytes;
        res
    }

    fn solve_inner(&mut self, board: &Board, mut shared: Option<&mut Control>) -> DfpnResult {
        // A solver instance may be reused for another position: reset
        // all per-search state first. (Before this reset, a second
        // `solve` appended a new root but searched from index 0 --
        // the previous position's root -- and could return the
        // previous position's verdict. Review P0-4, 2026-12-01.)
        // Configuration (visit budget, arena cap, cancellation) is
        // deliberately preserved.
        self.nodes.clear();
        self.index.clear();
        self.path_stamp.fill(0);
        self.tt.clear();
        self.dom.clear();
        self.proven_leaves.clear();
        self.and_inter_start.clear();
        self.proof_dag = ProofDag::new();
        self.last_proof_dag = None;
        self.last_covering_proof_dag = None;
        self.last_shortest_stats = None;
        self.path.clear();
        self.visits = 0;
        self.frontier = Default::default();
        self.est_nodes = 0;
        self.max_depth = 0;
        self.hd_unshared = 0;
        self.hd_disproof_blocked = 0;
        self.hd_disproof_reused = 0;
        self.hd_disproof_tt_stale = 0;
        self.strict_tt_disproof_blocked = 0;
        self.last_arena_root = None;
        self.dominance_hits = 0;
        self.aborted = false;
        self.budget_aborted = false;
        self.budget_aborted_pre = false;
        self.last_proof_ms = 0;
        self.last_proven_bound = None;
        self.last_timings = SolveTimings::default();
        self.t_estimate_ns = 0;
        self.t_expand_ns = 0;
        self.t_apply_ns = 0;
        self.n_estimate = 0;
        self.n_links = 0;
        // The attacker is the side to move at the root; dominance
        // compares hands by this role (review round 2, P1-1).
        self.attacker_color = board.turn;
        // Proof-pieces reuse: a stored proof DAG whose used
        // attacker pieces are covered by the current hand, against
        // a defender hand no larger than at proof time, yields a
        // mating line and current-board upper bound for this position.
        {
            let t_root_pp = Instant::now();
            // PR #229 fix5 item 1: under `solve_controlled`, the root
            // lookup runs as a child of the shared control, capped at
            // min(shared remaining, visit_budget.min(500_000)), and its
            // actual consumption is absorbed back into `shared`; a
            // cache hit is only reported as a definite verdict when the
            // covering verification completed inside that budget. The
            // legacy `solve` path (shared = None) keeps the independent
            // control, unchanged.
            let mut root_ctl = match shared.as_deref() {
                Some(sh) => sh.sub_budget(self.visit_budget.min(500_000)),
                None => Control::new(
                    self.stop.as_deref(),
                    self.deadline,
                    Some(self.visit_budget.min(500_000)),
                ),
            };
            let lookup = self
                .ppt
                .lookup_dag_controlled(board, self.attacker_color, &mut root_ctl);
            if let Some(sh) = shared.as_deref_mut() {
                sh.absorb_child(&root_ctl);
            }
            match lookup {
                Ok(Some((vp, dag))) if verify_pv(board, &vp.pv) => {
                    // fix5 item 1: the covering verification above ran
                    // (and was billed) under the shared child control;
                    // report the hit's definite verdict only when that
                    // child completed and the shared control is still
                    // alive. A stopped/exhausted shared budget downgrades
                    // the cache hit to `Unknown` here.
                    if let Some(sh) = shared.as_deref_mut() {
                        if root_ctl.stop_reason().is_some() || sh.check_now().is_err() {
                            self.last_timings.root_pp_lookup_us =
                                t_root_pp.elapsed().as_micros() as u64;
                            self.aborted = sh.is_aborted_externally();
                            return DfpnResult::Unknown {
                                visits: 0,
                                nodes: 0,
                            };
                        }
                    }
                    self.last_proof_ms = 0;
                    self.last_proven_bound = Some(vp.upper_bound);
                    self.last_covering_proof_dag = Some(Arc::clone(&dag));
                    if self.solve_mode == SolveMode::ProofOnly {
                        self.last_timings.root_pp_lookup_us =
                            t_root_pp.elapsed().as_micros() as u64;
                        return DfpnResult::Mate {
                            pv: vp.pv,
                            visits: 0,
                            nodes: 0,
                            pv_minimal: false,
                        };
                    }
                    // Exact-DAG recovery gets its own step budget,
                    // separate from the lookup's (Issue #65: sharing one
                    // budget made this strict check run out of steps on
                    // large DAGs and silently degrade the cache hit to
                    // a proof-less refinement). PR #229 fix5 item 1:
                    // under `solve_controlled` that separate budget is a
                    // second child of the shared control, created after
                    // the lookup's consumption was absorbed, so the
                    // lookup and the exact recovery each see the current
                    // remainder and neither cap exceeds it; both
                    // consumptions are absorbed back into `shared`, and
                    // a budget stop of the shared child downgrades the
                    // hit to `Unknown` instead of an unbudgeted
                    // definite verdict. The legacy `solve` path
                    // (shared = None) keeps its independent control and
                    // its Issue #65 degrade-to-refinement behaviour.
                    let mut exact_ctl = match shared.as_deref() {
                        Some(sh) => sh.sub_budget(self.visit_budget.min(500_000)),
                        None => Control::new(
                            self.stop.as_deref(),
                            self.deadline,
                            Some(self.visit_budget.min(500_000)),
                        ),
                    };
                    let exact_dag = match self.recover_exact_dag_controlled(
                        board,
                        &dag,
                        &mut exact_ctl,
                        shared.is_some(),
                    ) {
                        Ok(d) => d,
                        Err(_) => {
                            self.last_timings.root_pp_lookup_us =
                                t_root_pp.elapsed().as_micros() as u64;
                            self.aborted = exact_ctl.is_aborted_externally();
                            if let Some(sh) = shared.as_deref_mut() {
                                sh.absorb_child(&exact_ctl);
                            }
                            return DfpnResult::Unknown {
                                visits: 0,
                                nodes: 0,
                            };
                        }
                    };
                    if let Some(sh) = shared.as_deref_mut() {
                        sh.absorb_child(&exact_ctl);
                    }
                    self.last_proof_dag = exact_dag;
                    self.last_timings.root_pp_lookup_us = t_root_pp.elapsed().as_micros() as u64;
                    if self.solve_mode == SolveMode::ProofDagOnly {
                        if self.last_proof_dag.is_none() {
                            return DfpnResult::Unknown {
                                visits: 0,
                                nodes: 0,
                            };
                        }
                        return DfpnResult::Mate {
                            pv: vp.pv,
                            visits: 0,
                            nodes: 0,
                            pv_minimal: false,
                        };
                    }
                    return self.refine_mate(
                        board,
                        vp.pv,
                        ProvenBound::Known(vp.upper_bound),
                        0,
                        0,
                        shared,
                    );
                }
                Err(StopReason::Cancelled | StopReason::Deadline) => {
                    self.last_timings.root_pp_lookup_us = t_root_pp.elapsed().as_micros() as u64;
                    self.aborted = true;
                    self.last_proof_ms = 0;
                    return DfpnResult::Unknown {
                        visits: 0,
                        nodes: 0,
                    };
                }
                _ => {
                    self.last_timings.root_pp_lookup_us = t_root_pp.elapsed().as_micros() as u64;
                }
            }
        }
        if self.use_tt_engine {
            return self.solve_inner_tt(board, shared);
        }
        // PR #229 fix6 item 1 (legacy raw search): under
        // `solve_controlled`, cap the raw search's visit budget to the
        // shared control's remaining budget before exploring, and bill
        // the executed visits plus the estimation consumption to
        // `shared` afterwards; an exhausted/stopped shared budget
        // downgrades the verdict to `Unknown` before any certificate
        // pass runs. The cap is temporary — the solver's configured
        // `visit_budget` is restored right after the raw search so the
        // post-certificate passes and later reuses of the instance keep
        // their own budgets. The legacy `solve` (shared = None) is
        // unchanged.
        let saved_visit_budget = self.visit_budget;
        // fix6 item 1: under a *finite* shared budget, df-pn visits and
        // estimation searches share one combined allowance of size
        // `legacy_budget` (the shared remainder, capped by the solver's
        // own visit budget). The df-pn `visit_budget` is set to that
        // full allowance and is *not* shrunk by estimation (fix5 did,
        // which let an estimation-shrunk cap mislabel a non-budget
        // abort as a visit-budget abort and under-count). Instead
        // `run_estimate_with` recomputes the remaining allowance
        // `legacy_budget - visits - est_nodes` before each estimate
        // call, so an estimate already respects the visits executed
        // before it. An unlimited shared control (no node budget) and
        // the legacy `solve` (shared = None) keep the uncapped
        // estimation of today.
        let (legacy_budget, est_pool) = match shared.as_deref() {
            Some(sh) => match sh.remaining_budget() {
                Some(rem) => {
                    let cap = saved_visit_budget.min(rem);
                    (cap, Some(cap))
                }
                None => (saved_visit_budget, None),
            },
            None => (saved_visit_budget, None),
        };
        self.visit_budget = legacy_budget;
        self.est_pool = est_pool;
        let root = self.nodes.len();
        self.nodes.push(Node {
            board: board.clone(),
            attacker: true,
            pn: 1,
            dn: 1,
            state: NodeState::Unexpanded,
            history_dependent: false,
            estimated: false,
        });
        self.index.insert(board.hash, root);
        self.last_arena_root = Some(root);
        let t0 = Instant::now();
        self.dfpn(root, INF, INF);
        // fix6 item 1: only a visit-budget abort rejected the current
        // (already-counted) visit probe, so only then is the billable
        // visit count `visits - 1`. Any other abort (arena cap,
        // external cancellation, deadline, or a clean completion) bills
        // the full `visits`, so estimation-shrunk caps can no longer
        // mislabel a non-budget abort and under-count actual work.
        let legacy_executed = if self.budget_aborted_pre {
            self.visits
        } else if self.budget_aborted {
            self.visits - 1
        } else {
            self.visits
        };
        self.visit_budget = saved_visit_budget;
        self.est_pool = None;
        let legacy_est = self.est_nodes;
        let t_proof = t0.elapsed();
        let visits = self.visits;
        let nodes = self.nodes.len();
        if std::env::var_os("RT_DFPN_TIMING").is_some() {
            eprintln!(
                "timing: proof={:.3}s (visits={visits}, nodes={nodes})",
                t_proof.as_secs_f64()
            );
        }
        if self.prof {
            let est = self.t_estimate_ns as f64 / 1e9;
            let exp = self.t_expand_ns as f64 / 1e9;
            let app = self.t_apply_ns as f64 / 1e9;
            let rest = t_proof.as_secs_f64() - est - exp - app;
            eprintln!(
                "profile: proof={:.2}s estimate={:.2}s ({} calls) expand_gen={:.2}s apply={:.2}s rest={:.2}s links={}",
                t_proof.as_secs_f64(), est, self.n_estimate, exp, app, rest, self.n_links
            );
        }
        self.last_proof_ms = t_proof.as_millis();
        self.last_timings.proof_search_us = t_proof.as_micros() as u64;
        // fix5 item 1: bill the legacy raw search's executed visits and
        // estimation steps to the shared control; a budget that this
        // charge exhausts (or an already stopped/deadline shared
        // control) downgrades to `Unknown` before any verdict is read.
        if let Some(sh) = shared.as_deref_mut() {
            sh.charge_nodes(legacy_executed + legacy_est);
            if sh.check_now().is_err() {
                self.aborted = sh.is_aborted_externally();
                return DfpnResult::Unknown { visits, nodes };
            }
        }
        if self.aborted {
            return DfpnResult::Unknown { visits, nodes };
        }
        let root_pn = self.nodes[root].pn;
        let root_dn = self.nodes[root].dn;
        let root_disproof_path_dependent = if self.ghi_strict {
            // Strict path-dependence separation (A3): a clean root flag
            // is not enough. The whole `dn == 0` disproof subgraph must
            // be history-free; a stale child flag left behind after a
            // finished aggregation then downgrades instead of leaking.
            self.disproof_touches_history(root)
        } else {
            self.nodes[root].history_dependent
        };
        if root_disproof_path_dependent && root_dn == 0 && !self.ghi_unsafe {
            // GHI stopgap (Phase 0-B): a *disproof* whose value
            // depended on path history is not reported. The
            // dependence flows through repetition leaves (pn = INF,
            // dn = 0): an AND node's dn is the minimum over its
            // children, so one path-dependent "escape by repetition"
            // can fabricate a no-mate verdict for a different path.
            // A *proof* cannot be fabricated that way -- a repetition
            // leaf never helps an AND node reach pn = 0 -- and both
            // modes below verify the mating line itself, which is a
            // path-independent fact. (Blanket "root HD => Unknown"
            // was tried first and rejected: ordinary mating positions
            // such as z076 naturally grow repetition leaves in their
            // graph and all turned Unknown.) This is a safety net,
            // not a soundness proof -- see GHI.md.
            return DfpnResult::Unknown { visits, nodes };
        }
        if self.solve_mode == SolveMode::ProofOnly {
            // LONG_MATE_ROADMAP Phase 1: verdict and raw df-pn line
            // only -- no ProofDag extraction/caching, no minimal-length
            // confirmation, no mudaai filtering. Proof ability is
            // measured on its own. Still extract and record
            // `last_proven_bound` explicitly.
            return match (root_pn, root_dn) {
                (0, _) => {
                    let t_pv = Instant::now();
                    let stop_arc = self.stop.clone();
                    // PR #229 fix6 item-3: the post-proof extraction is bounded by
                    // the shared control's remaining budget, not an
                    // unlimited sub-budget; otherwise the raw cap could
                    // be spent and the extraction would still work past
                    // the shared budget. The absorbed child keeps the
                    // caller's accounting exact.
                    let remaining = shared
                        .as_deref()
                        .and_then(|sh| sh.remaining_budget())
                        .unwrap_or(u64::MAX);
                    let mut post_ctl = match shared.as_deref() {
                        Some(sh) => sh.sub_budget(remaining),
                        None => Control::new(stop_arc.as_deref(), self.deadline, None),
                    };
                    let pv = match self.extract_pv(root, &mut post_ctl) {
                        Ok(Some(pv)) if verify_pv(board, &pv) => pv,
                        _ => {
                            self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                            if let Some(sh) = shared.as_deref_mut() {
                                sh.absorb_child(&post_ctl);
                            }
                            return DfpnResult::Unknown { visits, nodes };
                        }
                    };
                    let Ok(bound) = self.proven_upper_bound(root, &mut post_ctl) else {
                        self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                        if let Some(sh) = shared.as_deref_mut() {
                            sh.absorb_child(&post_ctl);
                        }
                        return DfpnResult::Unknown { visits, nodes };
                    };
                    self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                    if let Some(sh) = shared.as_deref_mut() {
                        sh.absorb_child(&post_ctl);
                    }
                    self.last_proven_bound = match bound {
                        ProvenBound::Known(ub) => Some(ub),
                        ProvenBound::Unknown => None,
                    };
                    DfpnResult::Mate {
                        pv,
                        visits,
                        nodes,
                        pv_minimal: false,
                    }
                }
                (_, 0) => DfpnResult::NoMate { visits, nodes },
                _ => DfpnResult::Unknown { visits, nodes },
            };
        }
        if root_pn == 0 {
            self.populate_proof_pieces(shared.as_deref_mut());
            let t_pv = Instant::now();
            let stop_arc = self.stop.clone();
            // PR #229 fix4: the legacy engine's fresh-proof extraction
            // runs on the caller's shared control as an unlimited
            // sub-budget, absorbed back at every exit.
            let mut post_ctl = match shared.as_deref() {
                Some(sh) => sh.sub_budget(u64::MAX),
                None => Control::new(stop_arc.as_deref(), self.deadline, None),
            };
            let pv = match self.extract_pv(root, &mut post_ctl) {
                Ok(Some(pv)) if verify_pv(board, &pv) => pv,
                _ => {
                    self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                    if let Some(sh) = shared.as_deref_mut() {
                        sh.absorb_child(&post_ctl);
                    }
                    return DfpnResult::Unknown { visits, nodes };
                }
            };
            let Ok(bound) = self.proven_upper_bound(root, &mut post_ctl) else {
                self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                if let Some(sh) = shared.as_deref_mut() {
                    sh.absorb_child(&post_ctl);
                }
                return DfpnResult::Unknown { visits, nodes };
            };
            self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
            if let Some(sh) = shared.as_deref_mut() {
                sh.absorb_child(&post_ctl);
            }
            self.last_proven_bound = match bound {
                ProvenBound::Known(ub) => Some(ub),
                ProvenBound::Unknown => None,
            };
            if self.solve_mode == SolveMode::ProofDagOnly {
                if self.last_proof_dag.is_none() {
                    return DfpnResult::Unknown { visits, nodes };
                }
                return DfpnResult::Mate {
                    pv,
                    visits,
                    nodes,
                    pv_minimal: false,
                };
            }
            self.refine_mate(board, pv, bound, visits, nodes, shared)
        } else if root_dn == 0 {
            DfpnResult::NoMate { visits, nodes }
        } else {
            DfpnResult::Unknown { visits, nodes }
        }
    }

    /// Exact-DAG recovery for a warm root cache hit: re-verify the
    /// covering DAG strictly under `exact_ctl`, specializing it for the
    /// current defender hand first when the strict check fails.
    ///
    /// Stop mapping (PR #229 fix5 item 1): `Cancelled`/`Deadline` always
    /// propagate as `Err` (the caller reports `Unknown`). Under
    /// `solve_controlled` (`budget_stop_fatal = true`) a local
    /// budget/memory stop of the shared child also propagates as `Err`:
    /// the shared budget ran out mid-verification, so no definite
    /// verdict may be reported from this cache hit. In the legacy
    /// `solve` path (`budget_stop_fatal = false`) a budget stop keeps
    /// the Issue #65 behaviour — the exact DAG is dropped (`Ok(None)`)
    /// and the hit degrades to the refinement path instead.
    fn recover_exact_dag_controlled(
        &self,
        board: &Board,
        covering: &Arc<ProofDag>,
        exact_ctl: &mut Control,
        budget_stop_fatal: bool,
    ) -> Result<Option<Arc<ProofDag>>, StopReason> {
        let fatal = |e: StopReason| -> bool {
            budget_stop_fatal || matches!(e, StopReason::Cancelled | StopReason::Deadline)
        };
        match check_proof_dag_for_controlled(board, covering, self.attacker_color, exact_ctl) {
            Ok(true) => Ok(Some(Arc::clone(covering))),
            Ok(false) => match specialize_proof_dag_for_controlled(
                board,
                covering,
                self.attacker_color,
                exact_ctl,
            ) {
                Ok(Some(spec)) => {
                    match check_proof_dag_for_controlled(
                        board,
                        &spec,
                        self.attacker_color,
                        exact_ctl,
                    ) {
                        Ok(true) => Ok(Some(Arc::new(spec))),
                        Ok(false) => Ok(None),
                        Err(e) if fatal(e) => Err(e),
                        Err(_) => Ok(None),
                    }
                }
                Ok(None) => Ok(None),
                Err(e) if fatal(e) => Err(e),
                Err(_) => Ok(None),
            },
            Err(e) if fatal(e) => Err(e),
            Err(_) => Ok(None),
        }
    }

    /// Executed visits of a `TtSolver` raw search: `search_node`
    /// increments `visits` before the `visits > visit_budget` check, so
    /// a search that aborted on its own visit budget reports one
    /// rejected over-budget probe; drop it (TT-engine counterpart of
    /// `sakui::executed_nodes_from_step_control`).
    fn tt_executed_visits(visits: u64, visit_budget: u64) -> u64 {
        if visits > visit_budget {
            visits - 1
        } else {
            visits
        }
    }

    fn solve_inner_tt(&mut self, board: &Board, mut shared: Option<&mut Control>) -> DfpnResult {
        use crate::tt_dfpn::{verify_disproof_certificate, TtSolver, TtVerifiedVerdict};

        let mut engine = TtSolver::new(self.tt_mb);
        // PR #229 fix5 item 1 (TT raw search): under `solve_controlled`,
        // cap the raw engine's visit budget to the shared control's
        // remaining budget so the raw search cannot execute more nodes
        // than the caller has left; the executed visits are then billed
        // to `shared` before certification (fix4 contract below,
        // unchanged). The legacy `solve` (shared = None) keeps the
        // solver-wide `visit_budget` cap.
        let raw_budget = match shared.as_deref() {
            Some(sh) => self
                .visit_budget
                .min(sh.remaining_budget().unwrap_or(self.visit_budget)),
            None => self.visit_budget,
        };
        engine.configure(
            self.use_dominance,
            self.delayed_interpositions,
            raw_budget,
            self.stop.clone(),
            self.deadline,
        );
        // Verified boundary: definite verdicts are only accepted together
        // with a certificate that passed an independent replay-based
        // verifier inside `solve_verified`. The disproof certificate is
        // additionally re-verified here before it may become a
        // user-facing `NoMate`. Anything uncertified downgrades to
        // `Unknown`.
        //
        // PR #229 fix4: with a shared control (`solve_controlled`), the
        // raw search's executed nodes are billed to it first, and every
        // post-search certificate pass -- `certify_raw` (proof-DAG /
        // disproof-certificate extraction plus verification), the
        // disproof re-verification, the strict proof re-verification
        // fallback, and the PPT insert -- runs on the shared control
        // (fresh unlimited controls in the legacy `solve` path), so
        // budget exhaustion downgrades the verdict to `Unknown` instead
        // of the certificate work running unbudgeted.
        let raw = engine.solve_raw(board);
        let raw_executed = Self::tt_executed_visits(raw.visits, raw_budget);
        let vstats = match shared.as_deref_mut() {
            Some(sh) => {
                sh.charge_nodes(raw_executed);
                if sh.check_now().is_err() {
                    self.aborted = sh.is_aborted_externally();
                    return DfpnResult::Unknown {
                        visits: 0,
                        nodes: 0,
                    };
                }
                let Ok(v) = engine.certify_raw(board, raw, sh) else {
                    self.aborted = sh.is_aborted_externally();
                    return DfpnResult::Unknown {
                        visits: 0,
                        nodes: 0,
                    };
                };
                v
            }
            None => {
                let stop_arc0 = self.stop.clone();
                let mut solve_ctl = Control::new(stop_arc0.as_deref(), self.deadline, None);
                let Ok(v) = engine.certify_raw(board, raw, &mut solve_ctl) else {
                    self.aborted = solve_ctl.is_aborted_externally();
                    return DfpnResult::Unknown {
                        visits: 0,
                        nodes: 0,
                    };
                };
                v
            }
        };
        let stats = vstats.raw;
        self.last_timings.tt_hits = stats.tt_hits;
        self.last_timings.tt_misses = stats.tt_misses;
        self.last_timings.tt_stores = stats.tt_stores;
        self.last_timings.tt_replacements = stats.tt_replacements;
        self.last_timings.tt_depth_visits = stats.depth_visits.clone();
        self.last_timings.tt_est_calls = stats.est_calls;
        self.last_timings.tt_est_ns = stats.est_ns;
        self.last_timings.tt_est_calls_by_depth = stats.est_calls_by_depth.clone();
        self.last_timings.tt_est_ns_by_depth = stats.est_ns_by_depth.clone();
        self.last_timings.tt_pn_trace = stats.pn_trace.clone();
        self.last_proof_ms = stats.proof_ms;
        self.last_timings.proof_search_us = stats.proof_us;
        self.max_depth = stats.max_depth;
        self.dominance_hits = stats.dom_proof_hits + stats.dom_disproof_hits;
        let visits = stats.visits;
        let nodes = stats.tt_entries;

        match vstats.verdict {
            TtVerifiedVerdict::NoMate(cert) => {
                let stop_arc = self.stop.clone();
                // Shared control: the re-verification consumes the
                // caller's remaining budget and is absorbed back at both
                // exits.
                let mut post_ctl = match shared.as_deref() {
                    Some(sh) => sh.sub_budget(u64::MAX),
                    None => Control::new(stop_arc.as_deref(), self.deadline, None),
                };
                match verify_disproof_certificate(board, &cert, &mut post_ctl) {
                    Ok(true) => {
                        if let Some(sh) = shared.as_deref_mut() {
                            sh.absorb_child(&post_ctl);
                        }
                        DfpnResult::NoMate { visits, nodes }
                    }
                    _ => {
                        self.aborted = post_ctl.is_aborted_externally();
                        if let Some(sh) = shared.as_deref_mut() {
                            sh.absorb_child(&post_ctl);
                        }
                        DfpnResult::Unknown { visits, nodes }
                    }
                }
            }
            TtVerifiedVerdict::Unknown => {
                self.aborted = true;
                DfpnResult::Unknown { visits, nodes }
            }
            TtVerifiedVerdict::Mate(dag_arc) => {
                let t_pv = Instant::now();
                let stop_arc = self.stop.clone();
                // Shared control: the strict re-verification fallback and
                // the PPT insert consume the caller's remaining budget and
                // are absorbed back at every exit.
                let mut post_ctl = match shared.as_deref() {
                    Some(sh) => sh.sub_budget(u64::MAX),
                    None => Control::new(stop_arc.as_deref(), self.deadline, None),
                };
                let dag = &*dag_arc;
                let vp = match vstats.verified_proof {
                    Some(vp) => vp,
                    None => match crate::proof::verify_proof_dag_strict(
                        board,
                        dag,
                        self.attacker_color,
                        &mut post_ctl,
                    ) {
                        Ok(Some(vp)) => vp,
                        _ => {
                            self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                            self.aborted = post_ctl.is_aborted_externally();
                            if let Some(sh) = shared.as_deref_mut() {
                                sh.absorb_child(&post_ctl);
                            }
                            return DfpnResult::Unknown { visits, nodes };
                        }
                    },
                };
                self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                if !verify_pv(board, &vp.pv) {
                    if let Some(sh) = shared.as_deref_mut() {
                        sh.absorb_child(&post_ctl);
                    }
                    return DfpnResult::Unknown { visits, nodes };
                }
                self.last_proven_bound = Some(vp.upper_bound);
                self.last_timings.proof_dag_nodes = dag.len();
                self.last_timings.proof_dag_bytes = dag.estimated_bytes();
                if self.solve_mode == SolveMode::ProofOnly {
                    if let Some(sh) = shared.as_deref_mut() {
                        sh.absorb_child(&post_ctl);
                    }
                    return DfpnResult::Mate {
                        pv: vp.pv,
                        visits,
                        nodes,
                        pv_minimal: false,
                    };
                }
                self.last_covering_proof_dag = Some(Arc::clone(&dag_arc));
                self.last_proof_dag = Some(Arc::clone(&dag_arc));
                // PR #229 fix5 item 2: the PPT registration is the last
                // shared-funded certificate pass on this exit path, so a
                // stop during it must gate the verdict. If the
                // registration was cut short (`Err`), or it completed but
                // left `post_ctl` stopped (budget exhausted on its final
                // charge, or a cancellation/deadline that arrived between
                // the hand-requirement walk's internal checks), this exit
                // claims no definite value: `ProofDagOnly` downgrades to
                // `Unknown` and `Full` never enters `refine_mate`. A
                // registration that completes without a stop keeps the
                // existing behaviour regardless of its return value.
                // `ProofOnly` returns before this point, so Stage 7's
                // path is unchanged.
                let registered = self.ppt.insert_dag_controlled(
                    board,
                    dag_arc,
                    self.attacker_color,
                    &mut post_ctl,
                );
                // PR #229 fix6 item 4: the registration-stop downgrade is a
                // `solve_controlled` contract. Under the old `solve`
                // (`shared = None`), keep the base behavior: discard the
                // registration result and continue the existing path
                // (ProofDagOnly returns the verified DAG; Full refines).
                let registration_stopped =
                    shared.is_some() && (registered.is_err() || post_ctl.check_now().is_err());
                if let Some(sh) = shared.as_deref_mut() {
                    sh.absorb_child(&post_ctl);
                }
                if registration_stopped {
                    self.aborted = post_ctl.is_aborted_externally();
                    return DfpnResult::Unknown { visits, nodes };
                }
                if self.solve_mode == SolveMode::ProofDagOnly {
                    return DfpnResult::Mate {
                        pv: vp.pv,
                        visits,
                        nodes,
                        pv_minimal: false,
                    };
                }
                // Method A: at the proof/refine boundary, export the
                // proof TT's live certified disproof facts (terminal
                // entries only, verbatim hand bounds) so `refine_mate`
                // can transfer them into `SharedBounds`. Largest
                // certified subtrees first, capped; the facts are
                // retained on the instance (guarded by the root board
                // hash) for a warm refine of the same board.
                if self.tt_disproof_transfer {
                    let mut facts = engine.export_disproof_facts();
                    facts.sort_by_key(|f| std::cmp::Reverse(f.amount));
                    facts.truncate(
                        self.tt_disproof_transfer_cap
                            .unwrap_or(TT_DISPROOF_TRANSFER_CAP),
                    );
                    self.tt_disproof_facts = facts;
                    self.tt_disproof_facts_root = board.hash;
                }
                self.refine_mate(
                    board,
                    vp.pv,
                    ProvenBound::Known(vp.upper_bound),
                    visits,
                    nodes,
                    shared,
                )
            }
        }
    }

    /// Post-proof line refinement, shared by the fresh-proof path
    /// and the proof-pieces cache-hit path: refine with the
    /// exhaustive AND/OR search in mudaai-allowing mode, bounded by
    /// the proven line's length, then clean the line at the final
    /// confirmation step -- futile-interposition pairs are filtered
    /// out and the result verified modulo mudaai (2026-12-01, at
    /// the user's direction the search itself no longer excludes
    /// interpositions; exclusion happens only here, at the end).
    /// Final confirmation step for a line that is *already verified*:
    /// every caller passes a line backed by a checked proof (a verified
    /// proof DAG, an exact-minimal outcome, or a line whose proof passed
    /// the minimization loop's independent verification). The
    /// futile-interposition filtering here only ever shortens that line,
    /// so if the filtering or its re-verification is cut by `post_ctl`
    /// (deadline / cancellation / budget), the original verified line is
    /// returned unchanged as `Mate` -- a post-processing timeout must
    /// never discard a proven mate and degrade it to `Unknown`
    /// (Issue #117 acceptance criteria; the PR #135 behaviour of
    /// degrading to `Unknown` here was a defect).
    ///
    /// After filtering and tail truncation, the line passes through
    /// the PV selection step (nominal-accounting re-derivation under
    /// a dedicated sub-budget; see `selection_deadline`) and then the
    /// 駒余り presentation cleaning (`clean_pv_post`): a same-length
    /// line ending with an empty attacker hand is substituted when
    /// one is found and re-verified; both steps are best-effort and
    /// never change the verdict, the proven bound, or `pv_minimal`.
    fn finish_with_mudaai(
        &mut self,
        board: &Board,
        line: Vec<Move>,
        pv_minimal: bool,
        visits: u64,
        nodes: usize,
        post_ctl: &mut Control,
    ) -> DfpnResult {
        let t_mudaai = Instant::now();
        let final_line =
            match crate::mudaai::filter_and_truncate_pv_controlled(board, &line, post_ctl) {
                Err(_) => {
                    self.last_timings.mudaai_filter_us = t_mudaai.elapsed().as_micros() as u64;
                    line
                }
                Ok((filtered, removed, cut)) => {
                    if removed > 0 || cut > 0 {
                        let verified = crate::mudaai::verify_line_modulo_controlled(
                            board, &filtered, board.turn, post_ctl,
                        );
                        self.last_timings.mudaai_filter_us = t_mudaai.elapsed().as_micros() as u64;
                        match verified {
                            Ok(true) => filtered,
                            // Ok(false) and Err(_) both keep the original
                            // verified line (see the contract above).
                            _ => line,
                        }
                    } else {
                        self.last_timings.mudaai_filter_us = t_mudaai.elapsed().as_micros() as u64;
                        line
                    }
                }
            };
        // PV selection soundness: replace the filtered line with a
        // nominal-accounting (mudaai exclusion) line whenever the
        // exclusion search resolves one within its dedicated
        // sub-budget (see `mudaai::select_nominal_pv` and
        // `selection_deadline`). The incumbent extracted from the
        // strict proof follows arbitrary defences, so its length
        // routinely disagrees with the work's nominal length in both
        // directions; the selected line is defender-maximal under the
        // nominal counting, so its length is the nominal game value
        // rather than an artefact of the proof's defence choices.
        // Any failure keeps the filtered line, so this step can
        // never degrade a proven mate.
        let final_line = if self.pv_select {
            let t_select = Instant::now();
            // When no wall-clock deadline is set, bound PV selection by the
            // solver's `visit_budget` so callers without a deadline do not
            // silently fall back to `SELECT_NOMINAL_NODE_LIMIT` (500M).
            // When a deadline is set, let `selection_node_limit` scale with
            // the remaining time budget (e.g. z045 needs >150M nodes under a
            // 120s solve even when `visit_budget` is 100M).
            let select_max_nodes = if self.deadline.is_none() {
                Some(self.visit_budget)
            } else {
                None
            };
            let selected = crate::mudaai::select_nominal_pv_with_limit(
                board,
                &final_line,
                self.stop.clone(),
                self.selection_deadline(),
                select_max_nodes,
            );
            self.last_timings.mudaai_filter_us = self
                .last_timings
                .mudaai_filter_us
                .saturating_add(t_select.elapsed().as_micros() as u64);
            match selected {
                Some(selected) => selected,
                None => final_line,
            }
        } else {
            final_line
        };
        let final_line = self.clean_pv_post(board, final_line, post_ctl);
        DfpnResult::Mate {
            pv: final_line,
            visits,
            nodes,
            pv_minimal,
        }
    }

    /// Presentation-layer post-processing of the final verified mate
    /// line: if the line ends with surplus pieces in the attacker's
    /// hand (駒余り), try to substitute a same-length line that ends
    /// with an empty hand (`crate::pv_clean`). The substitution is
    /// best-effort and fully gated by re-verification inside
    /// `clean_pv`; any failure keeps the incoming line unchanged, so
    /// this step can never degrade a proven mate. Verdicts, proven
    /// bounds, and the `pv_minimal` flag are untouched.
    fn clean_pv_post(
        &mut self,
        board: &Board,
        line: Vec<Move>,
        post_ctl: &mut Control,
    ) -> Vec<Move> {
        if !self.pv_clean || line.is_empty() {
            return line;
        }
        // Fast path: nothing to fix when the line already ends with
        // an empty attacker hand.
        let mut fin = board.clone();
        for mv in &line {
            fin = fin.apply(*mv);
        }
        if fin.hand(board.turn).iter().all(|&n| n == 0) {
            return line;
        }
        if post_ctl.check_now().is_err() {
            return line;
        }
        let t_clean = Instant::now();
        let dag = self
            .last_proof_dag
            .as_deref()
            .or(self.last_covering_proof_dag.as_deref());
        let cleaned = crate::pv_clean::clean_pv(
            board,
            &line,
            dag,
            self.last_proven_bound,
            self.stop.clone(),
            self.deadline,
            post_ctl,
            &crate::pv_clean::CleanConfig::default(),
        );
        self.last_timings.pv_clean_us = t_clean.elapsed().as_micros() as u64;
        cleaned.unwrap_or(line)
    }

    fn refine_mate(
        &mut self,
        board: &Board,
        pv: Vec<Move>,
        bound: ProvenBound,
        visits: u64,
        nodes: usize,
        mut shared: Option<&mut Control>,
    ) -> DfpnResult {
        let stop_arc = self.stop.clone();
        // PR #229 fix7 item 1 (P1-1): under `solve_controlled`
        // (shared = Some) `post_ctl` funds the finish steps as a child
        // of the shared control, capped at the shared remaining budget
        // and inheriting the shared stop flag / deadline, so the finish
        // cannot run unbudgeted before it is charged back. Where a
        // search stage (seeding, minimization, or the legacy AND/OR
        // search) consumes the shared budget before the finish,
        // `post_ctl` is re-derived below from the post-charge
        // remainder. Under the legacy `solve` (shared = None) it stays
        // the independent unlimited control.
        let mut post_ctl = match shared.as_deref() {
            Some(sh) => sh.sub_budget(u64::MAX),
            None => Control::new(stop_arc.as_deref(), self.deadline, None),
        };
        // Minimization runs against a pulled-back deadline so the
        // finish steps keep their reserved share (see
        // `refine_deadline`); `post_ctl` keeps the real deadline
        // because it also funds the finish itself.
        let refine_deadline = self.refine_deadline();
        // PR #229 fix6 item 2: under `solve_controlled` (shared = Some)
        // the Full refinement is billed to the shared control. Each
        // internal control -- `post_ctl` (finish), `seed_ctl`
        // (seeding), `min_ctl` (minimization) -- keeps its existing
        // deadline/budget (the legacy timing semantics are unchanged),
        // but its actual consumption is charged into `shared`, and the
        // legacy AND/OR `Solver::solve` nodes are charged after the
        // fact. A shared control that is exhausted, cancelled, or past
        // its deadline downgrades the verdict to `Unknown` instead of
        // an unbudgeted `Mate`. The legacy `solve` (shared = None)
        // keeps its independent controls, unchanged.
        if let Some(sh) = shared.as_deref_mut() {
            if sh.check_now().is_err() {
                self.aborted = sh.is_aborted_externally();
                return DfpnResult::Unknown { visits, nodes };
            }
        } else if post_ctl.check_now().is_err() {
            // The deadline has already passed, but `pv` is a verified
            // mate line (checked by the caller before refinement):
            // return it unrefined instead of discarding the proof
            // (Issue #117 acceptance criteria).
            return DfpnResult::Mate {
                pv,
                visits,
                nodes,
                pv_minimal: false,
            };
        }
        let mut fallback_pv = pv;
        if let ProvenBound::Known(ub) = bound {
            match self.minimization_policy {
                MinimizationPolicy::LegacyAndOr => {
                    // PR #229 fix7 item 1 (P1-1): cap the legacy AND/OR
                    // node limit at the shared remaining budget. fix8
                    // item 2 (P1-2): when a shared `Control` is present
                    // its own stop flag is forwarded into the AND/OR
                    // search via `Solver::solve_with_stop`, so an
                    // external cancellation is observed mid-search even
                    // though the `Control` was built from a different
                    // `AtomicBool` than the solver's `self.stop`. In the
                    // no-shared path the solver keeps its own stop flag
                    // (unchanged legacy behaviour).
                    let andor_limit = match shared.as_deref() {
                        Some(sh) => self
                            .visit_budget
                            .min(sh.remaining_budget().unwrap_or(u64::MAX)),
                        None => self.visit_budget,
                    };
                    let mut andor = crate::solver::Solver::new(andor_limit);
                    andor.set_exclude_mudaai(false);
                    let andor_deadline = match shared.as_deref() {
                        Some(sh) => min_deadline(refine_deadline, sh.deadline()),
                        None => refine_deadline,
                    };
                    let shared_stop = shared.as_deref().and_then(|sh| sh.stop_flag());
                    if shared.is_some() {
                        andor.set_cancellation(None, andor_deadline);
                    } else {
                        andor.set_cancellation(self.stop.clone(), andor_deadline);
                    }
                    let t_andor = Instant::now();
                    let andor_res = match shared.as_deref() {
                        Some(_) => andor.solve_with_stop(board, ub, shared_stop),
                        None => andor.solve(board, ub),
                    };
                    self.last_timings.refine_andor_us = t_andor.elapsed().as_micros() as u64;
                    // fix6 item 2: the legacy AND/OR solver runs on its
                    // own node limit, so its executed nodes are charged
                    // into `shared` after the fact; a shared budget that
                    // this charge exhausts downgrades to `Unknown`.
                    //
                    // PR #229 fix9 item 1 (P1): `andor_res.nodes` is now
                    // the *sum* of the initial table-enabled pass and
                    // (when the PV verification failed) the
                    // table-disabled re-search, which itself ran within
                    // the remaining `andor_limit`. Charge the actual sum
                    // in full, without `min(andor_limit)` clipping, so
                    // a shared budget genuinely exceeded by the two
                    // passes surfaces as `NodeBudget` here and falls
                    // through to `Unknown` below instead of being
                    // silently under-billed.
                    let andor_nodes = match &andor_res {
                        crate::solver::SolveResult::Mate { nodes, .. } => *nodes,
                        crate::solver::SolveResult::NoMateWithinDepth { nodes } => *nodes,
                        crate::solver::SolveResult::Unknown { nodes } => *nodes,
                    };
                    if let Some(sh) = shared.as_deref_mut() {
                        sh.charge_nodes(andor_nodes);
                        if sh.check_now().is_err() {
                            self.aborted = sh.is_aborted_externally();
                            return DfpnResult::Unknown { visits, nodes };
                        }
                        // fix7 item 1: re-derive the finish control from
                        // the post-AND/OR remainder so the finish cannot
                        // overrun the shared budget.
                        post_ctl = sh.sub_budget(u64::MAX);
                    }
                    match andor_res {
                        crate::solver::SolveResult::Mate { pv: pv2, .. } => {
                            let result = self.finish_with_mudaai(
                                board,
                                pv2,
                                true,
                                visits,
                                nodes,
                                &mut post_ctl,
                            );
                            return self.refine_mate_finish(shared, &post_ctl, result);
                        }
                        crate::solver::SolveResult::Unknown { .. }
                            if post_ctl.check_now().is_err() =>
                        {
                            // Refinement ran out of time; the incoming
                            // verified line still stands (Issue #117).
                            let result = self.finish_with_mudaai(
                                board,
                                fallback_pv,
                                false,
                                visits,
                                nodes,
                                &mut post_ctl,
                            );
                            return self.refine_mate_finish(shared, &post_ctl, result);
                        }
                        _ => {}
                    }
                }
                MinimizationPolicy::KhBoundedDfpn | MinimizationPolicy::ProofDagGuided => {
                    let mut bounds = SharedBounds::new(self.attacker_color, self.use_dominance);
                    let seed_budget = self.disproof_seed_budget.unwrap_or_else(|| {
                        (self.visit_budget / 4).min(DEFAULT_CERTIFIED_SEED_MAX_BUDGET)
                    });
                    let mut seeded_count = 0usize;
                    let mut seed_used = 0u64;
                    if self.disproof_seed_policy == DisproofSeedPolicy::CertifiedAcyclic {
                        // PR #229 fix7 item 1 (P1-1): under `solve_controlled`
                        // the seeding control is capped *before execution* at
                        // the shared remaining budget and inherits the shared
                        // stop flag / deadline (the latter minimized against
                        // the pulled-back refine deadline), so seeding cannot
                        // run unbudgeted before its nodes are charged back.
                        // The legacy `solve` (shared = None) keeps the
                        // independent control.
                        let mut seed_ctl = match shared.as_deref() {
                            Some(sh) => Control::new(
                                sh.stop_flag(),
                                min_deadline(refine_deadline, sh.deadline()),
                                Some(seed_budget.min(sh.remaining_budget().unwrap_or(u64::MAX))),
                            ),
                            None => Control::new(
                                stop_arc.as_deref(),
                                refine_deadline,
                                Some(seed_budget),
                            ),
                        };
                        let cert_res = self.certify_acyclic_unbounded_disproofs(&mut seed_ctl);
                        seed_used = seed_ctl.executed_nodes();
                        // fix6 item 2: bill the seeding's actual
                        // consumption to `shared`; a budget that this
                        // charge exhausts (or an already stopped shared
                        // control) downgrades to `Unknown`.
                        if let Some(sh) = shared.as_deref_mut() {
                            sh.charge_nodes(seed_used);
                            if sh.check_now().is_err() {
                                self.aborted = sh.is_aborted_externally();
                                return DfpnResult::Unknown { visits, nodes };
                            }
                            // fix7 item 1: re-derive the finish control from
                            // the post-seeding remainder so the finish cannot
                            // overrun the shared budget on a stale snapshot.
                            post_ctl = sh.sub_budget(u64::MAX);
                        }
                        match cert_res {
                            Ok(certified) => {
                                seeded_count = certified.len();
                                for idx in certified {
                                    bounds.record_certified_unbounded_disproof(
                                        &self.nodes[idx].board,
                                    );
                                }
                            }
                            Err(StopReason::Cancelled | StopReason::Deadline)
                                if post_ctl.check_now().is_err() =>
                            {
                                self.aborted = true;
                                // Seeding was cut by the shared solve
                                // deadline or the stop flag, but the
                                // incoming verified line still stands:
                                // finish with it instead of discarding
                                // the proof (Issue #117).
                                let result = self.finish_with_mudaai(
                                    board,
                                    fallback_pv,
                                    false,
                                    visits,
                                    nodes,
                                    &mut post_ctl,
                                );
                                return self.refine_mate_finish(shared, &post_ctl, result);
                            }
                            Err(StopReason::Cancelled | StopReason::Deadline) => {
                                // Only the pulled-back refine deadline
                                // fired (the shared solve deadline is
                                // still ahead, checked above): proceed
                                // unseeded, like a node-budget stop.
                                seeded_count = 0;
                            }
                            Err(StopReason::NodeBudget | StopReason::MemoryBudget) => {
                                seeded_count = 0;
                            }
                        }
                    }
                    // Method A: transfer the certified disproof facts
                    // exported from the proof TT at the proof/refine
                    // boundary (retained on this instance for a warm
                    // refine of the same root board) into
                    // `SharedBounds`. They are seeded verbatim into
                    // every iteration's `BoundedTt` by
                    // `seed_bounds_into_tt`.
                    if self.tt_disproof_transfer
                        && self.tt_disproof_facts_root == board.hash
                        && !self.tt_disproof_facts.is_empty()
                    {
                        for fact in &self.tt_disproof_facts {
                            bounds.record_transferred_disproof(
                                crate::shortest::TransferredDisproof {
                                    key_lo: fact.key_lo,
                                    key_hi: fact.key_hi,
                                    is_or: fact.is_or,
                                    hand_atk: fact.hand_atk,
                                    hand_def: fact.hand_def,
                                    best_mv: fact.best_mv,
                                },
                            );
                        }
                        seeded_count += self.tt_disproof_facts.len();
                    }
                    // Use a dedicated Control for minimization so a NodeBudget / MemoryBudget
                    // sticky stop inside `seed_ctl` never aborts Phase S minimization, while
                    // accounting for the steps spent by seeding against `visit_budget`.
                    // PR #229 fix7 item 1 (P1-1): under `solve_controlled`
                    // the minimization control is capped *before execution*
                    // at `min(own budget, shared remaining)`, and inherits
                    // the shared stop flag / deadline. It is built only
                    // after the seeding consumption was charged into
                    // `shared`, so the shared remainder it observes is the
                    // true post-seeding budget (no overrun on a stale
                    // snapshot). The legacy `solve` keeps its independent
                    // control.
                    let min_budget = self.visit_budget.saturating_sub(seed_used);
                    let mut min_ctl = match shared.as_deref() {
                        Some(sh) => Control::new(
                            sh.stop_flag(),
                            min_deadline(refine_deadline, sh.deadline()),
                            Some(min_budget.min(sh.remaining_budget().unwrap_or(u64::MAX))),
                        ),
                        None => {
                            Control::new(stop_arc.as_deref(), refine_deadline, Some(min_budget))
                        }
                    };
                    let t_min = Instant::now();
                    let initial_proof = self.last_proof_dag.clone();
                    let outcome = minimize_strict_mate_with_bounds(
                        board,
                        self.attacker_color,
                        ub,
                        initial_proof.as_ref(),
                        &mut bounds,
                        self.minimization_policy,
                        &mut min_ctl,
                    );
                    self.last_timings.refine_andor_us = t_min.elapsed().as_micros() as u64;
                    // fix6 item 2: bill the minimization's actual
                    // consumption to `shared`; a budget that this charge
                    // exhausts (or an already stopped shared control)
                    // downgrades to `Unknown` before any salvage or
                    // finish can report a definite verdict.
                    if let Some(sh) = shared.as_deref_mut() {
                        sh.charge_nodes(min_ctl.executed_nodes());
                        if sh.check_now().is_err() {
                            self.aborted = sh.is_aborted_externally();
                            return DfpnResult::Unknown { visits, nodes };
                        }
                        // fix7 item 1 (P1-1): re-derive the finish
                        // control from the post-minimization remainder so
                        // the finish cannot overrun the shared budget on
                        // a stale snapshot taken before minimization.
                        post_ctl = sh.sub_budget(u64::MAX);
                    }
                    match outcome {
                        ShortestOutcome::ExactMinimal {
                            strict_plies,
                            pv: pv2,
                            proof_dag,
                            mut stats,
                        } => {
                            stats.seeded_disproofs = seeded_count;
                            self.last_shortest_stats = Some(stats);
                            // Preserve cache-hit strict vs covering separation &
                            // proof-phase bound on warm PPT hits (visits == 0).
                            if visits > 0 && strict_plies < ub {
                                self.last_proven_bound = Some(strict_plies);
                                self.last_covering_proof_dag = Some(Arc::clone(&proof_dag));
                                self.last_proof_dag = Some(Arc::clone(&proof_dag));
                                let _ = self.ppt.insert_dag_controlled(
                                    board,
                                    proof_dag,
                                    self.attacker_color,
                                    &mut post_ctl,
                                );
                            } else if self.last_proof_dag.is_none() {
                                self.last_proof_dag = Some(Arc::clone(&proof_dag));
                                if self.last_covering_proof_dag.is_none() {
                                    self.last_covering_proof_dag = Some(Arc::clone(&proof_dag));
                                }
                            }
                            let result = self.finish_with_mudaai(
                                board,
                                pv2,
                                true,
                                visits,
                                nodes,
                                &mut post_ctl,
                            );
                            return self.refine_mate_finish(shared, &post_ctl, result);
                        }
                        ShortestOutcome::Incomplete {
                            best_plies,
                            best_pv,
                            best_proof,
                            stop_reason,
                            mut stats,
                        } => {
                            stats.seeded_disproofs = seeded_count;
                            self.last_shortest_stats = Some(stats);
                            // The salvage path below is only for a
                            // genuine stop: cancellation, or the shared
                            // solve deadline itself (post_ctl). A
                            // Deadline stop from `min_ctl` can also be
                            // the pulled-back refine deadline firing;
                            // that case falls through to the normal
                            // incomplete path, whose finish runs under
                            // the real deadline with its reserved
                            // share intact.
                            if matches!(stop_reason, Some(StopReason::Cancelled))
                                || post_ctl.check_now().is_err()
                            {
                                // fix6 item 2: under `solve_controlled` the
                                // shared control has already stopped
                                // (cancelled, past its deadline, or
                                // exhausted), so the verified-line salvage
                                // below would report an unbudgeted `Mate`;
                                // downgrade to `Unknown` instead, per the
                                // "exhaustion -> Unknown" contract (which
                                // takes precedence over the Issue #117
                                // salvage). The legacy `solve` keeps the
                                // short-cap salvage, unchanged.
                                if shared.is_some() {
                                    return self.refine_mate_finish(
                                        shared,
                                        &post_ctl,
                                        DfpnResult::Unknown { visits, nodes },
                                    );
                                }
                                self.aborted = true;
                                // Salvage a verified improvement: when the
                                // bounded loop was cut by the deadline after
                                // at least one iteration produced an
                                // independently verified proof strictly
                                // better than the incoming bound, keep that
                                // proof (as a non-minimal Mate) instead of
                                // discarding it. This mirrors the
                                // node-budget stop path below. Soundness:
                                // `best_proof` passed
                                // `check_proof_dag_for` +
                                // `verify_proof_dag_covering` inside the
                                // minimization loop, and `pv_minimal` stays
                                // false.
                                //
                                // Contract (Issue #117): the mudaai finish and
                                // proof-cache registration run under a fresh
                                // control with a SHORT, fixed wall-clock cap
                                // (`SALVAGE_DEADLINE_MS`) plus a node budget.
                                // The shared solve deadline has already passed,
                                // so propagating it would abort the salvage
                                // immediately; instead the short cap bounds the
                                // post-deadline work. Exceeding the cap only
                                // abandons the remaining finish work: the
                                // verified line in hand (the improvement, or
                                // the incoming initial proof below) is still
                                // returned as a non-minimal `Mate` -- never a
                                // nomate verdict, and never `Unknown` while a
                                // verified proof exists.
                                let mut salvage_ctl = Control::new(
                                    stop_arc.as_deref(),
                                    Some(
                                        Instant::now()
                                            + Duration::from_millis(self.salvage_deadline_ms),
                                    ),
                                    Some(200_000),
                                );
                                if let (Some(bp), Some(pv2)) =
                                    (best_proof.as_ref(), best_pv.as_ref())
                                {
                                    if visits > 0 && best_plies < ub {
                                        self.last_proven_bound = Some(best_plies);
                                        self.last_covering_proof_dag = Some(Arc::clone(bp));
                                        self.last_proof_dag = Some(Arc::clone(bp));
                                        let _ = self.ppt.insert_dag_controlled(
                                            board,
                                            Arc::clone(bp),
                                            self.attacker_color,
                                            &mut salvage_ctl,
                                        );
                                        return self.finish_with_mudaai(
                                            board,
                                            pv2.clone(),
                                            false,
                                            visits,
                                            nodes,
                                            &mut salvage_ctl,
                                        );
                                    }
                                }
                                // No verified improvement survived the
                                // deadline: fall back to the incoming
                                // verified line (the initial proof) rather
                                // than discarding it (Issue #117 acceptance
                                // criteria). `finish_with_mudaai` returns
                                // that line unchanged even if the filtering
                                // itself exceeds the salvage cap.
                                return self.finish_with_mudaai(
                                    board,
                                    fallback_pv,
                                    false,
                                    visits,
                                    nodes,
                                    &mut salvage_ctl,
                                );
                            }
                            if let Some(bp) = best_proof {
                                if visits > 0 && best_plies < ub {
                                    self.last_proven_bound = Some(best_plies);
                                    self.last_covering_proof_dag = Some(Arc::clone(&bp));
                                    self.last_proof_dag = Some(Arc::clone(&bp));
                                    let _ = self.ppt.insert_dag_controlled(
                                        board,
                                        bp,
                                        self.attacker_color,
                                        &mut post_ctl,
                                    );
                                }
                            }
                            if let Some(pv2) = best_pv {
                                fallback_pv = pv2;
                            }
                        }
                    }
                }
            }
        }
        // Either the proven upper bound is unknown or the bounded
        // refinement did not complete: fall back to the proven witness
        // line with futile-interposition pairs filtered out, and never
        // claim `pv_minimal: true`.
        let result =
            self.finish_with_mudaai(board, fallback_pv, false, visits, nodes, &mut post_ctl);
        self.refine_mate_finish(shared, &post_ctl, result)
    }

    /// Finalize a `refine_mate` result under a shared control (PR #229
    /// fix6 item 2): bill the finish control's actual consumption into
    /// `shared` and, when the shared control is now exhausted,
    /// cancelled, or past its deadline, downgrade a definite `Mate` to
    /// `Unknown` instead of reporting an unbudgeted verdict. Without a
    /// shared control (`shared = None`) the result is returned
    /// unchanged, preserving the legacy `solve` and direct-call
    /// behaviour exactly.
    fn refine_mate_finish(
        &mut self,
        shared: Option<&mut Control>,
        post_ctl: &Control,
        result: DfpnResult,
    ) -> DfpnResult {
        let Some(sh) = shared else {
            return result;
        };
        sh.charge_nodes(post_ctl.executed_nodes());
        if sh.check_now().is_err() {
            self.aborted = sh.is_aborted_externally();
            return match result {
                DfpnResult::Mate { visits, nodes, .. } => DfpnResult::Unknown { visits, nodes },
                other => other,
            };
        }
        result
    }

    /// Least-fixed-point acyclic disproof certifier over `self.nodes` (Item 1).
    /// Base `C_0` consists solely of role-consistent attacker-to-move (`OR`) nodes
    /// (`node.attacker == (node.board.turn == self.attacker_color)`) with `dn == 0`
    /// whose state has no moves and zero legal checking moves
    /// (`checking_moves(&node.board).is_empty()`). Inductive steps verify exact
    /// legal moves (`evasions` / `checking_moves`) and `parent.board.apply(mv) ==
    /// child.board` lazily as certified nodes propagate:
    /// - Defender (`AND`) is certified iff an expanded child `(mv, c)` has a legal
    ///   evasion `mv` and `parent.board.apply(mv) == nodes[c].board` with `c in C`.
    /// - Attacker (`OR`) is certified iff every legal checking move `mv` has an
    ///   expanded child `(mv, c)` with `c in C`, opposite role/turn, and
    ///   `parent.board.apply(mv) == nodes[c].board`.
    ///
    /// Zero reliance on `history_dependent`, `self.index`, `self.tt`, `self.dom`,
    /// or `estimate()`.
    ///
    /// Note: `ctl.check_memory(aux_bytes)` enforces auxiliary certifier buffer caps
    /// when `Control::with_memory_budget` is configured, whereas production
    /// arena/RSS `StopReason::MemoryBudget` enforcement in `DfpnSolver` and
    /// `BoundedDfpn` is not yet implemented (Phase F-2).
    fn certify_acyclic_unbounded_disproofs(
        &self,
        ctl: &mut Control,
    ) -> Result<Vec<usize>, StopReason> {
        use std::collections::VecDeque;

        ctl.check_now()?;
        let n = self.nodes.len();
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut aux_bytes = n.saturating_mul(
            std::mem::size_of::<bool>()
                + std::mem::size_of::<usize>()
                + std::mem::size_of::<Vec<usize>>(),
        );
        ctl.check_memory(aux_bytes)?;

        let role_ok = |idx: usize| -> bool {
            self.nodes
                .get(idx)
                .is_some_and(|nd| nd.attacker == (nd.board.turn == self.attacker_color))
        };

        let mut certified = vec![false; n];
        let mut remaining_or = vec![usize::MAX; n];
        let mut rev: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut queue = VecDeque::new();

        for (idx, node) in self.nodes.iter().enumerate() {
            ctl.step()?;
            if !role_ok(idx) {
                continue;
            }
            if node.attacker
                && node.dn == 0
                && (matches!(&node.state, NodeState::Terminal)
                    || matches!(&node.state, NodeState::Expanded { moves, .. } if moves.is_empty()))
                && crate::movegen::checking_moves(&node.board).is_empty()
            {
                certified[idx] = true;
                queue.push_back(idx);
                continue;
            }
            if let NodeState::Expanded { moves, children } = &node.state {
                if node.attacker {
                    if !moves.is_empty()
                        && children.len() == moves.len()
                        && children
                            .iter()
                            .all(|&(_, c)| role_ok(c) && !self.nodes[c].attacker)
                    {
                        let mut uniq: Vec<usize> = children.iter().map(|&(_, c)| c).collect();
                        uniq.sort_unstable();
                        uniq.dedup();
                        remaining_or[idx] = uniq.len();
                        for c in uniq {
                            aux_bytes = aux_bytes.saturating_add(std::mem::size_of::<usize>());
                            ctl.check_memory(aux_bytes)?;
                            rev[c].push(idx);
                        }
                    }
                } else {
                    let mut uniq_and: Vec<usize> = children
                        .iter()
                        .map(|&(_, c)| c)
                        .filter(|&c| role_ok(c) && self.nodes[c].attacker)
                        .collect();
                    uniq_and.sort_unstable();
                    uniq_and.dedup();
                    for c in uniq_and {
                        aux_bytes = aux_bytes.saturating_add(std::mem::size_of::<usize>());
                        ctl.check_memory(aux_bytes)?;
                        rev[c].push(idx);
                    }
                }
            }
        }

        while let Some(c) = queue.pop_front() {
            ctl.step()?;
            for &parent in &rev[c] {
                if certified[parent] {
                    continue;
                }
                let parent_node = &self.nodes[parent];
                if !parent_node.attacker {
                    ctl.check_now()?;
                    let (evs_real, evs_inter) = crate::movegen::evasion_moves(&parent_node.board);
                    let valid = matches!(
                        &parent_node.state,
                        NodeState::Expanded { children, .. }
                            if children.iter().any(|&(mv, child_idx)| {
                                child_idx == c
                                    && (evs_real.contains(&mv) || evs_inter.contains(&mv))
                                    && parent_node.board.apply(mv) == self.nodes[c].board
                            })
                    );
                    if valid {
                        certified[parent] = true;
                        queue.push_back(parent);
                    }
                } else if remaining_or[parent] != usize::MAX {
                    remaining_or[parent] -= 1;
                    if remaining_or[parent] == 0 {
                        ctl.check_now()?;
                        let legal = crate::movegen::checking_moves(&parent_node.board);
                        let valid = matches!(
                            &parent_node.state,
                            NodeState::Expanded { children, .. }
                                if legal.iter().all(|&mv| {
                                    children.iter().any(|&(m, child_idx)| {
                                        m == mv
                                            && certified[child_idx]
                                            && !self.nodes[child_idx].attacker
                                            && self.nodes[child_idx].board.turn
                                                == self.attacker_color.opp()
                                            && parent_node.board.apply(mv)
                                                == self.nodes[child_idx].board
                                    })
                                })
                        );
                        if valid {
                            certified[parent] = true;
                            queue.push_back(parent);
                        }
                    }
                }
            }
        }

        Ok(certified
            .into_iter()
            .enumerate()
            .filter_map(|(idx, ok)| ok.then_some(idx))
            .collect())
    }

    fn dfpn(&mut self, idx: usize, thpn: u32, thdn: u32) {
        // PR #229 fix6 item 1: under a finite shared budget, the df-pn
        // visits and the estimation searches share the combined
        // allowance. Check the total *before* incrementing so the
        // rejected probe is not billed as executed work; the caller
        // bills `visits` in that case (`budget_aborted_pre`).
        if let Some(combined) = self.est_pool {
            if self.visits + self.est_nodes >= combined {
                self.aborted = true;
                self.budget_aborted_pre = true;
                return;
            }
        }
        self.visits += 1;
        // PR #229 fix6 item 1: distinguish the abort cause so the legacy
        // accounting can bill the rejected probe only for a visit-budget
        // stop. An arena-cap stop (or an external stop below) bills the
        // full `visits` conservatively rather than under-counting.
        if self.nodes.len() > self.arena_cap {
            self.aborted = true;
            self.budget_aborted = false;
            return;
        }
        if self.visits > self.visit_budget {
            self.aborted = true;
            self.budget_aborted = true;
            return;
        }
        if (self.visits == 1 || self.visits.is_multiple_of(64)) && self.cancelled() {
            self.aborted = true;
            return;
        }
        if self.nodes[idx].state == NodeState::Terminal {
            return;
        }
        let key = self.nodes[idx].board.hash;
        self.path.push(key);
        if self.path.len() > self.max_depth {
            self.max_depth = self.path.len();
        }
        if self.path_stamp.len() <= idx {
            self.path_stamp.resize(idx + 1, 0);
        }
        self.path_stamp[idx] = 1;
        self.dfpn_inner(idx, thpn, thdn);
        self.path_stamp[idx] = 0;
        self.path.pop();
    }

    /// Dominance lookup (disproof direction): true when a stored
    /// no-mate position with the exact same board squares, side to move,
    /// and attacker role dominates `board` -- the attacker holds no more
    /// and the defender no less than there.
    fn dom_disproven(&self, board: &Board) -> bool {
        // A3: strict mode refuses hand-dominance disproofs. The stored
        // entry has no path provenance, so its `dn == 0` source cannot
        // be shown history-independent (the Theorem 2 caveat in
        // AGENTS.md §2).
        if !self.use_dominance || self.ghi_strict {
            return false;
        }
        let Some(entries) = self.dom.get(&board_key(board)) else {
            return false;
        };
        let atk = board.hand(self.attacker_color);
        let def = board.hand(self.attacker_color.opp());
        entries.iter().any(|e| {
            e.squares == board.squares
                && e.turn == board.turn
                && e.attacker == self.attacker_color
                && atk.iter().zip(e.atk.iter()).all(|(c, s)| c <= s)
                && def.iter().zip(e.def.iter()).all(|(c, s)| c >= s)
        })
    }

    fn intern_proof(&mut self, proof: &Proof) -> ProofId {
        fn rec(dag: &mut ProofDag, p: &Proof) -> ProofId {
            match p {
                Proof::Mated => ProofDag::MATED_ID,
                Proof::Attack { mv, child } => {
                    let c = rec(dag, child);
                    dag.add_attack(*mv, c)
                }
                Proof::Defend { replies } => {
                    let mut out = Vec::with_capacity(replies.len());
                    for (mv, sub) in replies {
                        out.push((*mv, rec(dag, sub)));
                    }
                    dag.add_defend(out)
                }
            }
        }
        rec(&mut self.proof_dag, proof)
    }

    fn record_estimate_witness(&mut self, idx: usize, witness: EstWitness) {
        let leaf_proof = if self.keep_proofs {
            witness.proof.as_ref().map(|p| {
                self.last_timings.est_proofs_stored += 1;
                LeafProof::Local(self.intern_proof(p))
            })
        } else {
            None
        };
        self.proven_leaves.insert(
            idx,
            ProvenLeaf {
                pv: witness.pv,
                upper_bound: witness.upper_bound,
                proof: leaf_proof,
            },
        );
    }

    fn should_use_static_eval(&self, board: &Board) -> bool {
        match self.est_mode {
            EstMode::Legacy => false,
            EstMode::Static => true,
            EstMode::Adaptive => total_hand_pieces(board) >= 8,
        }
    }

    fn effective_est_params(&self, board: &Board) -> (usize, u64) {
        match self.est_mode {
            EstMode::Adaptive if total_hand_pieces(board) < 8 => (1, 64),
            _ => (self.est_depth, self.est_budget),
        }
    }

    /// Run the initial estimation once, with profiling and node
    /// accounting under `Control`. `path` holds the ancestors of
    /// `board` (excluding `board` itself).
    fn run_estimate(
        &mut self,
        board: &Board,
        attacker: bool,
        path: Vec<u64>,
    ) -> (u32, u32, Option<EstWitness>, bool) {
        let (depth, budget) = self.effective_est_params(board);
        self.run_estimate_with(board, attacker, path, depth, budget)
    }

    fn run_estimate_with(
        &mut self,
        board: &Board,
        attacker: bool,
        path: Vec<u64>,
        depth: usize,
        budget: u64,
    ) -> (u32, u32, Option<EstWitness>, bool) {
        // PR #229 fix6 item 1: during a `solve_controlled` legacy raw
        // search with a finite shared budget, each estimate call draws
        // from the *same* combined allowance as df-pn visits. `est_pool`
        // holds the fixed allowance; the remainder still available to
        // this estimate is `est_pool - visits - est_nodes`, i.e. the
        // visits and estimates already executed are subtracted up front
        // (fix5 only shrank the visit allowance after the fact, so an
        // estimate could overspend while visits were already consumed).
        // A drained remainder skips the estimate entirely --
        // `(1, 1, None, false)` is the same unestimated tuple
        // `estimate` itself returns on step failure, and df-pn soundness
        // does not depend on estimation. A non-empty remainder caps the
        // call to `remainder - 1` so the control's one rejected step
        // cannot push the draw past the remainder.
        let budget = match self.est_pool {
            Some(total) => {
                let remaining = total
                    .saturating_sub(self.visits)
                    .saturating_sub(self.est_nodes);
                if remaining == 0 {
                    return (1, 1, None, false);
                }
                budget.min(remaining - 1)
            }
            None => budget,
        };
        let stop_arc = self.stop.clone();
        let mut ctl = Control::new(stop_arc.as_deref(), self.deadline, Some(budget));
        let mut path = path;
        let t_est = if self.prof {
            Some(Instant::now())
        } else {
            None
        };
        let r = estimate(
            board,
            attacker,
            depth,
            self.keep_proofs,
            &mut ctl,
            &mut path,
            &mut self.frontier,
        );
        self.est_nodes += ctl.nodes_used();
        // fix6 item 1: the actual draw is folded into `est_nodes`
        // (above), which `run_estimate_with` subtracts along with
        // `visits` when recomputing the remaining allowance. Neither
        // `est_pool` nor `visit_budget` is shrunk here: leaving
        // `visit_budget` at the full combined cap is what lets the
        // legacy accounting above bill a rejected probe only on a true
        // visit-budget abort.
        if ctl.is_aborted_externally() {
            self.aborted = true;
        }
        if let Some(t) = t_est {
            self.t_estimate_ns += t.elapsed().as_nanos() as u64;
            self.n_estimate += 1;
        }
        r
    }

    /// Interpret an estimation result for node `idx` as
    /// (pn, dn, terminal, history_dependent). A proven leaf witness (and
    /// its [`ProofId`] when `keep_proofs` is enabled) is stored into
    /// `proven_leaves` as a side effect.
    fn apply_estimate(
        &mut self,
        idx: usize,
        r: (u32, u32, Option<EstWitness>, bool),
    ) -> (u32, u32, bool, bool) {
        let (epn, edn, ew, epd) = r;
        if epn == 0 {
            if let Some(witness) = ew {
                self.record_estimate_witness(idx, witness);
                return (0, INF, true, epd);
            }
            return (epn, edn, false, epd);
        }
        if epn == INF && edn == 0 && !epd {
            return (INF, 0, true, false);
        }
        (epn, edn, false, epd)
    }

    /// Create the child node for `mv` played in node `parent`, with
    /// its initial (pn, dn) from, in order: path repetition, the
    /// transposition table, dominance (disproof only), and the
    /// initial-estimation search.
    fn make_child(&mut self, parent: usize, mv: Move) -> usize {
        let attacker = !self.nodes[parent].attacker;
        let t_app = if self.prof {
            Some(Instant::now())
        } else {
            None
        };
        // Single clone + in-place make_move (L2 P5): `Board::apply`
        // would clone a second time. The resulting board is identical.
        let mut child_board = self.nodes[parent].board.clone();
        child_board.make_move(mv);
        if let Some(t) = t_app {
            self.t_apply_ns += t.elapsed().as_nanos() as u64;
        }
        // Graph sharing: a position that already has a node reuses
        // it (the path-repetition case is handled below, before this
        // lookup, by the caller-visible order in the checks that
        // follow: repetition is tested on the board, and an ancestor
        // found here would already have been caught by it, since the
        // path holds exactly the ancestors' hashes).
        // GHI stopgap (Phase 0-B, 2026-12-01): a history-dependent
        // node is never shared. Its (pn, dn) may hold only under the
        // path that produced them, so a new parent gets a fresh,
        // unregistered node evaluated under its own path instead.
        // This does not by itself prove soundness -- see GHI.md for
        // the residual cases and the oracle-based full design.
        let mut share_blocked_hd = false;
        let mut hash_collision = false;
        if !self.path.contains(&child_board.hash) {
            if let Some(&existing) = self.index.get(&child_board.hash) {
                if self.nodes[existing].board != child_board
                    || self.nodes[existing].attacker != attacker
                {
                    hash_collision = true;
                } else if self.nodes[existing].history_dependent && !self.ghi_unsafe {
                    if self.nodes[existing].dn == 0 {
                        // A2: a definite disproof whose value may have
                        // been produced under another path was offered
                        // for reuse; the stopgap refuses it.
                        self.hd_disproof_blocked += 1;
                    }
                    self.nodes[parent].history_dependent = true;
                    self.hd_unshared += 1;
                    share_blocked_hd = true;
                } else {
                    if self.nodes[existing].history_dependent && self.nodes[existing].dn == 0 {
                        // A2: reachable only through the test-only
                        // unsafe toggle (safe mode took the branch
                        // above). Counted so tests can assert the
                        // guarded path is the one in production.
                        self.hd_disproof_reused += 1;
                    }
                    self.n_links += 1;
                    return existing;
                }
            }
        }
        // Proof-pieces reuse (before TT / dominance / estimation):
        // a stored proof DAG that transfers to this child's exact
        // position proves it on the spot, preserving its certificate.
        let ppt_entry = if self.path.contains(&child_board.hash) {
            None
        } else if self.ppt.is_empty() {
            // L2 P4 fast path: an empty proof-pieces table can never
            // return advice, so skip the key construction and map
            // lookup. The full lookup's first action is
            // `ctl.check_now()`; reproduce its stop behaviour exactly
            // (Cancelled/Deadline mark the search aborted).
            let mut child_ctl = Control::new(self.stop.as_deref(), self.deadline, Some(100_000));
            match child_ctl.check_now() {
                Err(StopReason::Cancelled | StopReason::Deadline) => {
                    self.aborted = true;
                    None
                }
                _ => None,
            }
        } else {
            let mut child_ctl = Control::new(self.stop.as_deref(), self.deadline, Some(100_000));
            match self
                .ppt
                .lookup_dag_controlled(&child_board, self.attacker_color, &mut child_ctl)
            {
                Ok(Some((vp, dag))) if verify_pv_for(&child_board, &vp.pv, self.attacker_color) => {
                    Some((vp.pv, vp.upper_bound, dag))
                }
                Err(StopReason::Cancelled | StopReason::Deadline) => {
                    self.aborted = true;
                    None
                }
                _ => None,
            }
        };
        let cidx = self.nodes.len();
        // TT lookup (kept here so strict mode can refuse a `dn == 0`
        // entry before the creation branch chain). A repetition or
        // proof-pieces child never reads the table, exactly as before.
        let tt_raw = if self.path.contains(&child_board.hash) || ppt_entry.is_some() {
            None
        } else {
            self.tt.get(&child_board.hash).copied()
        };
        if let Some((_, tdn)) = tt_raw {
            if tdn == 0
                && self
                    .index
                    .get(&child_board.hash)
                    .is_some_and(|&i| self.nodes[i].history_dependent && self.nodes[i].dn == 0)
            {
                // A2: the TT entry was stored before the arena node for
                // this board was flagged history-dependent (stale-flag
                // residual, GHI.md §3).
                self.hd_disproof_tt_stale += 1;
            }
        }
        // A3: strict mode never reuses a disproof from the table. The
        // entry carries no path provenance, so a value stored on a clean
        // path may have been invalidated later (stale flag) or derived
        // through an unregistered occurrence. Re-derive it locally.
        let tt_entry = match tt_raw {
            Some((_, 0)) if self.ghi_strict => {
                self.strict_tt_disproof_blocked += 1;
                None
            }
            other => other,
        };
        let (mut pn, mut dn) = (1u32, 1u32);
        let mut terminal = false;
        let mut hist = false;
        let mut estimated = true;
        // Path-repetition leaves are per-occurrence terminals and are
        // not registered in the graph index; every other created node
        // is registered. A node created because sharing was blocked
        // by the GHI stopgap is per-occurrence too: registering it
        // would replace the shared node in the index.
        let mut register = !share_blocked_hd && !hash_collision;
        if self.path.contains(&child_board.hash) {
            pn = INF;
            dn = 0;
            terminal = true;
            hist = true;
            register = false;
        } else if let Some((pv, ub, dag)) = ppt_entry {
            pn = 0;
            dn = INF;
            terminal = true;
            self.proven_leaves.insert(
                cidx,
                ProvenLeaf {
                    pv,
                    upper_bound: ub,
                    proof: Some(LeafProof::Cached(dag)),
                },
            );
        } else if let Some((tpn, tdn)) = tt_entry {
            pn = tpn;
            dn = tdn;
            if self.should_use_static_eval(&child_board) {
                if pn == 0 && !attacker && is_mated(&child_board) {
                    self.record_estimate_witness(
                        cidx,
                        EstWitness {
                            pv: Vec::new(),
                            upper_bound: 0,
                            proof: if self.keep_proofs {
                                Some(Proof::Mated)
                            } else {
                                None
                            },
                        },
                    );
                    terminal = true;
                }
            } else if pn == 0 && self.est_lazy {
                // Defer the line-recovery estimation to the first
                // visit (it may never be needed).
                estimated = false;
            } else if pn == 0 {
                // Proven by an earlier visit, but this node has no
                // subtree to extract a line from. Try to recover the
                // line (and subproof when `keep_proofs`) via estimate.
                let r = self.run_estimate(&child_board, attacker, self.path.clone());
                if r.0 == 0 {
                    if let Some(witness) = r.2 {
                        self.record_estimate_witness(cidx, witness);
                        terminal = true;
                    }
                }
            }
        } else if self.dom_disproven(&child_board) {
            self.dominance_hits += 1;
            pn = INF;
            dn = 0;
            terminal = true;
        } else if self.should_use_static_eval(&child_board) {
            if !attacker {
                if is_mated(&child_board) {
                    self.record_estimate_witness(
                        cidx,
                        EstWitness {
                            pv: Vec::new(),
                            upper_bound: 0,
                            proof: if self.keep_proofs {
                                Some(Proof::Mated)
                            } else {
                                None
                            },
                        },
                    );
                    pn = 0;
                    dn = INF;
                    terminal = true;
                } else {
                    (pn, dn) = static_eval_and(
                        &self.nodes[parent].board,
                        mv,
                        &child_board,
                        self.attacker_color.opp(),
                    );
                }
            } else {
                (pn, dn) = static_eval_or(
                    &self.nodes[parent].board,
                    mv,
                    &child_board,
                    self.attacker_color.opp(),
                );
            }
        } else if self.est_lazy {
            // Lazy estimation: keep pn = dn = 1 for now; the
            // detailed estimation runs on first visit.
            estimated = false;
        } else {
            let r = self.run_estimate(&child_board, attacker, self.path.clone());
            let (p2, d2, t2, h2) = self.apply_estimate(cidx, r);
            pn = p2;
            dn = d2;
            terminal = t2;
            hist = h2;
        }
        let child_hash = child_board.hash;
        self.nodes.push(Node {
            board: child_board,
            attacker,
            pn,
            dn,
            state: if terminal {
                NodeState::Terminal
            } else {
                NodeState::Unexpanded
            },
            history_dependent: hist,
            estimated,
        });
        if register {
            self.index.insert(child_hash, cidx);
        }
        if hist {
            self.nodes[parent].history_dependent = true;
        }
        cidx
    }

    /// Delayed expansion: create up to `BATCH` further children of
    /// node `idx`, in move order (capped before `and_inter_start`, and 1 at a
    /// time once inside deferred redundant interpositions).
    fn create_batch(&mut self, idx: usize) {
        let limit = if !self.nodes[idx].attacker {
            if let Some(&defer_start) = self.and_inter_start.get(&idx) {
                let cur_len = match &self.nodes[idx].state {
                    NodeState::Expanded { children, .. } => children.len(),
                    _ => 0,
                };
                if cur_len < defer_start {
                    BATCH.min(defer_start - cur_len)
                } else {
                    1
                }
            } else {
                BATCH
            }
        } else {
            BATCH
        };
        for _ in 0..limit {
            if self.aborted {
                break;
            }
            let next = match &self.nodes[idx].state {
                NodeState::Expanded { moves, children } if children.len() < moves.len() => {
                    Some(moves[children.len()])
                }
                _ => None,
            };
            let Some(mv) = next else { break };
            let cidx = self.make_child(idx, mv);
            if let NodeState::Expanded { children, .. } = &mut self.nodes[idx].state {
                children.push((mv, cidx));
            }
            if self.aborted {
                break;
            }
        }
    }

    fn dfpn_inner(&mut self, idx: usize, thpn: u32, thdn: u32) {
        // Lazy estimation: run the estimation deferred from child
        // creation now, on first visit. The node's own hash is on
        // the path (pushed by `dfpn`), so the seed path drops it.
        if self.est_lazy && !self.nodes[idx].estimated {
            self.nodes[idx].estimated = true;
            if self.nodes[idx].state == NodeState::Unexpanded {
                if self.nodes[idx].pn == 0 {
                    // TT-proven at creation; only line recovery is
                    // owed. Failure keeps (0, INF) and lets PV
                    // extraction complete the proof on demand.
                    let board = self.nodes[idx].board.clone();
                    let attacker = self.nodes[idx].attacker;
                    let seed = self.path[..self.path.len().saturating_sub(1)].to_vec();
                    let r = self.run_estimate(&board, attacker, seed);
                    if r.0 == 0 {
                        if let Some(witness) = r.2 {
                            self.record_estimate_witness(idx, witness);
                            self.nodes[idx].state = NodeState::Terminal;
                        }
                    }
                    return;
                }
                let board = self.nodes[idx].board.clone();
                let attacker = self.nodes[idx].attacker;
                let seed = self.path[..self.path.len().saturating_sub(1)].to_vec();
                let r = self.run_estimate(&board, attacker, seed);
                let (pn, dn, terminal, hist) = self.apply_estimate(idx, r);
                self.nodes[idx].pn = pn;
                self.nodes[idx].dn = dn;
                if hist {
                    self.nodes[idx].history_dependent = true;
                }
                if terminal {
                    self.nodes[idx].state = NodeState::Terminal;
                    return;
                }
            }
        }

        // Expansion: generate the move list, create the first batch.
        if self.nodes[idx].state == NodeState::Unexpanded {
            let board = self.nodes[idx].board.clone();
            let attacker = self.nodes[idx].attacker;
            let t_exp = if self.prof {
                Some(Instant::now())
            } else {
                None
            };
            let (moves, defer_start_opt) = if attacker {
                let mut mvs = gen_moves(&board, true);
                if self.est_mode != EstMode::Legacy {
                    order_checking_moves(&board, &mut mvs);
                }
                (mvs, None)
            } else if self.delayed_interpositions {
                let (real, inter) = evasion_moves(&board);
                if real.is_empty() && inter.is_empty() {
                    if let Some(t) = t_exp {
                        self.t_expand_ns += t.elapsed().as_nanos() as u64;
                    }
                    self.nodes[idx].pn = 0;
                    self.nodes[idx].dn = INF;
                    self.nodes[idx].state = NodeState::Terminal;
                    return;
                }
                let (ordered, defer_start) = build_delayed_evasions(&board, real, inter);
                let opt = (defer_start < ordered.len()).then_some(defer_start);
                (ordered, opt)
            } else {
                (gen_moves(&board, false), None)
            };
            if let Some(t) = t_exp {
                self.t_expand_ns += t.elapsed().as_nanos() as u64;
            }
            if moves.is_empty() {
                if attacker {
                    self.nodes[idx].pn = INF;
                    self.nodes[idx].dn = 0;
                } else {
                    self.nodes[idx].pn = 0;
                    self.nodes[idx].dn = INF;
                }
                self.nodes[idx].state = NodeState::Terminal;
                return;
            }
            if let Some(ds) = defer_start_opt {
                self.and_inter_start.insert(idx, ds);
            }
            self.nodes[idx].state = NodeState::Expanded {
                moves,
                children: Vec::new(),
            };
            self.create_batch(idx);
        }

        // Main loop. Uncreated children count as virtual pn = dn = 1 (or
        // max(deferred/8, 1) pn-only penalty for deferred AND interpositions).
        loop {
            if self.aborted {
                return;
            }
            let attacker = self.nodes[idx].attacker;
            let (moves_len, n_children) = match &self.nodes[idx].state {
                NodeState::Expanded { moves, children } => (moves.len(), children.len()),
                _ => return,
            };
            // Index-based child access (L2 P3): re-borrow the child
            // list per element instead of cloning it once per
            // iteration. Within a pass the list cannot change (growth
            // goes through `create_batch` / `dfpn`, after which the
            // loop recomputes the lengths), so traversal order and
            // tie-breaking are unchanged.
            let child_at = |s: &Self, i: usize| -> usize {
                match &s.nodes[idx].state {
                    NodeState::Expanded { children, .. } => children[i].1,
                    _ => unreachable!(),
                }
            };
            let pending = moves_len - n_children;
            let eager_pending = if !attacker {
                self.and_inter_start
                    .get(&idx)
                    .copied()
                    .unwrap_or(moves_len)
                    .saturating_sub(n_children)
            } else {
                pending
            };
            let deferred_pending = pending.saturating_sub(eager_pending);

            // Aggregate over created children plus virtuals. The
            // history-dependence scan is fused into the same pass
            // (L2 P3): it reads the same child fields and its result
            // is only consumed after the aggregation completes.
            let mut any_hd = false;
            let (pn_n, dn_n) = if attacker {
                let mut pn_min = if pending > 0 { 1 } else { INF };
                let mut dn_sum = pending as u32;
                for i in 0..n_children {
                    let c = child_at(self, i);
                    if self.nodes[c].pn < pn_min {
                        pn_min = self.nodes[c].pn;
                    }
                    dn_sum = sat_add(dn_sum, self.nodes[c].dn);
                    any_hd |= self.nodes[c].history_dependent;
                }
                (pn_min, dn_sum)
            } else {
                let mut dn_min = if eager_pending > 0 { 1 } else { INF };
                let defer_pen = if deferred_pending > 0 {
                    (deferred_pending as u32).div_ceil(8)
                } else {
                    0
                };
                let mut pn_sum = (eager_pending as u32).saturating_add(defer_pen);
                for i in 0..n_children {
                    let c = child_at(self, i);
                    if self.nodes[c].dn < dn_min {
                        dn_min = self.nodes[c].dn;
                    }
                    pn_sum = sat_add(pn_sum, self.nodes[c].pn);
                    any_hd |= self.nodes[c].history_dependent;
                }
                if deferred_pending > 0 && dn_min == INF {
                    dn_min = 1;
                }
                (pn_sum, dn_min)
            };
            self.nodes[idx].pn = pn_n;
            self.nodes[idx].dn = dn_n;
            // History dependence propagates at every aggregation,
            // not only along the descended child: a child that became
            // history-dependent after this node linked it (through
            // another parent's exploration) marks this node too
            // (Phase 0-B propagation check).
            if any_hd {
                self.nodes[idx].history_dependent = true;
            }
            if pn_n >= thpn || dn_n >= thdn {
                break;
            }

            // Best expandable child by the selection key (OR: pn,
            // AND: dn), and the second-smallest key over all created
            // children and the eager virtual value.
            let key = |s: &Self, c: usize| {
                if attacker {
                    s.nodes[c].pn
                } else {
                    s.nodes[c].dn
                }
            };
            let mut best = usize::MAX;
            let mut best_key = INF;
            for i in 0..n_children {
                let c = child_at(self, i);
                if self.nodes[c].state == NodeState::Terminal {
                    continue;
                }
                if self.path_stamp.get(c).copied().unwrap_or(0) != 0 {
                    continue; // graph cycle guard: never re-enter an ancestor
                }
                let k = key(self, c);
                if k < best_key {
                    best_key = k;
                    best = c;
                }
            }
            // While eager uncreated children pin the node's value (or all
            // created children are settled/cycles while moves remain),
            // creating more children is the productive step.
            if (eager_pending > 0 && (best == usize::MAX || best_key > 1))
                || (pending > 0 && best == usize::MAX)
            {
                self.create_batch(idx);
                continue;
            }
            if best == usize::MAX {
                break; // nothing expandable and nothing pending
            }
            let mut second_val = if eager_pending > 0 { 1 } else { INF };
            for i in 0..n_children {
                let c = child_at(self, i);
                if c == best {
                    continue;
                }
                let k = key(self, c);
                if k < second_val {
                    second_val = k;
                }
            }
            let (bpn, bdn) = (self.nodes[best].pn, self.nodes[best].dn);
            let (thpn_c, thdn_c) = if attacker {
                (
                    thpn.min(second_val.saturating_add(1).min(INF)),
                    if thdn >= INF {
                        INF
                    } else {
                        sat_add(thdn.saturating_sub(dn_n), bdn)
                    },
                )
            } else {
                (
                    if thpn >= INF {
                        INF
                    } else {
                        sat_add(thpn.saturating_sub(pn_n), bpn)
                    },
                    thdn.min(second_val.saturating_add(1).min(INF)),
                )
            };
            if bpn >= thpn_c || bdn >= thdn_c {
                // The selected child cannot progress under these
                // thresholds (possible only while eager virtual children
                // pin the aggregates); create more eager children if any.
                if eager_pending > 0 {
                    self.create_batch(idx);
                    continue;
                }
                break;
            }
            self.dfpn(best, thpn_c, thdn_c);
            if self.nodes[best].history_dependent {
                self.nodes[idx].history_dependent = true;
            }
        }

        // Store to the transposition table and the dominance index
        // unless the result depended on the current path (repetition
        // leaves). Only proven disproofs (dn == 0) are filed in `dom`.
        if !self.nodes[idx].history_dependent {
            let board = self.nodes[idx].board.clone();
            let v = (self.nodes[idx].pn, self.nodes[idx].dn);
            self.tt.insert(board.hash, v);
            if self.use_dominance && !self.ghi_strict && v.1 == 0 {
                let entries = self.dom.entry(board_key(&board)).or_default();
                let entry = DomEntry {
                    squares: board.squares,
                    turn: board.turn,
                    attacker: self.attacker_color,
                    atk: *board.hand(self.attacker_color),
                    def: *board.hand(self.attacker_color.opp()),
                };
                if let Some(old) = entries.iter_mut().find(|e| {
                    e.squares == entry.squares
                        && e.turn == entry.turn
                        && e.attacker == entry.attacker
                        && e.atk == entry.atk
                        && e.def == entry.def
                }) {
                    *old = entry;
                } else if entries.len() < 16 {
                    entries.push(entry);
                } else {
                    entries[0] = entry;
                }
            }
        }
    }

    /// Proven forced-mate plies bound below `idx` for child selection in
    /// `extract_pv` (attacker minimises, defender maximises) under [`Control`].
    ///
    /// Uses `leaf.upper_bound` on `proven_leaves` hits (never `leaf.pv.len()`,
    /// which may reflect a single shorter witness) and always removes `idx`
    /// from `visiting` on return.
    fn pv_selection_bound(
        &self,
        idx: usize,
        memo: &mut HashMap<usize, usize>,
        visiting: &mut std::collections::HashSet<usize>,
        ctl: &mut Control,
    ) -> Result<usize, StopReason> {
        ctl.step()?;
        if let Some(&v) = memo.get(&idx) {
            return Ok(v);
        }
        if !visiting.insert(idx) {
            // Graph cycle in the proof DAG (possible only through
            // history-dependent proofs): report "avoid" so callers
            // prefer an acyclic witness.
            return Ok(usize::MAX);
        }
        let res = if let Some(leaf) = self.proven_leaves.get(&idx) {
            Ok(leaf.upper_bound)
        } else {
            let node = &self.nodes[idx];
            match &node.state {
                NodeState::Expanded { children, .. } => {
                    if node.attacker {
                        let mut best = None;
                        for &(_, c) in children {
                            if self.nodes[c].pn == 0 {
                                let cand = 1usize.saturating_add(
                                    self.pv_selection_bound(c, memo, visiting, ctl)?,
                                );
                                best = Some(best.map_or(cand, |b: usize| b.min(cand)));
                            }
                        }
                        Ok(best.unwrap_or(0))
                    } else {
                        let mut best = None;
                        for &(_, c) in children {
                            if self.nodes[c].pn == 0 {
                                let cand = 1usize.saturating_add(
                                    self.pv_selection_bound(c, memo, visiting, ctl)?,
                                );
                                best = Some(best.map_or(cand, |b: usize| b.max(cand)));
                            }
                        }
                        Ok(best.unwrap_or(0))
                    }
                }
                _ => Ok(0),
            }
        };
        visiting.remove(&idx);
        if let Ok(v) = res {
            memo.insert(idx, v);
        }
        res
    }

    /// Exact proven forced-mate plies upper bound across all defences in
    /// the proven arena subgraph rooted at `root`, under [`Control`].
    /// Returns `Ok(ProvenBound::Unknown)` if any required defender reply
    /// is unexpanded, unproven, or cyclic -- never falls back to a
    /// single PV length.
    fn proven_upper_bound(
        &self,
        root: usize,
        ctl: &mut Control,
    ) -> Result<ProvenBound, StopReason> {
        fn rec(
            solver: &DfpnSolver,
            idx: usize,
            memo: &mut HashMap<usize, Option<usize>>,
            visiting: &mut std::collections::HashSet<usize>,
            ctl: &mut Control,
        ) -> Result<Option<usize>, StopReason> {
            ctl.step()?;
            if let Some(&cached) = memo.get(&idx) {
                return Ok(cached);
            }
            if !visiting.insert(idx) {
                return Ok(None);
            }
            let res: Result<Option<usize>, StopReason> =
                if let Some(leaf) = solver.proven_leaves.get(&idx) {
                    Ok(Some(leaf.upper_bound))
                } else {
                    let node = &solver.nodes[idx];
                    if node.pn != 0 {
                        Ok(None)
                    } else {
                        match &node.state {
                            NodeState::Terminal => {
                                if !node.attacker && is_mated(&node.board) {
                                    Ok(Some(0))
                                } else {
                                    Ok(None)
                                }
                            }
                            NodeState::Unexpanded => Ok(None),
                            NodeState::Expanded { moves, children } => {
                                if node.attacker {
                                    let mut best: Option<usize> = None;
                                    for &(_, c) in children {
                                        if solver.nodes[c].pn == 0 {
                                            if let Some(b) = rec(solver, c, memo, visiting, ctl)? {
                                                let cand = 1usize.saturating_add(b);
                                                best = Some(best.map_or(cand, |cur| cur.min(cand)));
                                            }
                                        }
                                    }
                                    Ok(best)
                                } else if children.len() != moves.len() {
                                    Ok(None)
                                } else {
                                    let mut max_b = 0usize;
                                    let mut all_ok = true;
                                    for &(_, c) in children {
                                        if solver.nodes[c].pn != 0 {
                                            all_ok = false;
                                            break;
                                        }
                                        let Some(b) = rec(solver, c, memo, visiting, ctl)? else {
                                            all_ok = false;
                                            break;
                                        };
                                        if b > max_b {
                                            max_b = b;
                                        }
                                    }
                                    if all_ok {
                                        Ok(Some(1usize.saturating_add(max_b)))
                                    } else {
                                        Ok(None)
                                    }
                                }
                            }
                        }
                    }
                };
            visiting.remove(&idx);
            if let Ok(val) = res {
                memo.insert(idx, val);
            }
            res
        }
        let mut memo = HashMap::new();
        let mut visiting = std::collections::HashSet::new();
        match rec(self, root, &mut memo, &mut visiting, ctl)? {
            Some(ub) => Ok(ProvenBound::Known(ub)),
            None => Ok(ProvenBound::Unknown),
        }
    }

    /// After a successful proof, extract a `ProofDag` directly from the
    /// arena (reusing retained `estimate()`/`ppt` leaf subproofs) and
    /// validate it with the independent DAG checker. Root (`idx = 0`)
    /// is attempted even when `history_dependent` because independent DAG
    /// validation verifies path-independent soundness; non-root nodes
    /// still skip `history_dependent` entries. Falls back to the bounded
    /// exhaustive `ProofDag` builder only when direct extraction fails.
    fn populate_proof_pieces(&mut self, mut shared: Option<&mut Control>) {
        let pool = match shared.as_deref() {
            Some(sh) => sh
                .remaining_budget()
                .unwrap_or(u64::MAX)
                .min(self.visit_budget.min(2_000_000)),
            None => self.visit_budget.min(2_000_000),
        };
        let stop_arc = self.stop.clone();
        let deadline = self.deadline;
        let mut ctl = match shared.as_deref() {
            Some(sh) => sh.sub_budget(pool),
            None => Control::new(stop_arc.as_deref(), deadline, Some(pool)),
        };
        let base_deadline = ctl.deadline();
        let mut walk_ctl = ctl.sub_budget(pool / 2);
        let mut inserted = 0;

        // First extract root (idx = 0) directly — do NOT skip if
        // `history_dependent` is set, because independent DAG validation
        // proves soundness without reliance on path history.
        let root_board = self.nodes[0].board.clone();
        if self.nodes[0].pn == 0 && walk_ctl.check_now().is_ok() {
            let t_ext = Instant::now();
            let extracted = self.extract_arena_proof_dag(0, &mut walk_ctl);
            self.last_timings.pp_harvest_extract_us += t_ext.elapsed().as_micros() as u64;
            if let Ok(Some(dag)) = extracted {
                let t_ver = Instant::now();
                let checked = check_proof_dag_for_controlled(
                    &root_board,
                    &dag,
                    self.attacker_color,
                    &mut walk_ctl,
                );
                if matches!(checked, Ok(true)) {
                    let shared = Arc::new(dag);
                    self.last_covering_proof_dag = Some(Arc::clone(&shared));
                    self.last_proof_dag = Some(Arc::clone(&shared));
                    self.last_timings.pp_root_extracted_direct = true;
                    if self
                        .ppt
                        .insert_dag_controlled(
                            &root_board,
                            shared,
                            self.attacker_color,
                            &mut walk_ctl,
                        )
                        .is_ok()
                    {
                        inserted += 1;
                    }
                }
                self.last_timings.pp_root_verify_us += t_ver.elapsed().as_micros() as u64;
            }
        }

        // Harvest proven non-root internal nodes into proof-pieces cache.
        for idx in 1..self.nodes.len() {
            if inserted >= 256 || walk_ctl.check_now().is_err() {
                break;
            }
            if self.nodes[idx].pn != 0
                || self.nodes[idx].history_dependent
                || self.ppt.has(&self.nodes[idx].board, self.attacker_color)
            {
                continue;
            }
            let t_ext = Instant::now();
            let extracted = self.extract_arena_proof_dag(idx, &mut walk_ctl);
            self.last_timings.pp_harvest_extract_us += t_ext.elapsed().as_micros() as u64;
            let dag = match extracted {
                Ok(Some(d)) => d,
                Ok(None) => continue,
                Err(_) => break,
            };
            let board = self.nodes[idx].board.clone();
            let t_ver = Instant::now();
            let checked =
                check_proof_dag_for_controlled(&board, &dag, self.attacker_color, &mut walk_ctl);
            let mut broke = false;
            match checked {
                Ok(true) => {
                    if self
                        .ppt
                        .insert_dag_controlled(
                            &board,
                            Arc::new(dag),
                            self.attacker_color,
                            &mut walk_ctl,
                        )
                        .is_err()
                    {
                        broke = true;
                    } else {
                        inserted += 1;
                    }
                }
                Ok(false) => {}
                Err(_) => {
                    broke = true;
                }
            }
            self.last_timings.pp_harvest_verify_us += t_ver.elapsed().as_micros() as u64;
            if broke {
                break;
            }
        }
        self.last_timings.pp_harvested = inserted;
        ctl.absorb_child(&walk_ctl);

        // Fallback to bounded exhaustive DAG builder ONLY if direct root
        // extraction did not produce a verified root proof DAG and an
        // explicit proven upper bound is known.
        if self.root_rebuild_budget.max_nodes > 0
            && self.root_rebuild_budget.max_ms != Some(0)
            && !self.last_timings.pp_root_extracted_direct
            && !self.ppt.has(&root_board, self.attacker_color)
            && ctl.check_now().is_ok()
        {
            if let Ok(ProvenBound::Known(bound)) = self.proven_upper_bound(0, &mut ctl) {
                let rebuild_deadline = match (base_deadline, self.root_rebuild_budget.max_ms) {
                    (Some(d), Some(ms)) => Some(d.min(Instant::now() + Duration::from_millis(ms))),
                    (None, Some(ms)) => Some(Instant::now() + Duration::from_millis(ms)),
                    (d, None) => d,
                };
                let rebuild_cap = self
                    .root_rebuild_budget
                    .max_nodes
                    .min(ctl.remaining_budget().unwrap_or(u64::MAX));
                let mut rebuild_ctl = match shared.as_deref() {
                    Some(_) => ctl.sub_budget_with_deadline(rebuild_cap, rebuild_deadline),
                    None => Control::new(
                        stop_arc.as_deref(),
                        rebuild_deadline,
                        Some(self.root_rebuild_budget.max_nodes),
                    ),
                };
                let t_reb = Instant::now();
                let outcome = build_proof_dag_for_with_control(
                    &root_board,
                    self.attacker_color,
                    bound,
                    &mut rebuild_ctl,
                );
                self.last_timings.pp_root_rebuild_us = t_reb.elapsed().as_micros() as u64;
                self.last_timings.pp_root_rebuild_nodes = outcome.nodes_used;
                self.last_timings.pp_root_rebuild_calls = outcome.stats.build_calls;
                self.last_timings.pp_root_rebuild_memo_hits = outcome.stats.memo_hits;
                self.last_timings.pp_root_rebuild_clone_calls = outcome.stats.clone_calls;
                self.last_timings.pp_root_rebuild_clone_nodes = outcome.stats.clone_nodes;
                self.last_timings.pp_root_rebuild_clone_us = outcome.stats.clone_us;
                self.last_timings.pp_root_rebuild_movegen_us = outcome.stats.movegen_us;
                self.last_timings.pp_root_rebuild_sfen_us = outcome.stats.sfen_key_us;
                self.last_timings.pp_root_rebuild_stop = outcome.stop_reason;
                if let Some(dag) = outcome.dag {
                    // P1-1: charge the rebuild's actual consumption into
                    // `ctl` *before* deriving the verify child, so that
                    // rebuild + verify are jointly capped by the shared
                    // remaining budget instead of each phase independently
                    // reusing the same pre-rebuild remainder (which could
                    // let their combined execution exceed the shared
                    // budget). The legacy (`shared == None`) path keeps its
                    // independent rebuild/verify budgets and absorbs the
                    // rebuild at the end, unchanged.
                    if shared.is_some() {
                        ctl.absorb_child(&rebuild_ctl);
                    }
                    let verify_cap = pool.min(ctl.remaining_budget().unwrap_or(u64::MAX));
                    let mut verify_ctl = match shared.as_deref() {
                        Some(_) => ctl.sub_budget(verify_cap),
                        None => Control::new(stop_arc.as_deref(), base_deadline, Some(pool)),
                    };
                    let t_rver = Instant::now();
                    if matches!(
                        check_proof_dag_for_controlled(
                            &root_board,
                            &dag,
                            self.attacker_color,
                            &mut verify_ctl,
                        ),
                        Ok(true)
                    ) {
                        let shared = Arc::new(dag);
                        self.last_covering_proof_dag = Some(Arc::clone(&shared));
                        self.last_proof_dag = Some(Arc::clone(&shared));
                        self.last_timings.pp_root_rebuilt = true;
                        let _ = self.ppt.insert_dag_controlled(
                            &root_board,
                            shared,
                            self.attacker_color,
                            &mut verify_ctl,
                        );
                    }
                    self.last_timings.pp_root_verify_us += t_rver.elapsed().as_micros() as u64;
                    ctl.absorb_child(&verify_ctl);
                    if shared.is_none() {
                        ctl.absorb_child(&rebuild_ctl);
                    }
                } else {
                    ctl.absorb_child(&rebuild_ctl);
                }
            }
        }
        if let Some(sh) = shared.as_mut() {
            sh.absorb_child(&ctl);
        }
    }

    /// Directly assemble a `ProofDag` rooted at proven arena node `root_idx`
    /// from expanded arena children and retained `LeafProof` sub-DAGs,
    /// without running any search or movegen.
    fn extract_arena_proof_dag(
        &self,
        root_idx: usize,
        ctl: &mut Control,
    ) -> Result<Option<ProofDag>, StopReason> {
        #[allow(clippy::too_many_arguments)]
        fn extract_node(
            solver: &DfpnSolver,
            idx: usize,
            depth: usize,
            out: &mut ProofDag,
            arena_cache: &mut HashMap<usize, ProofId>,
            local_dag_map: &mut HashMap<ProofId, ProofId>,
            visiting: &mut std::collections::HashSet<usize>,
            ctl: &mut Control,
        ) -> Result<Option<ProofId>, StopReason> {
            ctl.step()?;
            if depth > 400 {
                return Ok(None);
            }
            if let Some(&pid) = arena_cache.get(&idx) {
                return Ok(Some(pid));
            }
            let node = &solver.nodes[idx];
            if node.pn != 0 {
                return Ok(None);
            }
            if !visiting.insert(idx) {
                return Ok(None);
            }
            let res = match &node.state {
                NodeState::Terminal | NodeState::Unexpanded => {
                    if !node.attacker && is_mated(&node.board) {
                        Ok(Some(ProofDag::MATED_ID))
                    } else if let Some(leaf) = solver.proven_leaves.get(&idx) {
                        match &leaf.proof {
                            Some(LeafProof::Local(pid)) => {
                                let mut lv = std::collections::HashSet::new();
                                copy_subdag_into(
                                    &solver.proof_dag,
                                    *pid,
                                    out,
                                    local_dag_map,
                                    &mut lv,
                                    ctl,
                                )
                            }
                            Some(LeafProof::Cached(dag)) => {
                                match specialize_proof_dag_for_controlled(
                                    &node.board,
                                    dag.as_ref(),
                                    solver.attacker_color,
                                    ctl,
                                )? {
                                    Some(spec) => {
                                        let mut cm = HashMap::new();
                                        let mut lv = std::collections::HashSet::new();
                                        copy_subdag_into(
                                            &spec, spec.root, out, &mut cm, &mut lv, ctl,
                                        )
                                    }
                                    None => Ok(None),
                                }
                            }
                            None => Ok(None),
                        }
                    } else if matches!(node.state, NodeState::Unexpanded) {
                        if let Some(&sib) = solver.index.get(&node.board.hash) {
                            if sib != idx
                                && solver.nodes[sib].pn == 0
                                && solver.nodes[sib].board == node.board
                                && (!matches!(solver.nodes[sib].state, NodeState::Unexpanded)
                                    || solver.proven_leaves.contains_key(&sib))
                            {
                                extract_node(
                                    solver,
                                    sib,
                                    depth + 1,
                                    out,
                                    arena_cache,
                                    local_dag_map,
                                    visiting,
                                    ctl,
                                )
                            } else {
                                Ok(None)
                            }
                        } else {
                            Ok(None)
                        }
                    } else {
                        Ok(None)
                    }
                }
                NodeState::Expanded { moves, children } => {
                    if !node.attacker && moves.is_empty() && is_mated(&node.board) {
                        Ok(Some(ProofDag::MATED_ID))
                    } else if !node.attacker && children.len() != moves.len() {
                        Ok(None)
                    } else if node.attacker {
                        let mut found = None;
                        for &(mv, c) in children {
                            if solver.nodes[c].pn == 0 {
                                if let Some(sub_id) = extract_node(
                                    solver,
                                    c,
                                    depth + 1,
                                    out,
                                    arena_cache,
                                    local_dag_map,
                                    visiting,
                                    ctl,
                                )? {
                                    found = Some(out.add_attack(mv, sub_id));
                                    break;
                                }
                            }
                        }
                        Ok(found)
                    } else {
                        let mut replies = Vec::with_capacity(children.len());
                        let mut ok = true;
                        for &(mv, c) in children {
                            if solver.nodes[c].pn != 0 {
                                ok = false;
                                break;
                            }
                            match extract_node(
                                solver,
                                c,
                                depth + 1,
                                out,
                                arena_cache,
                                local_dag_map,
                                visiting,
                                ctl,
                            )? {
                                Some(sub_id) => replies.push((mv, sub_id)),
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            Ok(Some(out.add_defend(replies)))
                        } else {
                            Ok(None)
                        }
                    }
                }
            };
            visiting.remove(&idx);
            if let Ok(Some(pid)) = res {
                arena_cache.insert(idx, pid);
            }
            res
        }

        let mut out = ProofDag::new();
        let mut arena_cache = HashMap::new();
        let mut local_dag_map = HashMap::new();
        let mut visiting = std::collections::HashSet::new();
        match extract_node(
            self,
            root_idx,
            0,
            &mut out,
            &mut arena_cache,
            &mut local_dag_map,
            &mut visiting,
            ctl,
        )? {
            Some(root_pid) => {
                out.set_root(root_pid);
                Ok(Some(out))
            }
            None => Ok(None),
        }
    }

    fn extract_pv(
        &mut self,
        root: usize,
        ctl: &mut Control,
    ) -> Result<Option<Vec<Move>>, StopReason> {
        let mut out = Vec::new();
        let mut idx = root;
        let mut seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
        loop {
            ctl.step()?;
            if !seen.insert(idx) {
                return Ok(None); // proof walk cycled; no presentable line
            }
            if let Some(leaf) = self.proven_leaves.get(&idx) {
                out.extend(leaf.pv.iter().copied());
                return Ok(Some(out));
            }
            if self.nodes[idx].state == NodeState::Unexpanded && self.nodes[idx].pn == 0 {
                // Proven via a transposition-table value but never
                // expanded here: complete the proof on demand.
                self.dfpn(idx, INF, INF);
                if self.aborted {
                    ctl.check_now()?;
                    return Ok(None);
                }
            }
            let mut memo = HashMap::new();
            let mut visiting = std::collections::HashSet::new();
            let node = &self.nodes[idx];
            match &node.state {
                NodeState::Expanded { children, .. } => {
                    let cands: Vec<(Move, usize)> = children
                        .iter()
                        .copied()
                        .filter(|&(_, c)| self.nodes[c].pn == 0 && !seen.contains(&c))
                        .collect();
                    let attacker = node.attacker;
                    let mut chosen: Option<(Move, usize, usize)> = None;
                    for (mv, c) in cands {
                        let score = self.pv_selection_bound(c, &mut memo, &mut visiting, ctl)?;
                        let better = match chosen {
                            None => true,
                            Some((_, _, best_score)) => {
                                if attacker {
                                    score < best_score
                                } else {
                                    score > best_score
                                }
                            }
                        };
                        if better {
                            chosen = Some((mv, c, score));
                        }
                    }
                    let Some((mv, c, _)) = chosen else {
                        return Ok(None);
                    };
                    out.push(mv);
                    idx = c;
                }
                NodeState::Terminal => {
                    if node.attacker {
                        return Ok(None);
                    }
                    return Ok(Some(out));
                }
                NodeState::Unexpanded => return Ok(None),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_budget_reserves_a_capped_share_for_cleaning() {
        // Short finish: the reserve is half of the remaining time,
        // as before.
        assert_eq!(
            selection_budget(Duration::from_millis(1_000)),
            Duration::from_millis(500)
        );
        // Long finish: the reserve is capped, so the selection gets
        // the bulk of the remaining time (z070 needs ~82 s of its
        // ~118 s finish remainder).
        assert_eq!(
            selection_budget(Duration::from_millis(118_000)),
            Duration::from_millis(118_000 - SELECTION_CLEAN_RESERVE_MS)
        );
        assert_eq!(selection_budget(Duration::ZERO), Duration::ZERO);
    }

    #[test]
    fn finish_reserve_is_a_capped_sixth() {
        assert_eq!(
            finish_reserve(Duration::from_millis(6_000)),
            Duration::from_millis(1_000)
        );
        assert_eq!(
            finish_reserve(Duration::from_millis(60_000)),
            Duration::from_millis(10_000)
        );
        // The cap binds from 120 s of remaining time upward.
        assert_eq!(
            finish_reserve(Duration::from_millis(120_000)),
            Duration::from_millis(FINISH_RESERVE_MS)
        );
        assert_eq!(
            finish_reserve(Duration::from_millis(3_600_000)),
            Duration::from_millis(FINISH_RESERVE_MS)
        );
        assert_eq!(finish_reserve(Duration::ZERO), Duration::ZERO);
    }

    fn dummy_move() -> Move {
        Move {
            from: Some(0),
            to: 1,
            promote: false,
            drop_kind: None,
        }
    }

    #[test]
    fn proven_upper_bound_uses_leaf_bound_not_pv_len() {
        let b = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let mut solver = DfpnSolver::new(1000);
        // Node 0: attacker expanded -> child 1 (defender expanded) -> child 2 (proven leaf: pv len 2, bound 8)
        // Expected root bound: 1 + 1 + 8 = 10, even though extracted pv len is 4.
        solver.nodes.push(Node {
            board: b.clone(),
            attacker: true,
            pn: 0,
            dn: INF,
            state: NodeState::Expanded {
                moves: vec![dummy_move()],
                children: vec![(dummy_move(), 1)],
            },
            history_dependent: false,
            estimated: true,
        });
        solver.nodes.push(Node {
            board: b.clone(),
            attacker: false,
            pn: 0,
            dn: INF,
            state: NodeState::Expanded {
                moves: vec![dummy_move()],
                children: vec![(dummy_move(), 2)],
            },
            history_dependent: false,
            estimated: true,
        });
        solver.nodes.push(Node {
            board: b,
            attacker: true,
            pn: 0,
            dn: INF,
            state: NodeState::Terminal,
            history_dependent: false,
            estimated: true,
        });
        solver.proven_leaves.insert(
            2,
            ProvenLeaf {
                pv: vec![dummy_move(), dummy_move(), dummy_move()],
                upper_bound: 9,
                proof: None,
            },
        );
        let mut ctl = Control::unlimited();
        assert_eq!(
            solver.proven_upper_bound(0, &mut ctl),
            Ok(ProvenBound::Known(11))
        );

        let mut memo = HashMap::new();
        let mut visiting = std::collections::HashSet::new();
        assert_eq!(
            solver.pv_selection_bound(0, &mut memo, &mut visiting, &mut ctl),
            Ok(11)
        );
        assert!(
            visiting.is_empty(),
            "visiting set must not leak on leaf hit"
        );
    }

    #[test]
    fn proven_upper_bound_rejects_partial_defender_expansion() {
        let b = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let mut solver = DfpnSolver::new(1000);
        let mv1 = dummy_move();
        let mv2 = Move {
            from: Some(0),
            to: 2,
            promote: false,
            drop_kind: None,
        };
        solver.nodes.push(Node {
            board: b.clone(),
            attacker: false,
            pn: 0,
            dn: INF,
            state: NodeState::Expanded {
                moves: vec![mv1, mv2],
                children: vec![(mv1, 1)],
            },
            history_dependent: false,
            estimated: true,
        });
        solver.nodes.push(Node {
            board: b,
            attacker: true,
            pn: 0,
            dn: INF,
            state: NodeState::Terminal,
            history_dependent: false,
            estimated: true,
        });
        solver.proven_leaves.insert(
            1,
            ProvenLeaf {
                pv: vec![mv1],
                upper_bound: 1,
                proof: None,
            },
        );
        let mut ctl = Control::unlimited();
        assert_eq!(
            solver.proven_upper_bound(0, &mut ctl),
            Ok(ProvenBound::Unknown)
        );
    }

    #[test]
    fn proven_upper_bound_returns_unknown_for_unexpanded_sibling_and_cycles() {
        let b = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let mut solver = DfpnSolver::new(1000);
        let mv1 = dummy_move();
        let mv2 = Move {
            from: Some(0),
            to: 2,
            promote: false,
            drop_kind: None,
        };
        // Defender node with 2 replies: child 1 is proven leaf, child 2 is TT-proven Unexpanded
        solver.nodes.push(Node {
            board: b.clone(),
            attacker: false,
            pn: 0,
            dn: INF,
            state: NodeState::Expanded {
                moves: vec![mv1, mv2],
                children: vec![(mv1, 1), (mv2, 2)],
            },
            history_dependent: false,
            estimated: true,
        });
        solver.nodes.push(Node {
            board: b.clone(),
            attacker: true,
            pn: 0,
            dn: INF,
            state: NodeState::Terminal,
            history_dependent: false,
            estimated: true,
        });
        solver.proven_leaves.insert(
            1,
            ProvenLeaf {
                pv: vec![mv1],
                upper_bound: 1,
                proof: None,
            },
        );
        solver.nodes.push(Node {
            board: b,
            attacker: true,
            pn: 0,
            dn: INF,
            state: NodeState::Unexpanded,
            history_dependent: false,
            estimated: true,
        });
        let mut ctl = Control::unlimited();
        assert_eq!(
            solver.proven_upper_bound(0, &mut ctl),
            Ok(ProvenBound::Unknown)
        );

        // Cycle in attacker-defender graph must also yield Unknown
        solver.nodes[2].state = NodeState::Expanded {
            moves: vec![mv1],
            children: vec![(mv1, 0)],
        };
        assert_eq!(
            solver.proven_upper_bound(0, &mut ctl),
            Ok(ProvenBound::Unknown)
        );

        // Cancellation / deadline interrupts proven_upper_bound and extract_pv cleanly
        let stop = AtomicBool::new(true);
        let mut cancel_ctl = Control::new(Some(&stop), None, None);
        assert_eq!(
            solver.proven_upper_bound(0, &mut cancel_ctl),
            Err(StopReason::Cancelled)
        );
        let mut cancel_ctl2 = Control::new(Some(&stop), None, None);
        assert_eq!(
            solver.extract_pv(0, &mut cancel_ctl2),
            Err(StopReason::Cancelled)
        );
    }

    #[test]
    fn refine_mate_with_unknown_bound_never_claims_minimal_or_uses_pv_len() {
        let b = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let pv = vec![Move::from_usi("G*1b").unwrap()];
        let mut solver = DfpnSolver::new(1_000_000);
        match solver.refine_mate(&b, pv.clone(), ProvenBound::Unknown, 5, 10, None) {
            DfpnResult::Mate {
                pv: out_pv,
                pv_minimal,
                ..
            } => {
                assert!(
                    !pv_minimal,
                    "Unknown bound must never claim pv_minimal=true"
                );
                assert_eq!(out_pv, pv);
            }
            other => panic!("expected Mate with pv_minimal=false, got {other:?}"),
        }
        match solver.refine_mate(&b, pv, ProvenBound::Known(1), 5, 10, None) {
            DfpnResult::Mate { pv_minimal, .. } => {
                assert!(pv_minimal, "Known bound should allow refinement");
            }
            other => panic!("expected Mate with pv_minimal=true, got {other:?}"),
        }
    }

    #[test]
    fn certified_acyclic_positive_negative_and_control() {
        let root_single = Board::from_sfen("9/9/9/4k4/9/4P4/9/9/9 b - 1").unwrap();
        let mv_5f5e = Move::from_usi("5f5e").unwrap();
        let and_after_5f5e = root_single.apply(mv_5f5e);
        let mv_5d5e = Move::from_usi("5d5e").unwrap();
        let checkless_leaf = and_after_5f5e.apply(mv_5d5e);
        assert!(crate::movegen::checking_moves(&root_single) == vec![mv_5f5e]);
        assert!(crate::movegen::checking_moves(&checkless_leaf).is_empty());

        // 1. Positive Shogi case: OR 0 -> AND 1 -> checkless OR 2 with exact transitions.
        let mut pos = DfpnSolver::new(1000);
        pos.nodes.push(Node {
            board: root_single.clone(),
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5f5e],
                children: vec![(mv_5f5e, 1)],
            },
            history_dependent: false,
            estimated: true,
        });
        pos.nodes.push(Node {
            board: and_after_5f5e.clone(),
            attacker: false,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5d5e],
                children: vec![(mv_5d5e, 2)],
            },
            history_dependent: false,
            estimated: true,
        });
        pos.nodes.push(Node {
            board: checkless_leaf.clone(),
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Terminal,
            history_dependent: false,
            estimated: true,
        });
        let mut ctl = Control::unlimited();
        assert_eq!(
            pos.certify_acyclic_unbounded_disproofs(&mut ctl).unwrap(),
            vec![0, 1, 2]
        );

        // 2. Negative (cycle-only): OR 0 -> AND 1 -> OR 0, even with dn=0 and !history_dependent.
        let mut cyc = DfpnSolver::new(1000);
        cyc.nodes.push(Node {
            board: root_single.clone(),
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5f5e],
                children: vec![(mv_5f5e, 1)],
            },
            history_dependent: false,
            estimated: true,
        });
        cyc.nodes.push(Node {
            board: and_after_5f5e.clone(),
            attacker: false,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5d5e],
                children: vec![(mv_5d5e, 0)],
            },
            history_dependent: false,
            estimated: true,
        });
        assert!(cyc
            .certify_acyclic_unbounded_disproofs(&mut ctl)
            .unwrap()
            .is_empty());

        // 3. Negative (unexpanded attacker branch): 5d5c and 5d5c+ are both legal checking moves,
        //    but only 1 child is created.
        let or_two_checks = Board::from_sfen("9/4k4/9/4P4/9/9/9/9/9 b - 1").unwrap();
        let mv_5d5c = Move::from_usi("5d5c").unwrap();
        let mv_5d5cp = Move::from_usi("5d5c+").unwrap();
        assert_eq!(crate::movegen::checking_moves(&or_two_checks).len(), 2);
        let and_5d5c = or_two_checks.apply(mv_5d5c);
        let mv_5b5c = Move::from_usi("5b5c").unwrap();
        let leaf_5b5c = and_5d5c.apply(mv_5b5c);

        let mut partial = DfpnSolver::new(1000);
        partial.nodes.push(Node {
            board: or_two_checks.clone(),
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5d5c, mv_5d5cp],
                children: vec![(mv_5d5c, 1)],
            },
            history_dependent: false,
            estimated: true,
        });
        partial.nodes.push(Node {
            board: and_5d5c.clone(),
            attacker: false,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5b5c],
                children: vec![(mv_5b5c, 2)],
            },
            history_dependent: false,
            estimated: true,
        });
        partial.nodes.push(Node {
            board: leaf_5b5c.clone(),
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Terminal,
            history_dependent: false,
            estimated: true,
        });
        assert_eq!(
            partial
                .certify_acyclic_unbounded_disproofs(&mut ctl)
                .unwrap(),
            vec![1, 2]
        );

        // 4a. Negative (AND board.apply(mv) != child.board, simulating hash-shared collision).
        let wrong_leaf = Board::from_sfen("9/9/9/9/3k5/9/9/9/9 b - 1").unwrap();
        let mut and_mismatch = DfpnSolver::new(1000);
        and_mismatch.nodes.push(Node {
            board: and_after_5f5e.clone(),
            attacker: false,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5d5e],
                children: vec![(mv_5d5e, 1)],
            },
            history_dependent: false,
            estimated: true,
        });
        and_mismatch.nodes.push(Node {
            board: wrong_leaf,
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Terminal,
            history_dependent: false,
            estimated: true,
        });
        assert_eq!(
            and_mismatch
                .certify_acyclic_unbounded_disproofs(&mut ctl)
                .unwrap(),
            vec![1]
        );

        // 4b. Negative (OR `moves` omits a real legal checking move even when children.len() == moves.len()).
        let mut or_omitted = DfpnSolver::new(1000);
        or_omitted.nodes.push(Node {
            board: or_two_checks,
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5d5c],
                children: vec![(mv_5d5c, 1)],
            },
            history_dependent: false,
            estimated: true,
        });
        or_omitted.nodes.push(Node {
            board: and_5d5c,
            attacker: false,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5b5c],
                children: vec![(mv_5b5c, 2)],
            },
            history_dependent: false,
            estimated: true,
        });
        or_omitted.nodes.push(Node {
            board: leaf_5b5c,
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Terminal,
            history_dependent: false,
            estimated: true,
        });
        assert_eq!(
            or_omitted
                .certify_acyclic_unbounded_disproofs(&mut ctl)
                .unwrap(),
            vec![1, 2]
        );

        // 4c. Negative (OR child board does not equal parent.board.apply(mv)).
        let other_and = Board::from_sfen("9/9/4k4/4P4/9/9/9/9/9 w - 1").unwrap();
        let mv_5c5d = Move::from_usi("5c5d").unwrap();
        let other_leaf = other_and.apply(mv_5c5d);
        let mut or_wrong_child = DfpnSolver::new(1000);
        or_wrong_child.nodes.push(Node {
            board: root_single,
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5f5e],
                children: vec![(mv_5f5e, 1)],
            },
            history_dependent: false,
            estimated: true,
        });
        // Node 1 is a valid certified AND node, but NOT for `root_single.apply(mv_5f5e)`.
        or_wrong_child.nodes.push(Node {
            board: other_and,
            attacker: false,
            pn: INF,
            dn: 0,
            state: NodeState::Expanded {
                moves: vec![mv_5c5d],
                children: vec![(mv_5c5d, 2)],
            },
            history_dependent: false,
            estimated: true,
        });
        or_wrong_child.nodes.push(Node {
            board: other_leaf,
            attacker: true,
            pn: INF,
            dn: 0,
            state: NodeState::Terminal,
            history_dependent: false,
            estimated: true,
        });
        assert_eq!(
            or_wrong_child
                .certify_acyclic_unbounded_disproofs(&mut ctl)
                .unwrap(),
            vec![1, 2]
        );

        // 5. Control support: Cancelled, Deadline, NodeBudget, MemoryBudget.
        let stop = AtomicBool::new(true);
        let mut ctl_cancel = Control::new(Some(&stop), None, None);
        assert_eq!(
            pos.certify_acyclic_unbounded_disproofs(&mut ctl_cancel),
            Err(StopReason::Cancelled)
        );
        let mut ctl_dl = Control::new(None, Some(Instant::now() - Duration::from_millis(5)), None);
        assert_eq!(
            pos.certify_acyclic_unbounded_disproofs(&mut ctl_dl),
            Err(StopReason::Deadline)
        );
        let mut ctl_nb = Control::new(None, None, Some(1));
        assert_eq!(
            pos.certify_acyclic_unbounded_disproofs(&mut ctl_nb),
            Err(StopReason::NodeBudget)
        );
        let mut ctl_mb = Control::unlimited().with_memory_budget(1);
        assert_eq!(
            pos.certify_acyclic_unbounded_disproofs(&mut ctl_mb),
            Err(StopReason::MemoryBudget)
        );
    }

    #[test]
    fn finish_with_mudaai_returns_original_line_on_expired_deadline() {
        // Regression (Issue #117, corrected after PR #135): the line handed
        // to `finish_with_mudaai` is already verified, so a post-processing
        // timeout during the mudaai finish must return that line unchanged
        // as a (non-minimal) `Mate` -- never degrade a proven mate to
        // `Unknown`. `finish_with_mudaai` is exactly the function the
        // salvage path calls under the capped control. (PR #135's version
        // of this test asserted the opposite, defective behaviour.)
        let b = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let pv = vec![Move::from_usi("G*1b").unwrap()];
        let mut solver = DfpnSolver::new(1_000_000);
        let mut ctl = Control::new(None, Some(Instant::now() - Duration::from_millis(5)), None);
        match solver.finish_with_mudaai(&b, pv.clone(), false, 0, 0, &mut ctl) {
            DfpnResult::Mate {
                pv: out_pv,
                pv_minimal,
                ..
            } => {
                assert_eq!(out_pv, pv, "the verified line must be returned unchanged");
                assert!(!pv_minimal);
            }
            other => {
                panic!("expected Mate with the original line on expired deadline, got {other:?}")
            }
        }
    }

    #[test]
    fn finish_with_mudaai_returns_mate_on_future_deadline() {
        // The normal-case verdict is unchanged: with a future deadline the
        // mudaai finish still returns the correct (non-minimal) Mate.
        let b = Board::from_sfen("8k/9/8P/9/9/9/9/9/7R1 b G 1").unwrap();
        let pv = vec![Move::from_usi("G*1b").unwrap()];
        let mut solver = DfpnSolver::new(1_000_000);
        let mut ctl = Control::new(None, Some(Instant::now() + Duration::from_secs(60)), None);
        match solver.finish_with_mudaai(&b, pv.clone(), false, 0, 0, &mut ctl) {
            DfpnResult::Mate { pv: out_pv, .. } => {
                assert_eq!(out_pv, pv, "normal-case verdict must be unchanged");
            }
            other => panic!("expected Mate on future deadline, got {other:?}"),
        }
    }

    #[test]
    fn salvage_deadline_defaults_to_the_public_constant() {
        // Documents the knob contract: the default is `SALVAGE_DEADLINE_MS`
        // and `set_salvage_deadline_ms` overrides it (tests use 0 to make the
        // salvage deterministically exceed its cap).
        let mut solver = DfpnSolver::new(1_000);
        assert_eq!(solver.salvage_deadline_ms, SALVAGE_DEADLINE_MS);
        solver.set_salvage_deadline_ms(0);
        assert_eq!(solver.salvage_deadline_ms, 0);
    }

    #[test]
    fn solve_returns_initial_proof_when_refinement_times_out() {
        // End-to-end regression (Issue #117; defect found in PR #135 after
        // merge, made deterministic in Phase SH-6): when post-processing
        // (refinement) is cut short by a resource cap or deadline after a
        // verified proof has been obtained, `solve` must return the initial
        // proof as a non-minimal `Mate` -- never degrade it to `Unknown` --
        // and the deadline-salvage path must stay bounded by
        // `SALVAGE_DEADLINE_MS + margin`.
        //
        // Deterministic budget cutoff (debug & --release load-independent):
        // a `ProofDagOnly` solve of z010 registers the verified proof DAG in
        // `ppt`. Re-solving in `Full` mode with a tight deterministic
        // `visit_budget` large enough for the warm cache DAG check (~a few
        // hundred steps) but strictly below z010's Phase S minimization cost
        // deterministically interrupts `refine_mate` before `ExactMinimal`
        // regardless of CPU speed or release optimizations.
        let board =
            Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1")
                .unwrap();
        let mut solver = DfpnSolver::new(1_000_000);
        solver.set_solve_mode(SolveMode::ProofDagOnly);
        let (initial_pv, initial_ub) = match solver.solve(&board) {
            DfpnResult::Mate { pv, .. } => {
                let ub = solver
                    .last_proven_upper_bound()
                    .expect("setup solve must record proven upper bound");
                (pv, ub)
            }
            other => panic!("expected z010 Mate on the setup solve, got {other:?}"),
        };
        assert!(
            solver.proof_pieces_len() > 0,
            "the setup solve must register the verified proof in the cache"
        );
        let restore_steps = solver
            .last_proof_dag()
            .map(|d| d.len() as u64)
            .unwrap_or(500);
        // Budget enough for cache-hit DAG verification (~restore_steps * 4)
        // while far below full Phase S minimization on z010.
        let tight_budget = (restore_steps * 4).clamp(1_000, 4_000);
        solver.set_use_tt_engine(false);
        solver.set_solve_mode(SolveMode::Full);
        solver.set_visit_budget(tight_budget);
        match solver.solve(&board) {
            DfpnResult::Mate { pv, pv_minimal, .. } => {
                assert!(
                    !pv_minimal,
                    "the salvaged initial proof is not certified minimal (budget={tight_budget})"
                );
                assert!(
                    crate::solver::verify_pv_excl(&board, &pv),
                    "the returned line must be a genuine verified mate line"
                );
            }
            other => panic!("expected the initial proof salvaged as Mate, got {other:?}"),
        }

        // Also verify the deadline-expired salvage path deterministically:
        // calling `refine_mate` with an already-expired deadline must still
        // return the verified initial proof as non-minimal `Mate` within the
        // salvage cap.
        solver.set_visit_budget(1_000_000);
        solver.set_cancellation(None, Some(Instant::now() - Duration::from_millis(5)));
        let t0 = Instant::now();
        let res = solver.refine_mate(
            &board,
            initial_pv,
            ProvenBound::Known(initial_ub),
            0,
            0,
            None,
        );
        let elapsed = t0.elapsed();
        match res {
            DfpnResult::Mate { pv, pv_minimal, .. } => {
                assert!(
                    !pv_minimal,
                    "expired-deadline salvage must not claim minimal"
                );
                assert!(crate::solver::verify_pv_excl(&board, &pv));
            }
            other => panic!("expected expired-deadline salvage to return Mate, got {other:?}"),
        }
        let bound = Duration::from_millis(SALVAGE_DEADLINE_MS) + Duration::from_secs(2);
        assert!(
            elapsed <= bound,
            "salvage took {elapsed:?}, exceeding salvage cap + margin ({bound:?})"
        );
    }

    #[test]
    fn tt_disproof_transfer_cap_keeps_largest_certified_subtrees() {
        // Regression (Method A independent review, condition 2c): with
        // a cap below the exported count, exactly `cap` facts are
        // retained, in `amount`-descending order, and they are the
        // top-`cap` of the uncapped retention on the same position
        // (the search is deterministic under a fixed configuration).
        let b = Board::from_sfen("9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1").unwrap();

        let mut uncapped = DfpnSolver::new(10_000_000);
        uncapped.set_use_tt_engine(true);
        uncapped.set_tt_mb(4);
        uncapped.set_tt_disproof_transfer(true);
        let _ = uncapped.solve(&b);
        let total = uncapped.tt_disproof_facts_len();
        assert!(
            total > 3,
            "precondition: the position must export more than 3 facts, got {total}"
        );
        let full_amounts: Vec<u32> = uncapped
            .tt_disproof_facts
            .iter()
            .map(|f| f.amount)
            .collect();
        assert!(
            full_amounts.windows(2).all(|w| w[0] >= w[1]),
            "retained facts must be amount-descending: {full_amounts:?}"
        );

        let mut capped = DfpnSolver::new(10_000_000);
        capped.set_use_tt_engine(true);
        capped.set_tt_mb(4);
        capped.set_tt_disproof_transfer(true);
        capped.set_tt_disproof_transfer_cap(Some(3));
        let _ = capped.solve(&b);
        assert_eq!(capped.tt_disproof_facts_len(), 3);
        let capped_amounts: Vec<u32> = capped.tt_disproof_facts.iter().map(|f| f.amount).collect();
        assert_eq!(capped_amounts, full_amounts[..3]);
    }
}
