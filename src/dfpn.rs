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
/// Estimates are guidance, not facts: clamp them far below INF so an
/// inconsistent estimate (large dn with pn > 0) can never stall or
/// fabricate a parent's threshold decision.
const EST_CLAMP: u32 = 1_000_000;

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
    /// Arena indices on the current recursion stack; never selected
    /// for descent (cycle guard for the graph structure).
    on_path: std::collections::HashSet<usize>,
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
    /// Deepest path length reached during the last search.
    max_depth: usize,
    /// Wall time of the df-pn phase of the last `solve`, in
    /// milliseconds; the post-processing phases are excluded, so
    /// proof time and post time can be reported separately.
    last_proof_ms: u128,
    /// How often the GHI stopgap refused to share a
    /// history-dependent node during the last search.
    hd_unshared: u64,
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
    /// L1 bottleneck measurement (research/l1-measurement): when true,
    /// `l1_stats` and the parallel per-node vectors are populated.
    /// Measurement only; no search behaviour depends on them.
    l1: bool,
    l1_stats: L1Stats,
    /// Live in-degree per arena node (parallel to `nodes`).
    l1_indeg: Vec<u32>,
    /// Entry count per arena node (parallel to `nodes`).
    l1_node_visits: Vec<u32>,
    /// TT-engine L1 counters from the most recent TT solve.
    l1_tt_stats: Option<L1TtStats>,
    /// L2 factorized-measurement counters (Issue #19), same gate as L1.
    l2_stats: L2Stats,
    /// Per-node fate bits (Issue #19), parallel to `nodes`:
    /// bit 0 = read as a child in some aggregation, bit 1 = selected
    /// for descent at least once.
    l2_fate: Vec<u8>,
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

/// L1 bottleneck-measurement counters (2026-12-02, research/l1-measurement).
/// Measurement only: populated exclusively when `DfpnSolver::set_l1_enabled`
/// was called; no search behaviour depends on any of these values.
#[derive(Debug, Clone, Default)]
pub struct L1Stats {
    /// `make_child` invocations (child creation attempts).
    pub make_child_calls: u64,
    /// Creations that linked to an already-existing arena node.
    pub links_existing: u64,
    /// Links where the existing node was already proven (pn == 0).
    pub links_existing_proven: u64,
    /// Links where the existing node was already disproven (dn == 0).
    pub links_existing_disproven: u64,
    /// Creations registered in the graph index.
    pub created_registered: u64,
    /// Creations left unregistered because the position is a path repetition.
    pub created_unreg_repetition: u64,
    /// Creations left unregistered because sharing was blocked by the
    /// GHI stopgap (history-dependent existing node).
    pub created_unreg_hd: u64,
    /// Creations left unregistered because of a hash collision.
    pub created_unreg_collision: u64,
    /// `dfpn` entries into a node that was already expanded.
    pub node_revisits: u64,
    /// Unexpanded -> Expanded transitions.
    pub expansions: u64,
    /// `create_batch` calls.
    pub batch_calls: u64,
    /// Aggregation executions in the df-pn main loop.
    pub agg_passes: u64,
    /// Child (pn, dn) reads performed by aggregations.
    pub agg_edge_reads: u64,
    /// Aggregation reads of children whose live in-degree is >= 2
    /// (the summed component of these reads is the graph double-count
    /// exposure of df-pn aggregation).
    pub agg_shared_reads: u64,
    /// Selection-loop child skips due to the on-path cycle guard.
    pub cycle_guard_skips: u64,
    /// Descents into the selected child.
    pub descents: u64,
    /// Descents after which the child's (pn, dn) were unchanged.
    pub descents_no_change: u64,
    /// Main-loop completions whose result was history-dependent and
    /// therefore not stored to the transposition/dominance tables.
    pub tt_store_skipped_hd: u64,
    /// Main-loop completions returning a history-dependent disproof.
    pub hd_disproof_at_return: u64,
    /// Main-loop completions returning a history-dependent proof.
    pub hd_proof_at_return: u64,
    /// Periodic progress samples (every 50k visits).
    pub trace: Vec<L1TracePoint>,
}

/// One progress sample of the arena search.
#[derive(Debug, Clone, Copy, Default)]
pub struct L1TracePoint {
    pub visits: u64,
    pub arena: usize,
    pub proven: u64,
    pub disproven: u64,
    pub root_pn: u32,
    pub root_dn: u32,
    pub max_depth: usize,
}

/// TT-engine L1 counters captured from the most recent TT solve.
#[derive(Debug, Clone, Copy, Default)]
pub struct L1TtStats {
    pub lookups: u64,
    pub hits: u64,
    pub misses: u64,
    pub miss_after_eviction: u64,
    pub stores: u64,
    pub store_new: u64,
    pub store_replace_same_key: u64,
    pub evictions: u64,
    /// L2 re-derivation accounting (Issue #19), outermost episodes.
    pub rederive_episodes: u64,
    pub rederive_visits: u64,
    pub rederive_max: u64,
    pub rederive_b0: u64,
    pub rederive_b10: u64,
    pub rederive_b100: u64,
    pub rederive_b1000: u64,
    pub rederive_bbig: u64,
    pub rederive_episodes_all: u64,
    pub rederive_visits_gross: u64,
    pub tt_policy: u8,
}

/// Final-scan results and memory breakdown for the arena search,
/// computed by `DfpnSolver::l1_report` after a solve.
#[derive(Debug, Clone, Default)]
pub struct L1Report {
    pub nodes_len: usize,
    pub nodes_cap: usize,
    pub size_node: usize,
    pub size_board: usize,
    pub size_move: usize,
    pub size_dom_entry: usize,
    pub bytes_nodes_vec: usize,
    pub edges_len: usize,
    pub edges_cap: usize,
    pub bytes_edges: usize,
    pub moves_len: usize,
    pub moves_cap: usize,
    pub bytes_moves: usize,
    pub index_len: usize,
    pub index_cap: usize,
    pub bytes_index_est: usize,
    pub tt_len: usize,
    pub tt_cap: usize,
    pub bytes_tt_est: usize,
    pub dom_keys: usize,
    pub dom_entries: usize,
    pub bytes_dom: usize,
    pub proven_leaves_len: usize,
    pub bytes_proven_leaves: usize,
    pub and_inter_entries: usize,
    pub proof_dag_nodes: usize,
    pub proof_dag_bytes: usize,
    pub ppt_entries: usize,
    pub bytes_l1_aux: usize,
    /// Nodes with in-degree >= 2 in the final arena graph.
    pub shared_nodes: usize,
    pub max_indeg: usize,
    /// Sum of (in-degree - 1) over nodes with in-degree >= 1.
    pub redundant_edges: usize,
    /// Arena nodes not present in the graph index (duplicates).
    pub dup_nodes: usize,
    pub dup_nodes_proven: usize,
    pub dup_nodes_disproven: usize,
    pub hd_nodes_final: usize,
    pub proven_total: usize,
    pub disproven_total: usize,
    pub expanded_nodes: usize,
    pub unexpanded_nodes: usize,
    pub terminal_nodes: usize,
    /// Distinct arena nodes entered at least once.
    pub unique_visited: usize,
    pub max_node_visits: u32,
    pub nodes_visited_ge10: usize,
    pub nodes_visited_ge100: usize,
    // L2 fate classification of created arena nodes (Issue #19).
    /// Nodes whose state is Expanded at the end.
    pub fate_expanded: usize,
    /// Unexpanded, non-terminal nodes entered at least once.
    pub fate_visited_unexpanded: usize,
    /// Unexpanded, non-terminal nodes never entered but read at
    /// least once as a child in a parent's aggregation.
    pub fate_read_unexpanded: usize,
    /// Terminal nodes never entered.
    pub fate_terminal_unvisited: usize,
    /// Unexpanded, non-terminal nodes never entered and never read
    /// in any aggregation (pure frontier).
    pub fate_untouched: usize,
}

/// L2 factorized-measurement counters (2026-12-02, Issue #19).
/// Populated exclusively when `DfpnSolver::set_l1_enabled` was
/// called (same gate as L1); no search behaviour depends on any of
/// these values. Timers use `Instant` accumulation and therefore
/// inflate the measured sections; the inflation itself is estimated
/// by the L1 on/off comparison and reported alongside.
#[derive(Debug, Clone, Default)]
pub struct L2Stats {
    /// Time spent cloning the children Vec at the top of each
    /// df-pn main-loop iteration.
    pub t_child_clone_ns: u64,
    pub child_clone_calls: u64,
    /// Total (Move, usize) elements copied by those clones.
    pub child_clone_elems: u64,
    /// Time in the (pn, dn) aggregation loop over children.
    pub t_agg_ns: u64,
    /// Time in the history-dependence propagation scan over children.
    pub t_hd_scan_ns: u64,
    /// Time in the best-child + second-value selection scans.
    pub t_select_ns: u64,
    /// make_child: time cloning the parent Board.
    pub t_mc_parent_clone_ns: u64,
    /// make_child: time in `Board::apply` (clone + make_move).
    pub t_mc_apply_ns: u64,
    /// make_child: time in graph-index get/insert.
    pub t_mc_index_ns: u64,
    /// make_child: time evaluating the child (ppt excluded):
    /// TT lookup, dominance check, static eval, full estimate.
    pub t_mc_eval_ns: u64,
    /// make_child: time in the proof-pieces lookup.
    pub t_mc_ppt_ns: u64,
    /// make_child: `path.contains` invocations (linear scans).
    pub path_contains_calls: u64,
    /// Upper bound of elements scanned by those calls (path length
    /// at call time; `contains` may stop early on a hit).
    pub path_scan_elems: u64,
    /// Links (make_child returning an existing node) by the target
    /// node's state at link time.
    pub links_to_expanded: u64,
    pub links_to_unexpanded: u64,
    pub links_to_terminal: u64,
    /// Board clones at the expansion site (one per expansion).
    pub board_clones_expansion: u64,
    /// Board clones at the dfpn_inner exit TT-store site (one per
    /// non-history-dependent completion).
    pub board_clones_tt_store: u64,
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
    pub total_us: u64,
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
pub(crate) fn static_eval_and(parent: &Board, mv: Move, child: &Board, def_color: Color) -> (u32, u32) {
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
            && (mv.from.is_none() || moved_pc.is_some_and(|mp| piece_attacks_square(child, to, mp, ksq)))
        {
            pn += UNIT;
        }
    }
    (pn, dn)
}

/// O(1) df-pn+ initial `(pn, dn)` for a newly created OR node (`child_board`,
/// attacker to move after defender evasion `mv`).
pub(crate) fn static_eval_or(parent: &Board, mv: Move, child: &Board, def_color: Color) -> (u32, u32) {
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
        let dist = ksq.map_or(0, |k| (file_of(mv.to) - file_of(k)).abs().max((rank_of(mv.to) - rank_of(k)).abs()));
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
            on_path: std::collections::HashSet::new(),
            tt: HashMap::new(),
            dom: HashMap::new(),
            proven_leaves: HashMap::new(),
            path: Vec::new(),
            visits: 0,
            visit_budget,
            arena_cap: 3_000_000,
            aborted: false,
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
            delayed_interpositions: std::env::var("RT_DELAYED_INTER")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            and_inter_start: HashMap::new(),
            t_estimate_ns: 0,
            t_expand_ns: 0,
            t_apply_ns: 0,
            n_estimate: 0,
            n_links: 0,
            attacker_color: Color::Black,
            solve_mode: SolveMode::Full,
            est_nodes: 0,
            max_depth: 0,
            last_proof_ms: 0,
            hd_unshared: 0,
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
            use_tt_engine: std::env::var("RT_TT_ENGINE")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            tt_mb: std::env::var("RT_TT_MB")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(256),
            l1: false,
            l1_stats: L1Stats::default(),
            l1_indeg: Vec::new(),
            l1_node_visits: Vec::new(),
            l1_tt_stats: None,
            l2_stats: L2Stats::default(),
            l2_fate: Vec::new(),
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

    /// Enable L1 bottleneck measurement (research/l1-measurement).
    /// Also enables the `prof` timers (estimate / expand / apply split),
    /// which are part of the measured instrumentation overhead.
    pub fn set_l1_enabled(&mut self, on: bool) {
        self.l1 = on;
        if on {
            self.prof = true;
        }
    }

    pub fn l1_enabled(&self) -> bool {
        self.l1
    }

    pub fn l1_stats(&self) -> &L1Stats {
        &self.l1_stats
    }

    /// L2 factorized-measurement counters (Issue #19).
    pub fn l2_stats(&self) -> &L2Stats {
        &self.l2_stats
    }

    /// Mark a fate bit for an arena node (L2, Issue #19).
    fn l2_mark(&mut self, idx: usize, bit: u8) {
        if self.l2_fate.len() <= idx {
            self.l2_fate.resize(idx + 1, 0);
        }
        self.l2_fate[idx] |= bit;
    }

    pub fn l1_tt_stats(&self) -> Option<L1TtStats> {
        self.l1_tt_stats
    }

    /// Take one progress sample (called automatically every 50k visits
    /// while L1 is enabled, and once more from `l1_report` callers via
    /// the final arena state).
    fn l1_sample(&mut self) {
        let mut proven = 0u64;
        let mut disproven = 0u64;
        for n in &self.nodes {
            if n.pn == 0 {
                proven += 1;
            }
            if n.dn == 0 {
                disproven += 1;
            }
        }
        let (root_pn, root_dn) = self
            .nodes
            .first()
            .map(|n| (n.pn, n.dn))
            .unwrap_or((0, 0));
        self.l1_stats.trace.push(L1TracePoint {
            visits: self.visits,
            arena: self.nodes.len(),
            proven,
            disproven,
            root_pn,
            root_dn,
            max_depth: self.max_depth,
        });
    }

    /// Final scan + memory breakdown of the arena after a solve.
    /// Only meaningful when L1 was enabled for that solve.
    pub fn l1_report(&self) -> L1Report {
        let mut rep = L1Report {
            nodes_len: self.nodes.len(),
            nodes_cap: self.nodes.capacity(),
            size_node: std::mem::size_of::<Node>(),
            size_board: std::mem::size_of::<Board>(),
            size_move: std::mem::size_of::<Move>(),
            size_dom_entry: std::mem::size_of::<DomEntry>(),
            index_len: self.index.len(),
            index_cap: self.index.capacity(),
            tt_len: self.tt.len(),
            tt_cap: self.tt.capacity(),
            dom_keys: self.dom.len(),
            proven_leaves_len: self.proven_leaves.len(),
            and_inter_entries: self.and_inter_start.len(),
            proof_dag_nodes: self.proof_dag.len(),
            proof_dag_bytes: self.proof_dag.estimated_bytes(),
            ppt_entries: self.ppt.len(),
            ..Default::default()
        };
        rep.bytes_nodes_vec = rep.nodes_cap * rep.size_node;
        // HashMap byte figures are lower-bound estimates: capacity times
        // (key + value + 1 control byte); allocator/bucket overhead of
        // hashbrown is not included.
        rep.bytes_index_est = rep.index_cap * (8 + 8 + 1);
        rep.bytes_tt_est = rep.tt_cap * (8 + 8 + 1);
        let mut indeg = vec![0u32; self.nodes.len()];
        for n in &self.nodes {
            match &n.state {
                NodeState::Expanded { moves, children } => {
                    rep.expanded_nodes += 1;
                    rep.edges_len += children.len();
                    rep.edges_cap += children.capacity();
                    rep.moves_len += moves.len();
                    rep.moves_cap += moves.capacity();
                    for &(_, c) in children {
                        if c < indeg.len() {
                            indeg[c] += 1;
                        }
                    }
                }
                NodeState::Unexpanded => rep.unexpanded_nodes += 1,
                NodeState::Terminal => rep.terminal_nodes += 1,
            }
            if n.history_dependent {
                rep.hd_nodes_final += 1;
            }
            if n.pn == 0 {
                rep.proven_total += 1;
            }
            if n.dn == 0 {
                rep.disproven_total += 1;
            }
        }
        rep.bytes_edges = rep.edges_cap * std::mem::size_of::<(Move, usize)>();
        rep.bytes_moves = rep.moves_cap * rep.size_move;
        for &d in &indeg {
            if d >= 2 {
                rep.shared_nodes += 1;
            }
            if d >= 1 {
                rep.redundant_edges += (d - 1) as usize;
            }
            if d as usize > rep.max_indeg {
                rep.max_indeg = d as usize;
            }
        }
        let registered: std::collections::HashSet<usize> =
            self.index.values().copied().collect();
        rep.dup_nodes = rep.nodes_len - registered.len().min(rep.nodes_len);
        for (i, n) in self.nodes.iter().enumerate() {
            if !registered.contains(&i) {
                if n.pn == 0 {
                    rep.dup_nodes_proven += 1;
                }
                if n.dn == 0 {
                    rep.dup_nodes_disproven += 1;
                }
            }
        }
        rep.dom_entries = self.dom.values().map(|v| v.len()).sum();
        rep.bytes_dom = self.dom.capacity() * (8 + 24 + 1)
            + rep.dom_entries * rep.size_dom_entry;
        let pv_bytes: usize = self
            .proven_leaves
            .values()
            .map(|l| l.pv.capacity() * rep.size_move)
            .sum();
        rep.bytes_proven_leaves =
            self.proven_leaves.len() * (8 + std::mem::size_of::<ProvenLeaf>()) + pv_bytes;
        rep.bytes_l1_aux =
            (self.l1_indeg.capacity() + self.l1_node_visits.capacity()) * 4;
        for &v in &self.l1_node_visits {
            if v > 0 {
                rep.unique_visited += 1;
            }
            if v > rep.max_node_visits {
                rep.max_node_visits = v;
            }
            if v >= 10 {
                rep.nodes_visited_ge10 += 1;
            }
            if v >= 100 {
                rep.nodes_visited_ge100 += 1;
            }
        }
        // L2 fate classification (Issue #19): every created node is
        // counted in exactly one bucket, except terminal nodes that
        // were visited (derivable as terminal_nodes minus
        // fate_terminal_unvisited).
        for (i, n) in self.nodes.iter().enumerate() {
            let visited = i < self.l1_node_visits.len() && self.l1_node_visits[i] > 0;
            let agg_read = i < self.l2_fate.len() && (self.l2_fate[i] & 1) != 0;
            match &n.state {
                NodeState::Expanded { .. } => rep.fate_expanded += 1,
                NodeState::Terminal => {
                    if !visited {
                        rep.fate_terminal_unvisited += 1;
                    }
                }
                NodeState::Unexpanded => {
                    if visited {
                        rep.fate_visited_unexpanded += 1;
                    } else if agg_read {
                        rep.fate_read_unexpanded += 1;
                    } else {
                        rep.fate_untouched += 1;
                    }
                }
            }
        }
        rep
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

    pub fn set_disproof_seed_policy(&mut self, policy: DisproofSeedPolicy) {
        self.disproof_seed_policy = policy;
    }

    pub fn disproof_seed_policy(&self) -> DisproofSeedPolicy {
        self.disproof_seed_policy
    }

    pub fn set_disproof_seed_budget(&mut self, budget: Option<u64>) {
        self.disproof_seed_budget = budget;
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
        let t_total = Instant::now();
        let res = self.solve_inner(board);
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

    fn solve_inner(&mut self, board: &Board) -> DfpnResult {
        // A solver instance may be reused for another position: reset
        // all per-search state first. (Before this reset, a second
        // `solve` appended a new root but searched from index 0 --
        // the previous position's root -- and could return the
        // previous position's verdict. Review P0-4, 2026-12-01.)
        // Configuration (visit budget, arena cap, cancellation) is
        // deliberately preserved.
        self.nodes.clear();
        self.index.clear();
        self.on_path.clear();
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
        self.dominance_hits = 0;
        self.aborted = false;
        self.last_proof_ms = 0;
        self.last_proven_bound = None;
        self.last_timings = SolveTimings::default();
        self.t_estimate_ns = 0;
        self.t_expand_ns = 0;
        self.t_apply_ns = 0;
        self.n_estimate = 0;
        self.n_links = 0;
        self.l1_stats = L1Stats::default();
        self.l1_indeg.clear();
        self.l1_node_visits.clear();
        self.l1_tt_stats = None;
        self.l2_stats = L2Stats::default();
        self.l2_fate.clear();
        // The attacker is the side to move at the root; dominance
        // compares hands by this role (review round 2, P1-1).
        self.attacker_color = board.turn;
        // Proof-pieces reuse: a stored proof DAG whose used
        // attacker pieces are covered by the current hand, against
        // a defender hand no larger than at proof time, yields a
        // mating line and current-board upper bound for this position.
        {
            let t_root_pp = Instant::now();
            let mut root_ctl = Control::new(
                self.stop.as_deref(),
                self.deadline,
                Some(self.visit_budget.min(500_000)),
            );
            let lookup = self
                .ppt
                .lookup_dag_controlled(board, self.attacker_color, &mut root_ctl);
            match lookup {
                Ok(Some((vp, dag))) if verify_pv(board, &vp.pv) => {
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
                    let exact_dag = match check_proof_dag_for_controlled(
                        board,
                        &dag,
                        self.attacker_color,
                        &mut root_ctl,
                    ) {
                        Ok(true) => Some(dag),
                        Ok(false) => match specialize_proof_dag_for_controlled(
                            board,
                            &dag,
                            self.attacker_color,
                            &mut root_ctl,
                        ) {
                            Ok(Some(spec)) => match check_proof_dag_for_controlled(
                                board,
                                &spec,
                                self.attacker_color,
                                &mut root_ctl,
                            ) {
                                Ok(true) => Some(Arc::new(spec)),
                                Ok(false) => None,
                                Err(e) => {
                                    self.last_timings.root_pp_lookup_us =
                                        t_root_pp.elapsed().as_micros() as u64;
                                    if matches!(e, StopReason::Cancelled | StopReason::Deadline) {
                                        self.aborted = true;
                                        return DfpnResult::Unknown {
                                            visits: 0,
                                            nodes: 0,
                                        };
                                    }
                                    None
                                }
                            },
                            Ok(None) => None,
                            Err(e) => {
                                self.last_timings.root_pp_lookup_us =
                                    t_root_pp.elapsed().as_micros() as u64;
                                if matches!(e, StopReason::Cancelled | StopReason::Deadline) {
                                    self.aborted = true;
                                    return DfpnResult::Unknown {
                                        visits: 0,
                                        nodes: 0,
                                    };
                                }
                                None
                            }
                        },
                        Err(e) => {
                            self.last_timings.root_pp_lookup_us =
                                t_root_pp.elapsed().as_micros() as u64;
                            if matches!(e, StopReason::Cancelled | StopReason::Deadline) {
                                self.aborted = true;
                                return DfpnResult::Unknown {
                                    visits: 0,
                                    nodes: 0,
                                };
                            }
                            None
                        }
                    };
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
            return self.solve_inner_tt(board);
        }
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
        let t0 = Instant::now();
        self.dfpn(root, INF, INF);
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
                "profile: proof={:.4}s estimate={:.4}s ({} calls) expand_gen={:.4}s apply={:.4}s rest={:.4}s links={}",
                t_proof.as_secs_f64(), est, self.n_estimate, exp, app, rest, self.n_links
            );
        }
        self.last_proof_ms = t_proof.as_millis();
        self.last_timings.proof_search_us = t_proof.as_micros() as u64;
        if self.aborted {
            return DfpnResult::Unknown { visits, nodes };
        }
        let root_pn = self.nodes[root].pn;
        let root_dn = self.nodes[root].dn;
        if self.nodes[root].history_dependent && root_dn == 0 && !self.ghi_unsafe {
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
                    let mut post_ctl = Control::new(stop_arc.as_deref(), self.deadline, None);
                    let pv = match self.extract_pv(root, &mut post_ctl) {
                        Ok(Some(pv)) if verify_pv(board, &pv) => pv,
                        _ => {
                            self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                            return DfpnResult::Unknown { visits, nodes };
                        }
                    };
                    let Ok(bound) = self.proven_upper_bound(root, &mut post_ctl) else {
                        self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                        return DfpnResult::Unknown { visits, nodes };
                    };
                    self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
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
            self.populate_proof_pieces();
            let t_pv = Instant::now();
            let stop_arc = self.stop.clone();
            let mut post_ctl = Control::new(stop_arc.as_deref(), self.deadline, None);
            let pv = match self.extract_pv(root, &mut post_ctl) {
                Ok(Some(pv)) if verify_pv(board, &pv) => pv,
                _ => {
                    self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                    return DfpnResult::Unknown { visits, nodes };
                }
            };
            let Ok(bound) = self.proven_upper_bound(root, &mut post_ctl) else {
                self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                return DfpnResult::Unknown { visits, nodes };
            };
            self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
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
            self.refine_mate(board, pv, bound, visits, nodes)
        } else if root_dn == 0 {
            DfpnResult::NoMate { visits, nodes }
        } else {
            DfpnResult::Unknown { visits, nodes }
        }
    }

    fn solve_inner_tt(&mut self, board: &Board) -> DfpnResult {
        use crate::proof::verify_proof_dag_covering;
        use crate::tt_dfpn::{TtSolver, TtVerdict};

        let mut engine = TtSolver::new(self.tt_mb);
        engine.configure(
            self.use_dominance,
            self.delayed_interpositions,
            self.visit_budget,
            self.stop.clone(),
            self.deadline,
        );
        engine.set_l1(self.l1);
        let stats = engine.solve(board);
        if self.l1 {
            self.l1_tt_stats = Some(L1TtStats {
                lookups: stats.tt_lookups,
                hits: stats.tt_hits,
                misses: stats.tt_misses,
                miss_after_eviction: stats.tt_miss_after_eviction,
                stores: stats.tt_stores,
                store_new: stats.tt_store_new,
                store_replace_same_key: stats.tt_store_replace_same_key,
                evictions: stats.tt_evictions,
                rederive_episodes: stats.tt_rederive_episodes,
                rederive_visits: stats.tt_rederive_visits,
                rederive_max: stats.tt_rederive_max,
                rederive_b0: stats.tt_rederive_b0,
                rederive_b10: stats.tt_rederive_b10,
                rederive_b100: stats.tt_rederive_b100,
                rederive_b1000: stats.tt_rederive_b1000,
                rederive_bbig: stats.tt_rederive_bbig,
                rederive_episodes_all: stats.tt_rederive_episodes_all,
                rederive_visits_gross: stats.tt_rederive_visits_gross,
                tt_policy: stats.tt_policy,
            });
        }
        self.last_proof_ms = stats.proof_ms;
        self.last_timings.proof_search_us = stats.proof_us;
        self.max_depth = stats.max_depth;
        self.dominance_hits = stats.dom_proof_hits + stats.dom_disproof_hits;
        let visits = stats.visits;
        let nodes = stats.tt_entries;

        match stats.verdict {
            TtVerdict::NoMate => DfpnResult::NoMate { visits, nodes },
            TtVerdict::Unknown => {
                self.aborted = true;
                DfpnResult::Unknown { visits, nodes }
            }
            TtVerdict::Mate => {
                let t_pv = Instant::now();
                let stop_arc = self.stop.clone();
                let mut post_ctl = Control::new(stop_arc.as_deref(), self.deadline, None);
                let Ok(Some((dag, _root_id))) = engine.extract_proof_dag(board, &mut post_ctl)
                else {
                    self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                    self.aborted = post_ctl.is_aborted_externally();
                    return DfpnResult::Unknown { visits, nodes };
                };
                let Ok(true) = check_proof_dag_for_controlled(
                    board,
                    &dag,
                    self.attacker_color,
                    &mut post_ctl,
                ) else {
                    self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                    self.aborted = post_ctl.is_aborted_externally();
                    return DfpnResult::Unknown { visits, nodes };
                };
                let Ok(Some(vp)) =
                    verify_proof_dag_covering(board, &dag, self.attacker_color, &mut post_ctl)
                else {
                    self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                    self.aborted = post_ctl.is_aborted_externally();
                    return DfpnResult::Unknown { visits, nodes };
                };
                self.last_timings.pv_extract_us = t_pv.elapsed().as_micros() as u64;
                if !verify_pv(board, &vp.pv) {
                    return DfpnResult::Unknown { visits, nodes };
                }
                self.last_proven_bound = Some(vp.upper_bound);
                self.last_timings.proof_dag_nodes = dag.len();
                self.last_timings.proof_dag_bytes = dag.estimated_bytes();
                let dag_arc = Arc::new(dag);
                if self.solve_mode == SolveMode::ProofOnly {
                    return DfpnResult::Mate {
                        pv: vp.pv,
                        visits,
                        nodes,
                        pv_minimal: false,
                    };
                }
                self.last_covering_proof_dag = Some(Arc::clone(&dag_arc));
                self.last_proof_dag = Some(Arc::clone(&dag_arc));
                let _ = self.ppt.insert_dag_controlled(
                    board,
                    dag_arc,
                    self.attacker_color,
                    &mut post_ctl,
                );
                if self.solve_mode == SolveMode::ProofDagOnly {
                    return DfpnResult::Mate {
                        pv: vp.pv,
                        visits,
                        nodes,
                        pv_minimal: false,
                    };
                }
                self.refine_mate(board, vp.pv, ProvenBound::Known(vp.upper_bound), visits, nodes)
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
        let Ok((filtered, removed)) = crate::mudaai::filter_pv_controlled(board, &line, post_ctl)
        else {
            self.last_timings.mudaai_filter_us = t_mudaai.elapsed().as_micros() as u64;
            return DfpnResult::Unknown { visits, nodes };
        };
        if removed > 0 {
            let verified = crate::mudaai::verify_line_modulo_controlled(
                board, &filtered, board.turn, post_ctl,
            );
            self.last_timings.mudaai_filter_us = t_mudaai.elapsed().as_micros() as u64;
            match verified {
                Ok(true) => {
                    return DfpnResult::Mate {
                        pv: filtered,
                        visits,
                        nodes,
                        pv_minimal,
                    };
                }
                Ok(false) => {}
                Err(_) => return DfpnResult::Unknown { visits, nodes },
            }
        } else {
            self.last_timings.mudaai_filter_us = t_mudaai.elapsed().as_micros() as u64;
        }
        DfpnResult::Mate {
            pv: line,
            visits,
            nodes,
            pv_minimal,
        }
    }

    fn refine_mate(
        &mut self,
        board: &Board,
        pv: Vec<Move>,
        bound: ProvenBound,
        visits: u64,
        nodes: usize,
    ) -> DfpnResult {
        let stop_arc = self.stop.clone();
        let mut post_ctl = Control::new(stop_arc.as_deref(), self.deadline, None);
        if post_ctl.check_now().is_err() {
            return DfpnResult::Unknown { visits, nodes };
        }
        let mut fallback_pv = pv;
        if let ProvenBound::Known(ub) = bound {
            match self.minimization_policy {
                MinimizationPolicy::LegacyAndOr => {
                    let mut andor = crate::solver::Solver::new(self.visit_budget);
                    andor.set_exclude_mudaai(false);
                    andor.set_cancellation(self.stop.clone(), self.deadline);
                    let t_andor = Instant::now();
                    let andor_res = andor.solve(board, ub);
                    self.last_timings.refine_andor_us = t_andor.elapsed().as_micros() as u64;
                    match andor_res {
                        crate::solver::SolveResult::Mate { pv: pv2, .. } => {
                            return self.finish_with_mudaai(
                                board,
                                pv2,
                                true,
                                visits,
                                nodes,
                                &mut post_ctl,
                            );
                        }
                        crate::solver::SolveResult::Unknown { .. }
                            if post_ctl.check_now().is_err() =>
                        {
                            return DfpnResult::Unknown { visits, nodes };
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
                        let mut seed_ctl =
                            Control::new(stop_arc.as_deref(), self.deadline, Some(seed_budget));
                        let cert_res = self.certify_acyclic_unbounded_disproofs(&mut seed_ctl);
                        seed_used = seed_ctl.nodes_used();
                        match cert_res {
                            Ok(certified) => {
                                seeded_count = certified.len();
                                for idx in certified {
                                    bounds.record_certified_unbounded_disproof(
                                        &self.nodes[idx].board,
                                    );
                                }
                            }
                            Err(StopReason::Cancelled | StopReason::Deadline) => {
                                self.aborted = true;
                                return DfpnResult::Unknown { visits, nodes };
                            }
                            Err(StopReason::NodeBudget | StopReason::MemoryBudget) => {
                                seeded_count = 0;
                            }
                        }
                    }
                    // Use a dedicated Control for minimization so a NodeBudget / MemoryBudget
                    // sticky stop inside `seed_ctl` never aborts Phase S minimization, while
                    // accounting for the steps spent by seeding against `visit_budget`.
                    let mut min_ctl = Control::new(
                        stop_arc.as_deref(),
                        self.deadline,
                        Some(self.visit_budget.saturating_sub(seed_used)),
                    );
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
                            return self.finish_with_mudaai(
                                board,
                                pv2,
                                true,
                                visits,
                                nodes,
                                &mut post_ctl,
                            );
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
                            if matches!(
                                stop_reason,
                                Some(StopReason::Cancelled | StopReason::Deadline)
                            ) || post_ctl.check_now().is_err()
                            {
                                self.aborted = true;
                                return DfpnResult::Unknown { visits, nodes };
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
        self.finish_with_mudaai(board, fallback_pv, false, visits, nodes, &mut post_ctl)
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
        self.visits += 1;
        if self.l1 {
            if self.l1_node_visits.len() <= idx {
                self.l1_node_visits.resize(idx + 1, 0);
            }
            self.l1_node_visits[idx] += 1;
            if self.nodes[idx].state != NodeState::Unexpanded
                && self.nodes[idx].state != NodeState::Terminal
            {
                self.l1_stats.node_revisits += 1;
            }
            if self.visits.is_multiple_of(50_000) {
                self.l1_sample();
            }
        }
        if self.visits > self.visit_budget || self.nodes.len() > self.arena_cap {
            self.aborted = true;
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
        self.on_path.insert(idx);
        self.dfpn_inner(idx, thpn, thdn);
        self.on_path.remove(&idx);
        self.path.pop();
    }

    /// Dominance lookup (disproof direction): true when a stored
    /// no-mate position with the exact same board squares, side to move,
    /// and attacker role dominates `board` -- the attacker holds no more
    /// and the defender no less than there.
    fn dom_disproven(&self, board: &Board) -> bool {
        if !self.use_dominance {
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
        if self.l1 {
            self.l1_stats.make_child_calls += 1;
        }
        let t_mc_clone = if self.l1 { Some(Instant::now()) } else { None };
        let parent_board = self.nodes[parent].board.clone();
        if let Some(t) = t_mc_clone {
            self.l2_stats.t_mc_parent_clone_ns += t.elapsed().as_nanos() as u64;
        }
        let attacker = !self.nodes[parent].attacker;
        let t_app = if self.prof {
            Some(Instant::now())
        } else {
            None
        };
        let t_mc_apply = if self.l1 { Some(Instant::now()) } else { None };
        let child_board = parent_board.apply(mv);
        if let Some(t) = t_mc_apply {
            self.l2_stats.t_mc_apply_ns += t.elapsed().as_nanos() as u64;
        }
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
        if self.l1 {
            self.l2_stats.path_contains_calls += 1;
            self.l2_stats.path_scan_elems += self.path.len() as u64;
        }
        if !self.path.contains(&child_board.hash) {
            let t_idx = if self.l1 { Some(Instant::now()) } else { None };
            let existing_opt = self.index.get(&child_board.hash).copied();
            if let Some(t) = t_idx {
                self.l2_stats.t_mc_index_ns += t.elapsed().as_nanos() as u64;
            }
            if let Some(existing) = existing_opt {
                if self.nodes[existing].board != child_board
                    || self.nodes[existing].attacker != attacker
                {
                    hash_collision = true;
                } else if self.nodes[existing].history_dependent && !self.ghi_unsafe {
                    self.nodes[parent].history_dependent = true;
                    self.hd_unshared += 1;
                    share_blocked_hd = true;
                } else {
                    self.n_links += 1;
                    if self.l1 {
                        self.l1_stats.links_existing += 1;
                        if self.nodes[existing].pn == 0 {
                            self.l1_stats.links_existing_proven += 1;
                        }
                        if self.nodes[existing].dn == 0 {
                            self.l1_stats.links_existing_disproven += 1;
                        }
                        match &self.nodes[existing].state {
                            NodeState::Expanded { .. } => self.l2_stats.links_to_expanded += 1,
                            NodeState::Unexpanded => self.l2_stats.links_to_unexpanded += 1,
                            NodeState::Terminal => self.l2_stats.links_to_terminal += 1,
                        }
                    }
                    return existing;
                }
            }
        }
        // Proof-pieces reuse (before TT / dominance / estimation):
        // a stored proof DAG that transfers to this child's exact
        // position proves it on the spot, preserving its certificate.
        if self.l1 {
            self.l2_stats.path_contains_calls += 1;
            self.l2_stats.path_scan_elems += self.path.len() as u64;
        }
        let t_ppt = if self.l1 { Some(Instant::now()) } else { None };
        let ppt_entry = if self.path.contains(&child_board.hash) {
            None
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
        if let Some(t) = t_ppt {
            self.l2_stats.t_mc_ppt_ns += t.elapsed().as_nanos() as u64;
        }
        let cidx = self.nodes.len();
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
        if self.l1 {
            self.l2_stats.path_contains_calls += 1;
            self.l2_stats.path_scan_elems += self.path.len() as u64;
        }
        let t_eval = if self.l1 { Some(Instant::now()) } else { None };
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
        } else if let Some(&(tpn, tdn)) = self.tt.get(&child_board.hash) {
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
                    (pn, dn) =
                        static_eval_and(&parent_board, mv, &child_board, self.attacker_color.opp());
                }
            } else {
                (pn, dn) =
                    static_eval_or(&parent_board, mv, &child_board, self.attacker_color.opp());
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
        if let Some(t) = t_eval {
            self.l2_stats.t_mc_eval_ns += t.elapsed().as_nanos() as u64;
        }
        if self.l1 {
            self.l2_stats.path_contains_calls += 1;
            self.l2_stats.path_scan_elems += self.path.len() as u64;
            if self.path.contains(&child_board.hash) {
                self.l1_stats.created_unreg_repetition += 1;
            } else if share_blocked_hd {
                self.l1_stats.created_unreg_hd += 1;
            } else if hash_collision {
                self.l1_stats.created_unreg_collision += 1;
            } else {
                self.l1_stats.created_registered += 1;
            }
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
            let t_ins = if self.l1 { Some(Instant::now()) } else { None };
            self.index.insert(child_hash, cidx);
            if let Some(t) = t_ins {
                self.l2_stats.t_mc_index_ns += t.elapsed().as_nanos() as u64;
            }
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
        if self.l1 {
            self.l1_stats.batch_calls += 1;
        }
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
            if self.l1 {
                if self.l1_indeg.len() <= cidx {
                    self.l1_indeg.resize(cidx + 1, 0);
                }
                self.l1_indeg[cidx] += 1;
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
            if self.l1 {
                self.l2_stats.board_clones_expansion += 1;
            }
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
            if self.l1 {
                self.l1_stats.expansions += 1;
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
            let t_clone = if self.l1 { Some(Instant::now()) } else { None };
            let (moves_len, children) = match &self.nodes[idx].state {
                NodeState::Expanded { moves, children } => (moves.len(), children.clone()),
                _ => return,
            };
            if let Some(t) = t_clone {
                self.l2_stats.t_child_clone_ns += t.elapsed().as_nanos() as u64;
                self.l2_stats.child_clone_calls += 1;
                self.l2_stats.child_clone_elems += children.len() as u64;
            }
            let pending = moves_len - children.len();
            let eager_pending = if !attacker {
                self.and_inter_start
                    .get(&idx)
                    .copied()
                    .unwrap_or(moves_len)
                    .saturating_sub(children.len())
            } else {
                pending
            };
            let deferred_pending = pending.saturating_sub(eager_pending);

            // Aggregate over created children plus virtuals.
            if self.l1 {
                self.l1_stats.agg_passes += 1;
                self.l1_stats.agg_edge_reads += children.len() as u64;
                for &(_, c) in &children {
                    if c < self.l1_indeg.len() && self.l1_indeg[c] >= 2 {
                        self.l1_stats.agg_shared_reads += 1;
                    }
                    self.l2_mark(c, 1);
                }
            }
            let t_agg = if self.l1 { Some(Instant::now()) } else { None };
            let (pn_n, dn_n) = if attacker {
                let mut pn_min = if pending > 0 { 1 } else { INF };
                let mut dn_sum = pending as u32;
                for &(_, c) in &children {
                    if self.nodes[c].pn < pn_min {
                        pn_min = self.nodes[c].pn;
                    }
                    dn_sum = sat_add(dn_sum, self.nodes[c].dn);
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
                for &(_, c) in &children {
                    if self.nodes[c].dn < dn_min {
                        dn_min = self.nodes[c].dn;
                    }
                    pn_sum = sat_add(pn_sum, self.nodes[c].pn);
                }
                if deferred_pending > 0 && dn_min == INF {
                    dn_min = 1;
                }
                (pn_sum, dn_min)
            };
            if let Some(t) = t_agg {
                self.l2_stats.t_agg_ns += t.elapsed().as_nanos() as u64;
            }
            self.nodes[idx].pn = pn_n;
            self.nodes[idx].dn = dn_n;
            // History dependence propagates at every aggregation,
            // not only along the descended child: a child that became
            // history-dependent after this node linked it (through
            // another parent's exploration) marks this node too
            // (Phase 0-B propagation check).
            let t_hd = if self.l1 { Some(Instant::now()) } else { None };
            if children
                .iter()
                .any(|&(_, c)| self.nodes[c].history_dependent)
            {
                self.nodes[idx].history_dependent = true;
            }
            if let Some(t) = t_hd {
                self.l2_stats.t_hd_scan_ns += t.elapsed().as_nanos() as u64;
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
            let t_sel1 = if self.l1 { Some(Instant::now()) } else { None };
            for &(_, c) in &children {
                if self.nodes[c].state == NodeState::Terminal {
                    continue;
                }
                if self.on_path.contains(&c) {
                    if self.l1 {
                        self.l1_stats.cycle_guard_skips += 1;
                    }
                    continue; // graph cycle guard: never re-enter an ancestor
                }
                let k = key(self, c);
                if k < best_key {
                    best_key = k;
                    best = c;
                }
            }
            if let Some(t) = t_sel1 {
                self.l2_stats.t_select_ns += t.elapsed().as_nanos() as u64;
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
            let t_sel2 = if self.l1 { Some(Instant::now()) } else { None };
            for &(_, c) in &children {
                if c == best {
                    continue;
                }
                let k = key(self, c);
                if k < second_val {
                    second_val = k;
                }
            }
            if let Some(t) = t_sel2 {
                self.l2_stats.t_select_ns += t.elapsed().as_nanos() as u64;
            }
            let (bpn, bdn) = (self.nodes[best].pn, self.nodes[best].dn);
            let (thpn_c, thdn_c) = if attacker {
                (
                    thpn.min(second_val.saturating_add(1).min(INF)),
                    thdn - dn_n + bdn,
                )
            } else {
                (
                    thpn - pn_n + bpn,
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
            if self.l1 {
                self.l1_stats.descents += 1;
                self.l2_mark(best, 2);
                let before = (self.nodes[best].pn, self.nodes[best].dn);
                self.dfpn(best, thpn_c, thdn_c);
                if (self.nodes[best].pn, self.nodes[best].dn) == before {
                    self.l1_stats.descents_no_change += 1;
                }
            } else {
                self.dfpn(best, thpn_c, thdn_c);
            }
            if self.nodes[best].history_dependent {
                self.nodes[idx].history_dependent = true;
            }
        }

        // Store to the transposition table and the dominance index
        // unless the result depended on the current path (repetition
        // leaves). Only proven disproofs (dn == 0) are filed in `dom`.
        if self.l1 && self.nodes[idx].history_dependent {
            self.l1_stats.tt_store_skipped_hd += 1;
            if self.nodes[idx].dn == 0 {
                self.l1_stats.hd_disproof_at_return += 1;
            }
            if self.nodes[idx].pn == 0 {
                self.l1_stats.hd_proof_at_return += 1;
            }
        }
        if !self.nodes[idx].history_dependent {
            if self.l1 {
                self.l2_stats.board_clones_tt_store += 1;
            }
            let board = self.nodes[idx].board.clone();
            let v = (self.nodes[idx].pn, self.nodes[idx].dn);
            self.tt.insert(board.hash, v);
            if self.use_dominance && v.1 == 0 {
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
    fn populate_proof_pieces(&mut self) {
        let pool = self.visit_budget.min(2_000_000);
        let stop_arc = self.stop.clone();
        let deadline = self.deadline;
        let mut ctl = Control::new(stop_arc.as_deref(), deadline, Some(pool));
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
                let rebuild_deadline = match (deadline, self.root_rebuild_budget.max_ms) {
                    (Some(d), Some(ms)) => Some(d.min(Instant::now() + Duration::from_millis(ms))),
                    (None, Some(ms)) => Some(Instant::now() + Duration::from_millis(ms)),
                    (d, None) => d,
                };
                let mut rebuild_ctl = Control::new(
                    stop_arc.as_deref(),
                    rebuild_deadline,
                    Some(self.root_rebuild_budget.max_nodes),
                );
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
                    let mut verify_ctl = Control::new(stop_arc.as_deref(), deadline, Some(pool));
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
                }
            }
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
        match solver.refine_mate(&b, pv.clone(), ProvenBound::Unknown, 5, 10) {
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
        match solver.refine_mate(&b, pv, ProvenBound::Known(1), 5, 10) {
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
}
