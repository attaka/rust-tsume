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

use crate::board::{Board, Move, Z_SQ, Z_TURN};
use crate::piece::Color;
use crate::movegen::{checking_moves, evasion_moves, is_mated};
use crate::proof::{build_proof_for_controlled, check_proof_for, check_proof_for_cancellable, Proof};
use crate::proofpieces::ProofPieces;
use crate::solver::{verify_pv, verify_pv_for};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

pub const INF: u32 = 1_000_000_000;

/// Children created per batch by delayed expansion.
const BATCH: usize = 6;
/// Depth (plies) and node budget of the initial-estimation search.
const EST_DEPTH: usize = 3;
const EST_BUDGET: u64 = 1200;
/// Estimates are guidance, not facts: clamp them far below INF so an
/// inconsistent estimate (large dn with pn > 0) can never stall or
/// fabricate a parent's threshold decision.
const EST_CLAMP: u32 = 1_000_000;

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

/// One dominance-index entry: a position's hands and last stored
/// (pn, dn), filed under the board-only key.
#[derive(Clone)]
struct DomEntry {
    atk: [u8; 7],
    def: [u8; 7],
    pn: u32,
    dn: u32,
}

pub struct DfpnSolver {
    nodes: Vec<Node>,
    /// Graph index: full position hash -> arena index. Every created
    /// node is registered here except path-repetition leaves.
    index: HashMap<u64, usize>,
    /// Arena indices on the current recursion stack; never selected
    /// for descent (cycle guard for the graph structure).
    on_path: std::collections::HashSet<usize>,
    tt: HashMap<u64, (u32, u32)>,
    dom: HashMap<u64, Vec<DomEntry>>,
    /// Mating lines for nodes proven by the estimation search, used by
    /// PV extraction (the nodes themselves stay unexpanded).
    /// A proven line for a node, with the proof's plies bound kept
    /// separately (Phase 0.1-2): the line is one defence's witness,
    /// the bound is the longest line of the proof behind it. The
    /// two are different quantities and must not be conflated --
    /// bounded re-searches and rebuilds use the bound, PV
    /// presentation uses the line.
    proof_pv: HashMap<usize, (Vec<Move>, usize)>,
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
    /// ProofOnly mode (LONG_MATE_ROADMAP Phase 1): return the df-pn
    /// verdict and its raw PV, skipping the minimal-length
    /// confirmation and the mudaai post-processing, so proof ability
    /// and shortest-line ability are measured separately.
    proof_only: bool,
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
    /// Proof-pieces cache (証明駒): persists across `solve` calls
    /// on this instance, unlike the per-search state above.
    ppt: ProofPieces,
}

fn sat_add(a: u32, b: u32) -> u32 {
    a.saturating_add(b).min(INF)
}

fn gen_moves(board: &Board, attacker: bool) -> Vec<Move> {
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

/// Bounded AND/OR used for initial estimation. Returns
/// (pn, dn, mate_line, path_dependent). (0, INF, Some(line)) is an
/// exact mate proof within `depth`; (INF, 0, None) is exact no-mate
/// unless `path_dependent` (a repetition leaf contributed). Any other
/// pair is a frontier estimate, clamped to EST_CLAMP.
fn estimate(
    board: &Board,
    attacker: bool,
    depth: usize,
    budget: &mut u64,
    path: &mut Vec<u64>,
) -> (u32, u32, Option<Vec<Move>>, bool) {
    if *budget == 0 {
        return (1, 1, None, false);
    }
    *budget -= 1;
    if path.contains(&board.hash) {
        return (INF, 0, None, true);
    }
    let moves = gen_moves(board, attacker);
    if moves.is_empty() {
        return if attacker {
            (INF, 0, None, false)
        } else {
            (0, INF, Some(Vec::new()), false)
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
        let mut proven: Option<Vec<Move>> = None;
        for mv in moves {
            let cb = board.apply(mv);
            let (cpn, cdn, cpv, cpd) = estimate(&cb, false, depth - 1, budget, path);
            path_dep |= cpd;
            if cpn == 0 {
                let mut line = vec![mv];
                if let Some(mut rest) = cpv {
                    line.append(&mut rest);
                }
                proven = Some(line);
                break;
            }
            if cpn < pn {
                pn = cpn;
            }
            dn = sat_add(dn, cdn);
        }
        match proven {
            Some(line) => (0, INF, Some(line), path_dep),
            None => (
                pn.clamp(1, EST_CLAMP),
                dn.clamp(1, EST_CLAMP),
                None,
                path_dep,
            ),
        }
    } else {
        let mut pn = 0u32;
        let mut dn = INF;
        let mut disproven = false;
        let mut all_proven = true;
        let mut longest: Option<Vec<Move>> = None;
        for mv in moves {
            let cb = board.apply(mv);
            let (cpn, cdn, cpv, cpd) = estimate(&cb, true, depth - 1, budget, path);
            path_dep |= cpd;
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
                let mut line = vec![mv];
                if let Some(mut rest) = cpv {
                    line.append(&mut rest);
                }
                if longest.as_ref().map_or(true, |l| line.len() > l.len()) {
                    longest = Some(line);
                }
            } else {
                all_proven = false;
            }
        }
        if disproven {
            (INF, 0, None, path_dep)
        } else if all_proven {
            (0, INF, longest, path_dep)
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
            proof_pv: HashMap::new(),
            path: Vec::new(),
            visits: 0,
            visit_budget,
            arena_cap: 3_000_000,
            aborted: false,
            stop: None,
            deadline: None,
            prof: std::env::var_os("RT_DFPN_PROFILE").is_some(),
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
            t_estimate_ns: 0,
            t_expand_ns: 0,
            t_apply_ns: 0,
            n_estimate: 0,
            n_links: 0,
            attacker_color: Color::Black,
            proof_only: false,
            est_nodes: 0,
            max_depth: 0,
            last_proof_ms: 0,
            hd_unshared: 0,
            ghi_unsafe: false,
            ppt: ProofPieces::new(),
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

    /// Configure the initial estimation (depth in plies, node
    /// budget per estimation, lazy = estimate on first visit
    /// instead of at child creation).
    pub fn set_est_config(&mut self, depth: usize, budget: u64, lazy: bool) {
        self.est_depth = depth;
        self.est_budget = budget;
        self.est_lazy = lazy;
    }

    pub fn set_proof_only(&mut self, on: bool) {
        self.proof_only = on;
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

    pub fn set_arena_cap(&mut self, cap: usize) {
        self.arena_cap = cap;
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
        self.proof_pv.clear();
        self.path.clear();
        self.visits = 0;
        self.est_nodes = 0;
        self.max_depth = 0;
        self.hd_unshared = 0;
        self.aborted = false;
        // The attacker is the side to move at the root; dominance
        // compares hands by this role (review round 2, P1-1).
        self.attacker_color = board.turn;
        // Proof-pieces reuse: a stored proof tree whose used
        // attacker pieces are covered by the current hand, against
        // a defender hand no larger than at proof time, yields a
        // mating line for this exact position.
        if let Some((line, tree_plies)) = self.ppt.lookup(board, self.attacker_color) {
            if verify_pv(board, &line) {
                self.last_proof_ms = 0;
                if self.proof_only {
                    return DfpnResult::Mate {
                        pv: line,
                        visits: 0,
                        nodes: 0,
                        pv_minimal: false,
                    };
                }
                // Normal mode: the cached proof settles the verdict,
                // but the presented line goes through the same
                // refinement as a fresh proof (shortest re-search +
                // mudaai filtering). Proof reuse and line generation
                // are separate concerns -- returning the raw
                // extracted line here made the same position report
                // different lengths on its first and second solve
                // (review round 3, P1). The refinement bound is the
                // tree's longest line, not the extracted line's
                // length: the extracted line follows one defence and
                // can be shorter than the position's strict mate
                // length, which would make the bounded re-search
                // fail on a valid proof (plan 0-4).
                return self.refine_mate(board, line, tree_plies, 0, 0);
            }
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
                "profile: proof={:.2}s estimate={:.2}s ({} calls) expand_gen={:.2}s apply={:.2}s rest={:.2}s links={}",
                t_proof.as_secs_f64(), est, self.n_estimate, exp, app, rest, self.n_links
            );
        }
        self.last_proof_ms = t_proof.as_millis();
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
        if self.proof_only {
            // LONG_MATE_ROADMAP Phase 1: verdict and raw df-pn line
            // only -- no minimal-length confirmation, no mudaai
            // filtering. Proof ability is measured on its own. The
            // one mating line is still verified (a path-independent
            // check of a single line, not a re-search).
            return match (root_pn, root_dn) {
                (0, _) => match self.extract_pv(root) {
                    Some(pv) if verify_pv(board, &pv) => DfpnResult::Mate {
                        pv,
                        visits,
                        nodes,
                        pv_minimal: false,
                    },
                    _ => DfpnResult::Unknown { visits, nodes },
                },
                (_, 0) => DfpnResult::NoMate { visits, nodes },
                _ => DfpnResult::Unknown { visits, nodes },
            };
        }
        if root_pn == 0 {
            self.populate_proof_pieces();
            match self.extract_pv(root) {
                Some(pv) if verify_pv(board, &pv) => {
                    let bound = pv.len();
                    self.refine_mate(board, pv, bound, visits, nodes)
                }
                _ => DfpnResult::Unknown { visits, nodes },
            }
        } else if root_dn == 0 {
            DfpnResult::NoMate { visits, nodes }
        } else {
            DfpnResult::Unknown { visits, nodes }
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
    fn refine_mate(
        &mut self,
        board: &Board,
        pv: Vec<Move>,
        bound: usize,
        visits: u64,
        nodes: usize,
    ) -> DfpnResult {
        let mut andor = crate::solver::Solver::new(self.visit_budget);
        andor.set_exclude_mudaai(false);
        andor.set_cancellation(self.stop.clone(), self.deadline);
        match andor.solve(board, bound) {
            crate::solver::SolveResult::Mate { pv: pv2, .. } => {
                let (filtered, removed) = crate::mudaai::filter_pv(board, &pv2);
                if removed > 0 && crate::mudaai::verify_line_modulo(board, &filtered) {
                    DfpnResult::Mate {
                        pv: filtered,
                        visits,
                        nodes,
                        pv_minimal: true,
                    }
                } else {
                    DfpnResult::Mate {
                        pv: pv2,
                        visits,
                        nodes,
                        pv_minimal: true,
                    }
                }
            }
            _ => {
                // Refinement failed: fall back to the proven line
                // with futile-interposition pairs filtered out
                // (verified modulo mudaai), rather than presenting
                // a line that still contains them.
                let (filtered, removed) = crate::mudaai::filter_pv(board, &pv);
                if removed > 0 && crate::mudaai::verify_line_modulo(board, &filtered) {
                    DfpnResult::Mate {
                        pv: filtered,
                        visits,
                        nodes,
                        pv_minimal: false,
                    }
                } else {
                    DfpnResult::Mate {
                        pv,
                        visits,
                        nodes,
                        pv_minimal: false,
                    }
                }
            }
        }
    }

    fn dfpn(&mut self, idx: usize, thpn: u32, thdn: u32) {
        self.visits += 1;
        if self.visits > self.visit_budget || self.nodes.len() > self.arena_cap {
            self.aborted = true;
            return;
        }
        if self.visits % 1024 == 0 && self.cancelled() {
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
    /// no-mate position with the same board dominates `board` -- the
    /// attacker holds no more and the defender no less than there.
    fn dom_disproven(&self, board: &Board) -> bool {
        let Some(entries) = self.dom.get(&board_key(board)) else {
            return false;
        };
        let atk = board.hand(self.attacker_color);
        let def = board.hand(self.attacker_color.opp());
        entries.iter().any(|e| {
            e.dn == 0
                && atk.iter().zip(e.atk.iter()).all(|(c, s)| c <= s)
                && def.iter().zip(e.def.iter()).all(|(c, s)| c >= s)
        })
    }

    /// Run the initial estimation once, with profiling and node
    /// accounting. `path` holds the ancestors of `board`
    /// (excluding `board` itself).
    fn run_estimate(
        &mut self,
        board: &Board,
        attacker: bool,
        path: Vec<u64>,
    ) -> (u32, u32, Option<Vec<Move>>, bool) {
        let mut budget = self.est_budget;
        let mut path = path;
        let t_est = if self.prof { Some(Instant::now()) } else { None };
        let r = estimate(board, attacker, self.est_depth, &mut budget, &mut path);
        self.est_nodes += self.est_budget - budget;
        if let Some(t) = t_est {
            self.t_estimate_ns += t.elapsed().as_nanos() as u64;
            self.n_estimate += 1;
        }
        r
    }

    /// Interpret an estimation result for node `idx` as
    /// (pn, dn, terminal, history_dependent). A proven line is
    /// stored into `proof_pv` as a side effect.
    fn apply_estimate(
        &mut self,
        idx: usize,
        r: &(u32, u32, Option<Vec<Move>>, bool),
    ) -> (u32, u32, bool, bool) {
        let (epn, edn, epv, epd) = r;
        if *epn == 0 {
            if let Some(line) = epv {
                let n = line.len();
                self.proof_pv.insert(idx, (line.clone(), n));
                return (0, INF, true, *epd);
            }
            return (*epn, *edn, false, *epd);
        }
        if *epn == INF && *edn == 0 && !*epd {
            return (INF, 0, true, false);
        }
        (*epn, *edn, false, *epd)
    }

    /// Create the child node for `mv` played in node `parent`, with
    /// its initial (pn, dn) from, in order: path repetition, the
    /// transposition table, dominance (disproof only), and the
    /// initial-estimation search.
    fn make_child(&mut self, parent: usize, mv: Move) -> usize {
        let parent_board = self.nodes[parent].board.clone();
        let attacker = !self.nodes[parent].attacker;
        let t_app = if self.prof { Some(Instant::now()) } else { None };
        let child_board = parent_board.apply(mv);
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
        if !self.path.contains(&child_board.hash) {
            if let Some(&existing) = self.index.get(&child_board.hash) {
                if self.nodes[existing].history_dependent && !self.ghi_unsafe {
                    self.nodes[parent].history_dependent = true;
                    self.hd_unshared += 1;
                    share_blocked_hd = true;
                } else {
                    self.n_links += 1;
                    return existing;
                }
            }
        }
        // Proof-pieces reuse (before TT / dominance / estimation):
        // a stored proof tree that transfers to this child's exact
        // position proves it on the spot, with a presentable line.
        let ppt_line = if self.path.contains(&child_board.hash) {
            None
        } else {
            // The line may start with a defender move (the child is
            // a defender-to-move node whose stored tree starts with
            // a Defend node), so verify it role-explicitly -- the
            // attacker-start `verify_pv` would reject every such
            // line on parity alone (plan 0-2).
            self.ppt
                .lookup(&child_board, self.attacker_color)
                .filter(|(line, _)| verify_pv_for(&child_board, line, self.attacker_color))
        };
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
        let mut register = !share_blocked_hd;
        if self.path.contains(&child_board.hash) {
            pn = INF;
            dn = 0;
            terminal = true;
            hist = true;
            register = false;
        } else if let Some(entry) = ppt_line {
            pn = 0;
            dn = INF;
            terminal = true;
            self.proof_pv.insert(cidx, entry);
        } else if let Some(&(tpn, tdn)) = self.tt.get(&child_board.hash) {
            pn = tpn;
            dn = tdn;
            if pn == 0 && self.est_lazy {
                // Defer the line-recovery estimation to the first
                // visit (it may never be needed).
                estimated = false;
            } else if pn == 0 {
                // Proven by an earlier visit, but this node has no
                // subtree to extract a line from. Try to recover the
                // line with the estimation search; if that fails the
                // node stays unexpanded and PV extraction completes
                // the proof on demand.
                let r = self.run_estimate(&child_board, attacker, self.path.clone());
                if r.0 == 0 {
                    if let Some(line) = r.2 {
                        let n = line.len();
                        self.proof_pv.insert(cidx, (line, n));
                        terminal = true;
                    }
                }
            }
        } else if self.dom_disproven(&child_board) {
            pn = INF;
            dn = 0;
            terminal = true;
        } else if self.est_lazy {
            // Lazy estimation: keep pn = dn = 1 for now; the
            // detailed estimation runs on first visit.
            estimated = false;
        } else {
            let r = self.run_estimate(&child_board, attacker, self.path.clone());
            let (p2, d2, t2, h2) = self.apply_estimate(cidx, &r);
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
    /// node `idx`, in move order.
    fn create_batch(&mut self, idx: usize) {
        for _ in 0..BATCH {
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
                        if let Some(line) = r.2 {
                            let n = line.len();
                            self.proof_pv.insert(idx, (line, n));
                            self.nodes[idx].state = NodeState::Terminal;
                        }
                    }
                    return;
                }
                let board = self.nodes[idx].board.clone();
                let attacker = self.nodes[idx].attacker;
                let seed = self.path[..self.path.len().saturating_sub(1)].to_vec();
                let r = self.run_estimate(&board, attacker, seed);
                let (pn, dn, terminal, hist) = self.apply_estimate(idx, &r);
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
            let t_exp = if self.prof { Some(Instant::now()) } else { None };
            let moves = gen_moves(&board, attacker);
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
            self.nodes[idx].state = NodeState::Expanded {
                moves,
                children: Vec::new(),
            };
            self.create_batch(idx);
        }

        // Main loop. Uncreated children count as virtual pn = dn = 1.
        loop {
            if self.aborted {
                return;
            }
            let attacker = self.nodes[idx].attacker;
            let (moves_len, children) = match &self.nodes[idx].state {
                NodeState::Expanded { moves, children } => (moves.len(), children.clone()),
                _ => return,
            };
            let pending = moves_len - children.len();

            // Aggregate over created children plus virtuals.
            let mut pn_n = 0u32;
            let mut dn_n = 0u32;
            if attacker {
                let mut pn_min = if pending > 0 { 1 } else { INF };
                let mut dn_sum = pending as u32;
                for &(_, c) in &children {
                    if self.nodes[c].pn < pn_min {
                        pn_min = self.nodes[c].pn;
                    }
                    dn_sum = sat_add(dn_sum, self.nodes[c].dn);
                }
                pn_n = pn_min;
                dn_n = dn_sum;
            } else {
                let mut dn_min = if pending > 0 { 1 } else { INF };
                let mut pn_sum = pending as u32;
                for &(_, c) in &children {
                    if self.nodes[c].dn < dn_min {
                        dn_min = self.nodes[c].dn;
                    }
                    pn_sum = sat_add(pn_sum, self.nodes[c].pn);
                }
                pn_n = pn_sum;
                dn_n = dn_min;
            }
            self.nodes[idx].pn = pn_n;
            self.nodes[idx].dn = dn_n;
            // History dependence propagates at every aggregation,
            // not only along the descended child: a child that became
            // history-dependent after this node linked it (through
            // another parent's exploration) marks this node too
            // (Phase 0-B propagation check).
            if children
                .iter()
                .any(|&(_, c)| self.nodes[c].history_dependent)
            {
                self.nodes[idx].history_dependent = true;
            }
            if pn_n >= thpn || dn_n >= thdn {
                break;
            }

            // Best expandable child by the selection key (OR: pn,
            // AND: dn), and the second-smallest key over all created
            // children and the virtual value.
            let key = |s: &Self, c: usize| if attacker { s.nodes[c].pn } else { s.nodes[c].dn };
            let mut best = usize::MAX;
            let mut best_key = INF;
            for &(_, c) in &children {
                if self.nodes[c].state == NodeState::Terminal {
                    continue;
                }
                if self.on_path.contains(&c) {
                    continue; // graph cycle guard: never re-enter an ancestor
                }
                let k = key(self, c);
                if k < best_key {
                    best_key = k;
                    best = c;
                }
            }
            // While uncreated children pin the node's value (their
            // virtual 1 is at least as good as every created child),
            // creating more of them is the productive step.
            if pending > 0 && (best == usize::MAX || best_key > 1) {
                self.create_batch(idx);
                continue;
            }
            if best == usize::MAX {
                break; // nothing expandable and nothing pending
            }
            let mut second_val = if pending > 0 { 1 } else { INF };
            for &(_, c) in &children {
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
                // thresholds (possible only while virtual children pin
                // the aggregates); create more children if any remain.
                if pending > 0 {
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
        // leaves).
        if !self.nodes[idx].history_dependent {
            let board = self.nodes[idx].board.clone();
            let v = (self.nodes[idx].pn, self.nodes[idx].dn);
            self.tt.insert(board.hash, v);
            let entries = self.dom.entry(board_key(&board)).or_default();
            let entry = DomEntry {
                atk: *board.hand(self.attacker_color),
                def: *board.hand(self.attacker_color.opp()),
                pn: v.0,
                dn: v.1,
            };
            if let Some(old) = entries
                .iter_mut()
                .find(|e| e.atk == entry.atk && e.def == entry.def)
            {
                *old = entry;
            } else if entries.len() < 16 {
                entries.push(entry);
            } else if entry.dn == 0 || entry.pn == 0 {
                entries[0] = entry;
            }
        }
    }

    /// Length of the PV below `idx` in a proven tree (attacker minimises,
    /// defender maximises).
    fn pv_len(
        &self,
        idx: usize,
        memo: &mut HashMap<usize, usize>,
        visiting: &mut std::collections::HashSet<usize>,
    ) -> usize {
        if let Some(&v) = memo.get(&idx) {
            return v;
        }
        if !visiting.insert(idx) {
            // Graph cycle in the proof DAG (possible only through
            // history-dependent proofs): report "avoid" so callers
            // prefer an acyclic witness.
            return usize::MAX;
        }
        if let Some(pv) = self.proof_pv.get(&idx) {
            let v = pv.0.len();
            memo.insert(idx, v);
            return v;
        }
        let node = &self.nodes[idx];
        let v = match &node.state {
            NodeState::Expanded { children, .. } => {
                if node.attacker {
                    children
                        .iter()
                        .filter(|&&(_, c)| self.nodes[c].pn == 0)
                        .map(|&(_, c)| 1usize.saturating_add(self.pv_len(c, memo, visiting)))
                        .min()
                        .unwrap_or(0)
                } else {
                    children
                        .iter()
                        .filter(|&&(_, c)| self.nodes[c].pn == 0)
                        .map(|&(_, c)| 1usize.saturating_add(self.pv_len(c, memo, visiting)))
                        .max()
                        .unwrap_or(0)
                }
            }
            _ => 0,
        };
        visiting.remove(&idx);
        memo.insert(idx, v);
        v
    }

    /// After a successful proof, harvest proof trees from the
    /// arena into the proof-pieces cache. A node contributes when
    /// it is proven (pn = 0), not history-dependent, and fully
    /// expanded; the extracted tree is validated with the
    /// independent checker before it is stored, so arena quirks
    /// can never poison the cache.
    fn populate_proof_pieces(&mut self) {
        // One shared budget pool for the whole harvest, integrated
        // with the search's own limits (review round 3, P1): the
        // arena walk, the per-node exhaustive rebuilds and the root
        // fallback all draw from it, and cancellation / deadline
        // stop the harvest. The exhaustive builders do not report
        // their node usage, so each builder call is charged its
        // full allowance. The walk is capped at half the pool so it
        // cannot starve the root fallback -- the root entry is the
        // one reuse depends on most, and an early version of this
        // split let the walk drain the whole pool and silently
        // dropped the root (caught by the z076 reuse test).
        let pool: u32 = self.visit_budget.min(2_000_000) as u32;
        let walk_cap = pool / 2;
        let mut budget: u32 = walk_cap;
        let mut inserted = 0;
        for idx in 0..self.nodes.len() {
            if inserted >= 256 || budget == 0 {
                break;
            }
            if idx % 32 == 0 && self.cancelled() {
                break;
            }
            if self.nodes[idx].pn != 0 || self.nodes[idx].history_dependent {
                continue;
            }
            if let Some(tree) = self.extract_arena_proof(idx, 0, &mut budget) {
                let board = self.nodes[idx].board.clone();
                match check_proof_for_cancellable(
                    &board,
                    &tree,
                    self.attacker_color,
                    self.stop.as_deref(),
                    self.deadline,
                ) {
                    Some(true) => {
                        self.ppt.insert(&board, tree, self.attacker_color);
                        inserted += 1;
                    }
                    Some(false) => {}
                    None => break, // cancelled mid-harvest
                }
            }
        }
        // The root (arena index 0) matters most: if the arena walk
        // could not rebuild its tree (deep subtrees proven through
        // shared nodes), fall back to the exhaustive builder,
        // bounded by the df-pn line's length.
        let root_board = self.nodes[0].board.clone();
        let fallback_allowance = pool - (walk_cap - budget);
        if !self.ppt.has(&root_board, self.attacker_color)
            && fallback_allowance > 0
            && !self.cancelled()
        {
            if let Some(line) = self.extract_pv(0) {
                let outcome = build_proof_for_controlled(
                    &root_board,
                    self.attacker_color,
                    line.len(),
                    fallback_allowance as u64,
                    self.stop.as_deref(),
                    self.deadline,
                );
                if let Some(tree) = outcome.proof {
                    if check_proof_for(&root_board, &tree, self.attacker_color) {
                        self.ppt.insert(&root_board, tree, self.attacker_color);
                    }
                }
            }
        }
    }

    /// Rebuild a `Proof` tree for a proven arena node from its
    /// expanded children. Terminal nodes proven by an estimation
    /// line have no tree in the arena and yield `None`.
    fn extract_arena_proof(
        &self,
        idx: usize,
        depth: usize,
        budget: &mut u32,
    ) -> Option<Proof> {
        if depth > 400 || *budget == 0 {
            return None;
        }
        *budget -= 1;
        let node = &self.nodes[idx];
        if node.pn != 0 {
            return None;
        }
        match &node.state {
            NodeState::Terminal | NodeState::Unexpanded => {
                if !node.attacker && is_mated(&node.board) {
                    Some(Proof::Mated)
                } else if node.pn == 0 {
                    // Proven by an estimation line or a TT hit: the
                    // arena holds a line, not a tree. Rebuild the
                    // tree for this (small) subtree with the
                    // exhaustive builder, bounded by the stored
                    // proof's plies bound -- not by the extracted
                    // line's length, which follows one defence and
                    // can be shorter (Phase 0.1-2).
                    let (_line, bound) = self.proof_pv.get(&idx)?;
                    let allowance = (*budget).min(200_000);
                    if allowance == 0 {
                        return None;
                    }
                    // Role-explicit rebuild (Phase 0.1-1): this
                    // node may be defender-to-move, where the
                    // turn-based builder would certify the wrong
                    // side. Charge the nodes actually consumed
                    // (Phase 0.1-3), not the full allowance.
                    let outcome = build_proof_for_controlled(
                        &node.board,
                        self.attacker_color,
                        *bound,
                        allowance as u64,
                        self.stop.as_deref(),
                        self.deadline,
                    );
                    *budget -= outcome.nodes_used.min(allowance as u64) as u32;
                    outcome.proof
                } else {
                    None
                }
            }
            NodeState::Expanded { moves, children } => {
                if !node.attacker && children.len() != moves.len() {
                    return None; // defender node partially expanded: no full tree
                }
                if node.attacker {
                    for &(mv, c) in children {
                        if self.nodes[c].pn == 0 {
                            let sub = self.extract_arena_proof(c, depth + 1, budget)?;
                            return Some(Proof::Attack {
                                mv,
                                child: Box::new(sub),
                            });
                        }
                    }
                    None
                } else {
                    let mut replies = Vec::with_capacity(children.len());
                    for &(mv, c) in children {
                        let sub = self.extract_arena_proof(c, depth + 1, budget)?;
                        replies.push((mv, sub));
                    }
                    Some(Proof::Defend { replies })
                }
            }
        }
    }

    fn extract_pv(&mut self, root: usize) -> Option<Vec<Move>> {
        let mut out = Vec::new();
        let mut idx = root;
        let mut seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
        loop {
            if !seen.insert(idx) {
                return None; // proof walk cycled; no presentable line
            }
            if let Some((pv, _bound)) = self.proof_pv.get(&idx).cloned() {
                out.extend(pv);
                return Some(out);
            }
            if self.nodes[idx].state == NodeState::Unexpanded && self.nodes[idx].pn == 0 {
                // Proven via a transposition-table value but never
                // expanded here: complete the proof on demand.
                self.dfpn(idx, INF, INF);
                if self.aborted {
                    return None;
                }
            }
            let mut memo = HashMap::new();
            let mut visiting = std::collections::HashSet::new();
            let node = &self.nodes[idx];
            match &node.state {
                NodeState::Expanded { children, .. } => {
                    let chosen = if node.attacker {
                        children
                            .iter()
                            .filter(|&&(_, c)| {
                                self.nodes[c].pn == 0 && !seen.contains(&c)
                            })
                            .min_by_key(|&&(_, c)| {
                                self.pv_len(c, &mut memo, &mut visiting)
                            })
                    } else {
                        children
                            .iter()
                            .filter(|&&(_, c)| {
                                self.nodes[c].pn == 0 && !seen.contains(&c)
                            })
                            .max_by_key(|&&(_, c)| {
                                self.pv_len(c, &mut memo, &mut visiting)
                            })
                    };
                    let &(mv, c) = chosen?;
                    out.push(mv);
                    idx = c;
                }
                NodeState::Terminal => {
                    if node.attacker {
                        return None;
                    }
                    return Some(out);
                }
                NodeState::Unexpanded => return None,
            }
        }
    }
}
